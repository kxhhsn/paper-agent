// Firmware of the PaperS3 and the M5Paper: shows the pictures of the Paper
// Agent application and sends touches and keys back.
#include <Arduino.h>
#include <M5Unified.h>
#include <Preferences.h>
#include <WebServer.h>
#include <WiFi.h>
#include <WiFiUdp.h>
#include <esp_heap_caps.h>
#include <esp_rom_crc.h>
#if defined(CONFIG_IDF_TARGET_ESP32S3)
#include <lgfx/v1/platforms/esp32/Panel_EPD.hpp>
#endif
#include "frame_link.h"
#include "picture.h"
#include "refresh_plan.h"
#include "unpack.h"
#include "usb_setup.h"

// Set by version.py. The text below is sent with every request, and the
// application looks for it in a firmware file to tell its version.
#ifndef FIRMWARE_VERSION
#define FIRMWARE_VERSION "0.0.0"
#endif
static const char AGENT[] = "PaperAgentFirmware/" FIRMWARE_VERSION;
// Set for each board in platformio.ini.
#ifndef PAPER_MODEL
#define PAPER_MODEL "PaperS3"
#endif

using picture::Rect;
static constexpr int WIDTH = picture::WIDTH, HEIGHT = picture::HEIGHT;
// The server holds its answer for this long unless there is a new picture.
static constexpr int WAIT_SECONDS = 10;
static constexpr unsigned long ANSWER_TIMEOUT_MS = 8000;
static constexpr unsigned long OFFLINE_AFTER_MS = 10000;
// Traces of earlier pages are cleaned once nobody did anything for this long,
// because it makes the panel flash.
static constexpr unsigned long QUIET_MS = 20000;
// Radio latency matters while somebody uses the device, power otherwise.
static constexpr unsigned long AWAKE_MS = 60000;

static Preferences prefs;
static WebServer portal(80);
static String serverURL, ssid, password;
// What the computer calls itself. Others in the network may run the
// application as well.
static String agentId;
// The address of the radio tells several screens of one application apart.
static char deviceId[13] = "";
// Two tasks use this address, and one of them may change it.
static frame_link::Server server;
static portMUX_TYPE serverLock = portMUX_INITIALIZER_UNLOCKED;
static frame_link::Answer answer;
static usb_setup::Lines usbLines;
static WiFiClient pictures;

// The picture as it is known, and what of it is still to be shown.
static picture::Picture shown;
static Unpacker unpacker;
static refresh_plan::Wear wear;
static uint8_t *frame = nullptr;
// The frame is the memory of the panel driver itself, see `usePanelMemory`.
static bool direct = false;
// Something else is on the panel. Everything has to be fetched and shown.
static bool anew = true;
// A new picture waits to be shown.
static bool pending = false;
// The version of the known picture, or -1.
static int lastVersion = -1;
// An answer is awaited, and its picture has begun to arrive.
static bool asking = false, arriving = false;
static bool portalMode = false;
// The message that is shown because there are no pictures, and its place.
static const char *volatile trouble = nullptr;
static Rect troubleSign;
static int battery = -1;
// Something else than the battery gives power.
static bool powered = false;
static unsigned long searchedAt = 0, askedAt = 0, nextAsk = 0, lastOnline = 0, lastAttempt = 0, lastFrame = 0, batteryAt = 0,
                     tidiedAt = 0;
// When somebody last did anything. Touches come from a task of their own.
static volatile unsigned long lastUse = 0;

// "@paper trace" and "@paper trace off" over USB: print timings, and a sum of
// the picture that can be compared with the one of the computer. They never
// contain settings, addresses or contents.
static bool tracing = false;
static unsigned long arrivedAt = 0;
static size_t arrivedBytes = 0;
// The longest time without a look at the touches since the last line.
static volatile unsigned long blindFor = 0;
// "@paper touch 480 270" does the same as a finger, for tests. A place that
// was not used yet, x in the upper half, or -1.
static volatile int pretended = -1;
static TaskHandle_t inputTask = nullptr;
// How often the Wi-Fi was lost since the start, and the reason it gave.
static volatile int wifiLost = 0, wifiReason = 0;

// ------------------------------------------------------------------ settings

static void readDeviceId() {
  uint8_t mac[6] = {};
  WiFi.macAddress(mac);
  for (int i = 0; i < 6; ++i) snprintf(deviceId + i * 2, 3, "%02x", mac[i]);
}

static void loadSettings() {
  prefs.begin("paper-agent", true);
  ssid = prefs.getString("ssid", "");
  password = prefs.getString("password", "");
  serverURL = prefs.getString("server", "");
  agentId = prefs.getString("agent", "");
  prefs.end();
}

static void rememberAgent(const String &id) {
  agentId = id;
  prefs.begin("paper-agent", false);
  prefs.putString("agent", id);
  prefs.end();
}

static void saveSettings(const String &name, const String &secret, String url) {
  while (url.endsWith("/")) url.remove(url.length() - 1);
  prefs.begin("paper-agent", false);
  prefs.putString("ssid", name);
  prefs.putString("password", secret);
  prefs.putString("server", url);
  prefs.end();
}

static void printHex(const String &text) {
  if (text.isEmpty()) Serial.print('-');
  for (size_t i = 0; i < text.length(); ++i) Serial.printf("%02x", static_cast<uint8_t>(text[i]));
}

static const char *stateName() {
  if (ssid.isEmpty() || serverURL.isEmpty()) return "setup";
  if (WiFi.status() != WL_CONNECTED) return "connecting";
  return lastOnline && millis() - lastOnline < OFFLINE_AFTER_MS + WAIT_SECONDS * 1000 ? "online" : "offline";
}

static void scanNetworks() {
  // Scanning needs the station side of the radio.
  if (WiFi.getMode() == WIFI_AP) WiFi.mode(WIFI_AP_STA);
  int count = WiFi.scanNetworks();
  for (int i = 0; i < count; ++i) {
    Serial.printf("%snet ", usb_setup::kPrefix);
    printHex(WiFi.SSID(i));
    Serial.printf(" %d %d\n", static_cast<int>(WiFi.RSSI(i)), WiFi.encryptionType(i) == WIFI_AUTH_OPEN ? 0 : 1);
  }
  WiFi.scanDelete();
  Serial.printf("%sdone\n", usb_setup::kPrefix);
}

static void saveAndRestart(const String &name, const String &secret, const char *url) {
  saveSettings(name, secret, url);
  rememberAgent("");
  Serial.printf("%ssaved\n", usb_setup::kPrefix);
  Serial.flush();
  delay(500);
  ESP.restart();
}

// The computer sees a full packet only together with the next one. An answer
// may happen to fill its last packet, so there is always another line.
static void endAnswer() {
  Serial.flush();
  Serial.println();
}

// Commands of the application on the other end of the cable.
static void readUsb() {
  while (Serial.available()) {
    const char *command = usbLines.feed(static_cast<char>(Serial.read()));
    if (!command) continue;
    if (!strcmp(command, "info")) {
      Serial.printf("%sinfo firmware=%s model=%s id=%s state=%s ssid=", usb_setup::kPrefix, FIRMWARE_VERSION, PAPER_MODEL,
                    deviceId, stateName());
      printHex(ssid);
      Serial.print(" server=");
      printHex(serverURL);
      Serial.printf(" ip=%s\n", WiFi.localIP().toString().c_str());
    } else if (!strcmp(command, "scan")) {
      scanNetworks();
    } else if (!strncmp(command, "set ", 4)) {
      usb_setup::Settings settings;
      frame_link::Server target;
      if (usb_setup::readSettings(command + 4, settings) && target.parse(settings.server)) {
        saveAndRestart(settings.ssid, settings.password, settings.server);
      }
      Serial.printf("%srefused\n", usb_setup::kPrefix);
    } else if (!strncmp(command, "server ", 7)) {
      // Follow another computer with the Wi-Fi as it is.
      char url[161];
      frame_link::Server target;
      if (!ssid.isEmpty() && usb_setup::readServer(command + 7, url) && target.parse(url)) saveAndRestart(ssid, password, url);
      Serial.printf("%srefused\n", usb_setup::kPrefix);
    } else if (!strncmp(command, "trace", 5)) {
      tracing = strcmp(command, "trace off") != 0;
      Serial.printf("PERF tracing %s seconds=%lu wifi_lost=%d reason=%d direct=%d powered=%d memory=%u stack=%u picture=%d sum=%08x\n",
                    tracing ? "on" : "off", millis() / 1000, wifiLost, wifiReason, direct, powered,
                    static_cast<unsigned>(heap_caps_get_free_size(MALLOC_CAP_INTERNAL)),
                    inputTask ? static_cast<unsigned>(uxTaskGetStackHighWaterMark(inputTask)) : 0, lastVersion,
                    static_cast<unsigned>(esp_rom_crc32_le(0, frame, picture::FRAME_SIZE)));
    } else if (!strncmp(command, "touch ", 6)) {
      int x = 0, y = 0;
      if (sscanf(command + 6, "%d %d", &x, &y) == 2 && x >= 0 && x < WIDTH && y >= 0 && y < HEIGHT) pretended = x << 16 | y;
    }
    endAnswer();
  }
}

// ------------------------------------------------------------------ messages

// Bring what was drawn in this rectangle onto the panel.
static void refresh(int x, int y, int w, int h) {
#if defined(CONFIG_IDF_TARGET_ESP32S3)
  // Explicit bounds also make the driver write the cache of its buffer back
  // for this rectangle, unlike its automatic update without a size.
  M5.Display.display(x, y, w, h);
#else
  // The M5Paper has a controller with its own memory. Its driver knows the
  // area that was just written; bounds would open another one.
  M5.Display.display();
#endif
}

// Something else than the known picture is on the panel.
static void startAnew() {
  anew = true;
  pending = false;
  lastVersion = -1;
}

// A few lines of text on the whole panel, a heading first.
static void showPage(const char *heading, const String *lines, int count) {
  M5.Display.waitDisplay();
  M5.Display.setEpdMode(epd_quality);
  M5.Display.startWrite();
  M5.Display.fillScreen(TFT_WHITE);
  M5.Display.setTextColor(TFT_BLACK, TFT_WHITE);
  M5.Display.setFont(&fonts::efontCN_24);
  M5.Display.setTextSize(2);
  M5.Display.drawString(heading, 60, 60);
  M5.Display.setTextSize(1);
  for (int i = 0; i < count; ++i) M5.Display.drawString(lines[i], 60, 160 + i * 44);
  refresh(0, 0, WIDTH, HEIGHT);
  M5.Display.endWrite();
  startAnew();
}

// Say that there are no new pictures, and why. Over a picture this is a small
// sign in the corner.
static void showTrouble(const char *text, const char *advice) {
  if (trouble == text) return;
  trouble = text;
  if (anew) {
    const String lines[] = {
        advice,
        "",
        "Wi-Fi：" + ssid,
        "电脑的地址：" + serverURL,
        "",
        "要修改：接上 USB 数据线，在 Paper Agent 的“屏幕”页里填写。",
    };
    showPage(text, lines, 6);
    return;
  }
  M5.Display.waitDisplay();
  M5.Display.setEpdMode(epd_fast);
  M5.Display.setFont(&fonts::efontCN_24);
  M5.Display.setTextSize(1);
  // Another sign may be there already.
  const int width = max(static_cast<int>(M5.Display.textWidth(text)) + 32, troubleSign.w);
  troubleSign = {WIDTH - width, 0, width, 48};
  M5.Display.startWrite();
  M5.Display.fillRect(troubleSign.x, troubleSign.y, troubleSign.w, troubleSign.h, TFT_BLACK);
  M5.Display.setTextColor(TFT_WHITE, TFT_BLACK);
  M5.Display.drawString(text, troubleSign.x + 16, 12);
  refresh(troubleSign.x, troubleSign.y, troubleSign.w, troubleSign.h);
  M5.Display.endWrite();
}

// The connection is back. The page below the sign is still known.
static void clearTrouble() {
  if (!trouble) return;
  trouble = nullptr;
  if (!troubleSign.empty() && !anew) {
    if (shown.restore(troubleSign)) pending = true;
    else startAnew();
  }
  troubleSign = {};
}

static void startPortal() {
  portalMode = true;
  // With saved credentials keep the station side up so loop() can retry it.
  WiFi.mode(ssid.isEmpty() ? WIFI_AP : WIFI_AP_STA);
  // Several new screens must not open networks of the same name.
  String network = String("Paper-Setup-") + (deviceId + 8);
  WiFi.softAP(network.c_str());
  portal.on("/", HTTP_GET, []() {
    portal.send(200, "text/html; charset=utf-8", R"HTML(<!doctype html><html lang="zh"><meta name="viewport" content="width=device-width,initial-scale=1"><meta charset="utf-8"><title>Paper Agent 屏幕设置</title><style>body{font:18px sans-serif;max-width:32rem;margin:2rem auto;padding:1rem}input,button{display:block;width:100%;box-sizing:border-box;margin:.4rem 0 1.2rem;padding:.8rem;font-size:1rem}button{background:#111;color:white;border:0;border-radius:.4rem}small{color:#555}</style><h1>连接 Wi-Fi</h1><form method="post" action="/save"><label>Wi-Fi 名称（只支持 2.4 GHz）<input required name="ssid" maxlength="32"></label><label>Wi-Fi 密码<input name="password" type="password" maxlength="64"></label><label>电脑的地址<input required name="server" value="http://" placeholder="http://192.168.1.10:8765"></label><small>在电脑上的 Paper Agent 里打开“屏幕”页，可以看到这个地址。</small><button>保存并连接</button></form></html>)HTML");
  });
  portal.on("/save", HTTP_POST, []() {
    String s = portal.arg("ssid"), p = portal.arg("password"), u = portal.arg("server");
    u.trim();
    frame_link::Server target;
    if (s.isEmpty() || s.length() > 32 || p.length() > 64 || u.length() > 160 || !target.parse(u.c_str())) {
      portal.send(400, "text/plain; charset=utf-8", "没有保存。请返回检查 Wi-Fi 名称和电脑的地址，地址以 http:// 开头。");
      return;
    }
    saveSettings(s, p, u);
    rememberAgent("");
    portal.send(200, "text/html; charset=utf-8", "<meta name=viewport content='width=device-width'><h1>已保存</h1><p>屏幕正在重启并连接 Wi-Fi，可以关闭这个页面了。</p>");
    delay(700);
    ESP.restart();
  });
  portal.begin();
  const String lines[] = {
      "用电脑：接上 USB 数据线，在 Paper Agent 的“屏幕”页里填写 Wi-Fi。",
      "用手机：连接热点 " + network + "，再用浏览器打开",
      "        http://192.168.4.1",
      "",
      ssid.isEmpty() ? String("型号 " PAPER_MODEL "，固件 " FIRMWARE_VERSION) : "正在继续尝试连接 " + ssid + "，连上后会自动恢复。",
  };
  showPage(ssid.isEmpty() ? "设置 Wi-Fi" : "连不上 Wi-Fi", lines, 5);
}

static bool connectWiFi() {
  WiFi.mode(WIFI_STA);
  WiFi.onEvent([](WiFiEvent_t, WiFiEventInfo_t info) {
    wifiLost = wifiLost + 1;
    wifiReason = info.wifi_sta_disconnected.reason;
  }, ARDUINO_EVENT_WIFI_STA_DISCONNECTED);
  WiFi.begin(ssid.c_str(), password.c_str());
  unsigned long start = millis();
  while (WiFi.status() != WL_CONNECTED && millis() - start < 15000) {
    M5.update();
    readUsb();
    delay(50);
  }
  return WiFi.status() == WL_CONNECTED;
}

// ------------------------------------------------------------------ pictures

// Ask for a picture newer than the known one. The connection stays open for
// the next request.
static bool ask() {
  if (!pictures.connected()) {
    pictures.stop();
    if (!pictures.connect(server.host, server.port, 3000)) return false;
    pictures.setNoDelay(true);
  }
  char level[32] = "";
  if (battery >= 0) snprintf(level, sizeof(level), "X-Paper-Battery: %d\r\n", battery);
  char text[640];
  int length = snprintf(text, sizeof(text),
                        "GET %s/api/picture?after=%d&wait=%d HTTP/1.1\r\nHost: %s:%u\r\nUser-Agent: %s\r\n"
                        "X-Paper-Id: %s\r\nX-Paper-Model: %s\r\nX-Paper-Signal: %d\r\n%s\r\n",
                        server.path, lastVersion, lastVersion < 0 ? 0 : WAIT_SECONDS, server.host, server.port, AGENT, deviceId,
                        PAPER_MODEL, static_cast<int>(WiFi.RSSI()), level);
  if (length <= 0 || length >= static_cast<int>(sizeof(text)) ||
      pictures.write(reinterpret_cast<const uint8_t *>(text), length) != static_cast<size_t>(length)) {
    pictures.stop();
    return false;
  }
  answer = {};
  askedAt = millis();
  asking = true;
  return true;
}

// Give up on the present request.
static void stopAsking() {
  // What has arrived is part of the known picture already.
  if (arriving) lastVersion = -1;
  asking = arriving = false;
  pictures.stop();
}

enum class Received { Waiting, Unchanged, Picture, Failed };

// Take what has arrived. It is unpacked into the known picture at once.
static Received receive() {
  uint8_t chunk[1460];
  const bool words = arriving && shown.legible();
  while (!answer.complete() && !answer.broken() && pictures.available() > 0) {
    // Show the words before going on.
    if (!words && arriving && shown.legible()) break;
    int size = pictures.read(chunk, sizeof(chunk));
    if (size <= 0) break;
    answer.feed(chunk, size, [](const uint8_t *data, size_t length) {
      if (!arriving) {
        const bool difference = answer.base() >= 0;
        if (difference && answer.base() != lastVersion) return false;
        if (anew) shown.forget();
        arriving = true;
        arrivedAt = millis();
        arrivedBytes = answer.length();
        unpacker.start();
        shown.start(difference);
      }
      return unpacker.add(data, length, shown);
    });
  }
  if (!answer.complete() || !(answer.unchanged() || unpacker.complete())) {
    const bool gone = answer.complete() || answer.broken() || (!pictures.connected() && pictures.available() <= 0) ||
                      millis() - askedAt > WAIT_SECONDS * 1000UL + ANSWER_TIMEOUT_MS;
    if (!gone) return Received::Waiting;
    stopAsking();
    return Received::Failed;
  }
  asking = arriving = false;
  if (!answer.staysOpen()) pictures.stop();
  if (*answer.agent() && agentId != answer.agent()) rememberAgent(answer.agent());
  // Keys of a remote and the voice are only known to the computer.
  if (answer.idle() >= 0 && millis() / 1000 >= static_cast<unsigned long>(answer.idle())) {
    const unsigned long used = millis() - answer.idle() * 1000UL;
    if (static_cast<long>(used - lastUse) > 0) lastUse = used;
  }
  if (answer.unchanged()) return Received::Unchanged;
  lastVersion = static_cast<int>(answer.version());
  return Received::Picture;
}

#if defined(CONFIG_IDF_TARGET_ESP32S3)
struct Panel : lgfx::Panel_EPD {
  static uint8_t *memory() { return static_cast<Panel *>(M5.Display.getPanel())->_buf; }
};
#endif

// The driver of the PaperS3 keeps its picture the way it is kept here: the
// same direction, two pixels in a byte, the left one in the high half. So
// pictures can be written into its memory, without a copy. Compare the two
// after a picture was drawn the general way, and stay with that if they
// differ.
static void usePanelMemory() {
#if defined(CONFIG_IDF_TARGET_ESP32S3)
  uint8_t *memory = Panel::memory();
  int black = 0, white = 0, wrong = 0;
  for (size_t i = 0; memory && i < picture::FRAME_SIZE; ++i) {
    if (frame[i] == 0x00) memory[i] == 0x00 ? ++black : ++wrong;
    if (frame[i] == 0xff) memory[i] == 0xff ? ++white : ++wrong;
  }
  if (black <= 200 || white <= 200 || wrong) return;
  memcpy(memory, frame, picture::FRAME_SIZE);
  shown.move(memory);
  heap_caps_free(frame);
  frame = memory;
  direct = true;
#endif
}

// Bring a rectangle of the known picture onto the panel. A fast refresh only
// knows black and white, and leaves traces.
static void put(const Rect &r, bool thorough) {
  M5.Display.setEpdMode(thorough ? epd_quality : epd_fast);
  if (direct) {
    refresh(r.x, r.y, r.w, r.h);
  } else {
    M5.Display.setClipRect(r.x, r.y, r.w, r.h);
    M5.Display.startWrite();
    // M5GFX's grayscale source uses the high nibble for the left pixel.
    M5.Display.pushGrayscaleImage(0, 0, WIDTH, HEIGHT, frame, lgfx::grayscale_4bit, TFT_WHITE, TFT_BLACK);
    refresh(r.x, r.y, r.w, r.h);
    M5.Display.endWrite();
    M5.Display.clearClipRect();
  }
  if (thorough) wear.thorough(r, millis());
  else wear.fast(shown.changed, r, millis());
}

// Whether the panel takes something new. The driver of the PaperS3 does while
// it still refreshes, so nobody ever waits for it. The controller of the
// M5Paper takes one after the other; what arrives meanwhile is shown together.
static bool ready() { return direct || !M5.Display.displayBusy(); }

static void showPicture() {
  // A cover takes longer to arrive than the words, which come first.
  const bool early = arriving && !anew && shown.legible();
  if (!(early || (pending && !arriving)) || !(ready() || anew)) return;
  const unsigned long begin = millis();
  refresh_plan::Parts parts = {};
  if (anew) {
    parts.list[parts.count++].rect = {0, 0, WIDTH, HEIGHT};
  } else {
    parts = refresh_plan::plan(shown.changed, refresh_plan::around(shown.gray, shown.shownGray));
  }
  int count = 0, slow = 0;
  for (int i = 0; i < parts.count; ++i) {
    const auto &part = parts.list[i];
    if (early && part.slow) break;
    put(part.rect, anew || part.slow);
    shown.noteShown(part.rect);
    ++count;
    slow += part.slow;
  }
  if (!direct) usePanelMemory();
  if (count) lastFrame = millis();
  if (tracing && count) {
    Serial.printf("PERF at=%lu version=%d bytes=%u take_ms=%lu show_ms=%lu parts=%d slow=%d full=%d early=%d blind_ms=%lu\n", begin,
                  lastVersion, static_cast<unsigned>(arrivedBytes), begin - arrivedAt, lastFrame - begin, count, slow, anew,
                  early, blindFor);
    blindFor = 0;
    endAnswer();
  }
  if (early) return;
  shown.shownGray = shown.gray;
  anew = pending = false;
}

// Clean the traces of fast refreshes while nobody does anything. A key or a
// touch that comes meanwhile is shown at once all the same.
static void cleanWhenQuiet() {
  const unsigned long used = lastUse, now = millis();
  if (now - tidiedAt < 1000) return;
  tidiedAt = now;
  // Words of a song may just be changing.
  if (anew || pending || arriving || trouble || now - used < QUIET_MS || now - lastFrame < 700 || !ready()) return;
  picture::Tiles tiles;
  if (!wear.worth(tiles)) return;
  const auto parts = refresh_plan::plan(tiles, {});
  for (int i = 0; i < parts.count; ++i) put(parts.list[i].rect, true);
  if (tracing) Serial.printf("PERF at=%lu cleaned parts=%d\n", now, parts.count);
}

// The router may have given the computer another address. Ask the whole
// network and remember where the application answers from. Before the screen
// has met its computer it stays with the address it was given: anybody else
// would answer as well.
static void searchServer() {
  if (agentId.isEmpty()) return;
  WiFiUDP udp;
  if (!udp.begin(static_cast<uint16_t>(0))) return;
  udp.beginPacket(WiFi.broadcastIP(), server.port);
  udp.print("paper-agent?");
  udp.endPacket();
  for (unsigned long start = millis(); millis() - start < 400; delay(10)) {
    if (udp.parsePacket() <= 0) continue;
    char text[64], id[17] = "";
    int size = udp.read(text, sizeof(text) - 1);
    text[size > 0 ? size : 0] = 0;
    unsigned port = 0;
    if (sscanf(text, "paper-agent %u %16s", &port, id) < 1 || port == 0 || port > 65535) continue;
    // Never move to somebody else's computer, or to the user's second one.
    if (agentId != id) continue;
    String url = "http://" + udp.remoteIP().toString() + ":" + String(port);
    frame_link::Server found;
    if (url != serverURL && found.parse(url.c_str())) {
      portENTER_CRITICAL(&serverLock);
      server = found;
      portEXIT_CRITICAL(&serverLock);
      serverURL = url;
      saveSettings(ssid, password, url);
    }
    break;
  }
  udp.stop();
}

static void lostServer(unsigned long pause) {
  nextAsk = millis() + pause;
  if (answer.status() == 404) {
    showTrouble("电脑上的 Paper Agent 太旧了", "请把电脑上的 Paper Agent 更新到 1.4.0 或更新的版本。");
    return;
  }
  if (millis() - lastOnline <= OFFLINE_AFTER_MS) return;
  showTrouble("找不到电脑，正在重连", "请确认电脑上的 Paper Agent 已经打开，并打开了局域网连接。");
  if (!searchedAt || millis() - searchedAt > 15000) {
    searchedAt = millis();
    searchServer();
  }
}

static void followPictures() {
  if (asking) {
    switch (receive()) {
      case Received::Waiting:
        return;
      case Received::Failed:
        lostServer(500);
        return;
      case Received::Unchanged:
        // A server that does not know how to wait must not be flooded.
        nextAsk = millis() - askedAt < 1000 ? millis() + 100 : millis();
        break;
      case Received::Picture:
        nextAsk = millis();
        pending = true;
        break;
    }
    lastOnline = millis();
    clearTrouble();
  }
  // The next request goes out before this picture is drawn.
  if (static_cast<long>(millis() - nextAsk) >= 0 && !ask()) lostServer(1000);
}

// -------------------------------------------------------------------- input

// Touches and keys have a task of their own. Neither a picture that arrives
// nor one that is drawn may delay them, or miss a short touch.
static WiFiClient touches;
// When the last one was sent, or 0 once it was answered.
static unsigned long sentAt = 0;

// Tell the application what the user did.
static void send(const char *body) {
  lastUse = millis();
  portENTER_CRITICAL(&serverLock);
  const frame_link::Server to = server;
  portEXIT_CRITICAL(&serverLock);
  if (!touches.connected()) {
    touches.stop();
    if (!touches.connect(to.host, to.port, 1000)) return;
    touches.setNoDelay(true);
  }
  char text[512];
  int length = snprintf(text, sizeof(text),
                        "POST %s/api/touch HTTP/1.1\r\nHost: %s:%u\r\nUser-Agent: %s\r\nX-Paper-Id: %s\r\n"
                        "Content-Type: application/json\r\nContent-Length: %u\r\n\r\n%s",
                        to.path, to.host, to.port, AGENT, deviceId, static_cast<unsigned>(strlen(body)), body);
  if (length <= 0 || length >= static_cast<int>(sizeof(text))) return;
  touches.write(reinterpret_cast<const uint8_t *>(text), length);
  sentAt = millis();
}

static void sendTouch(int x, int y) {
  char body[40];
  snprintf(body, sizeof(body), "{\"x\":%d,\"y\":%d}", x, y);
  send(body);
}

static void readInput() {
  auto touch = M5.Touch.getDetail();
  if (touch.wasPressed()) sendTouch(touch.x, touch.y);
  if (pretended >= 0) {
    const int place = pretended;
    pretended = -1;
    sendTouch(place >> 16, place & 0xffff);
  }
  // The wheel at the side of the M5Paper. The PaperS3 has no such keys.
  if (M5.BtnA.wasPressed()) send("{\"key\":\"up\"}");
  if (M5.BtnB.wasPressed()) send("{\"key\":\"confirm\"}");
  if (M5.BtnC.wasPressed()) send("{\"key\":\"down\"}");
}

static void watchInput(void *) {
  for (unsigned long last = millis();; delay(10)) {
    const unsigned long now = millis();
    if (now - last > blindFor) blindFor = now - last;
    last = now;
    M5.update();
    if (WiFi.status() != WL_CONNECTED) {
      touches.stop();
      continue;
    }
    // The computer may be back at another address.
    if (trouble) touches.stop();
    readInput();
    // The answers carry nothing of interest.
    uint8_t chunk[256];
    while (touches.available() > 0 && touches.read(chunk, sizeof(chunk)) > 0) {
      if (tracing && sentAt) {
        Serial.printf("PERF touch answer_ms=%lu\n", millis() - sentAt);
        endAnswer();
      }
      sentAt = 0;
    }
  }
}

static void savePower() {
  static int sleeping = -1;
  if (!batteryAt || millis() - batteryAt > 60000) {
    batteryAt = millis();
    int level = M5.Power.getBatteryLevel();
    battery = level >= 0 && level <= 100 ? level : -1;
    // It is being charged, or stays full.
    powered = battery >= 95 || M5.Power.isCharging() == m5::Power_Class::is_charging_t::is_charging;
  }
  const unsigned long used = lastUse;
  const bool rest = !powered && millis() - used > AWAKE_MS;
  if (sleeping != rest) {
    sleeping = rest;
    WiFi.setSleep(rest);
  }
}

// The memory inside of the chip is several times faster than the other one,
// but the radio needs much of it.
static uint8_t *memory(size_t size, bool fast) {
  constexpr uint32_t INSIDE = MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT;
  void *found = nullptr;
  if (fast && heap_caps_get_free_size(INSIDE) > size + 128 * 1024) found = heap_caps_malloc(size, INSIDE);
  return static_cast<uint8_t *>(found ? found : heap_caps_malloc(size, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT));
}

void setup() {
  Serial.begin(115200);
  readDeviceId();
  auto config = M5.config();
  config.clear_display = false;
  M5.begin(config);
  M5.Display.setRotation(1);
  frame = memory(picture::FRAME_SIZE, false);
  uint8_t *plane = memory(picture::PLANE_SIZE, true), *window = memory(Unpacker::WINDOW, true);
  auto *inflater = reinterpret_cast<tinfl_decompressor *>(memory(sizeof(tinfl_decompressor), true));
  if (!frame || !plane || !window || !inflater) {
    M5.Display.println("Not enough PSRAM");
    while (true) delay(1000);
  }
  shown.begin(plane, frame);
  unpacker.begin(inflater, window);
  loadSettings();
  if (ssid.isEmpty() || !server.parse(serverURL.c_str())) {
    startPortal();
    return;
  }
  lastUse = millis();
  if (!connectWiFi()) {
    startPortal();
    return;
  }
  // On this core, because the driver of the panel uses the other one.
  xTaskCreatePinnedToCore(watchInput, "input", 6144, nullptr, 2, &inputTask, xPortGetCoreID());
}

void loop() {
  readUsb();
  if (portalMode) {
    M5.update();
    portal.handleClient();
    // A router that boots slower than the device must not leave it stuck in
    // setup mode: keep retrying saved Wi-Fi and restart once it connects.
    if (!ssid.isEmpty()) {
      if (WiFi.status() == WL_CONNECTED) ESP.restart();
      if (millis() - lastAttempt > 30000) {
        lastAttempt = millis();
        WiFi.begin(ssid.c_str(), password.c_str());
      }
    }
    delay(10);
    return;
  }
  if (WiFi.status() != WL_CONNECTED) {
    stopAsking();
    showTrouble("Wi-Fi 断开了，正在重连", "请确认路由器已经打开，屏幕离它不太远。");
    if (millis() - lastAttempt > 10000) {
      lastAttempt = millis();
      WiFi.reconnect();
    }
    delay(20);
    return;
  }
  savePower();
  followPictures();
  showPicture();
  cleanWhenQuiet();
  delay(2);
}
