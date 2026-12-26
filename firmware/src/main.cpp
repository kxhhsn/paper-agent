// Firmware of the PaperS3: shows the pictures of the Paper Agent application
// and sends touches back. Without a computer it is a clock.
#include <Arduino.h>
#include <DNSServer.h>
#include <M5Unified.h>
#include <Preferences.h>
#include <WebServer.h>
#include <WiFi.h>
#include <WiFiUdp.h>
#include <esp_heap_caps.h>
#include <esp_rom_crc.h>
#include <lgfx/utility/lgfx_qrcode.h>
#include <lgfx/v1/platforms/esp32/Panel_EPD.hpp>
#include "frame_link.h"
#include "neighbours.h"
#include "pages.h"
#include "picture.h"
#include "portal_page.h"
#include "refresh_plan.h"
#include "unpack.h"
#include "usb_setup.h"
#include "wall_clock.h"

// Set by version.py. The text below is sent with every request, and the
// application looks for it in a firmware file to tell its version.
#ifndef FIRMWARE_VERSION
#define FIRMWARE_VERSION "0.0.0"
#endif
static const char AGENT[] = "PaperAgentFirmware/" FIRMWARE_VERSION;
static const char MODEL[] = "PaperS3";
// Made by examples/firmware_letters.rs.
extern const uint8_t packedLetters[] asm("_binary_letters_bin_start"), packedLettersEnd[] asm("_binary_letters_bin_end");

using picture::Rect;
static constexpr int WIDTH = picture::WIDTH, HEIGHT = picture::HEIGHT;
// The server holds its answer for this long unless there is a new picture.
static constexpr int WAIT_SECONDS = 10;
static constexpr unsigned long ANSWER_TIMEOUT_MS = 8000;
// The clock comes once there was no picture for this long. A program that is
// started again is back before. After a start nothing else is on the panel.
static constexpr unsigned long PATIENCE_MS = 10000, PATIENCE_AT_START_MS = 4000;
// After this long without its computer another one may have the screen.
static constexpr unsigned long FREE_AFTER_MS = 60000;
static constexpr unsigned long SEARCH_EVERY_MS = 15000;
// Traces of earlier pages are cleaned once nobody did anything for this long,
// because it makes the panel flash.
static constexpr unsigned long QUIET_MS = 20000;
// Radio latency matters while somebody uses the device, power otherwise.
static constexpr unsigned long AWAKE_MS = 60000;

static Preferences prefs;
static WebServer portal(80);
static DNSServer names;
static String ssid, password;
// The computer, or nothing, and what it calls itself. Others in the network
// may run the application as well.
static String serverURL, agentId;
// It is the one of the settings, not just one that was found.
static bool kept = false;
// The user has removed the screen from its computer. It does not look for one
// by itself then.
static bool removed = false;
// The address of the radio tells several screens of one application apart.
static char deviceId[13] = "";
static frame_link::Server server;
static frame_link::Answer answer;
static usb_setup::Lines usbLines;
static WiFiClient pictures;

// One task asks for pictures, another one reads touches and listens to the
// network. This is what they tell each other.
static portMUX_TYPE lock = portMUX_INITIALIZER_UNLOCKED;
static struct {
  frame_link::Server server;
  char agent[17];
  // Any computer may have this screen.
  bool free;
  // A computer whose user has added this screen.
  bool offered;
  frame_link::Server offer;
  char offerAgent[17];
  // What a computer said the time is, or 0.
  wall_clock::Seconds told;
} shared = {};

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
// The networks around the screen, for the page of the phone. `looking` until
// all of them are known.
static portal_page::Networks around;
static bool looking = false;

// Since when there are no pictures, or 0, and what the clock tells about it.
static unsigned long lostAt = 0, reasonAt = 0;
static const char *label = texts::noComputer, *advice = texts::silent;
static char hotspotAdvice[64] = "";
// The clock is on the panel.
static volatile bool alone = false;
static pages::Standby clockNow = {};
static wall_clock::Clock wall;
static pages::Letters letters;
// Where the firmware draws its own pages.
static uint8_t *sheet = nullptr;
static int battery = -1;
// Something else than the battery gives power.
static bool powered = false;
static unsigned long searchedAt = 0, askedAt = 0, nextAsk = 0, lastAttempt = 0, lastFrame = 0, batteryAt = 0, tidiedAt = 0;
// When somebody last did anything. Touches come from a task of their own.
static volatile unsigned long lastUse = 0;
// Somebody touched the clock: look for the computer at once.
static volatile bool hurry = false;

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
  removed = prefs.getBool("removed", false);
  prefs.end();
}

static void saveWiFi(const String &name, const String &secret) {
  prefs.begin("paper-agent", false);
  prefs.putString("ssid", name);
  prefs.putString("password", secret);
  prefs.end();
}

static void saveComputer(const String &url, const String &agent, bool gone) {
  prefs.begin("paper-agent", false);
  prefs.putString("server", url);
  prefs.putString("agent", agent);
  prefs.putBool("removed", gone);
  prefs.end();
}

// Tell the other task which computer there is.
static void share() {
  const bool free = !kept || (lostAt && millis() - lostAt > FREE_AFTER_MS);
  char agent[17];
  snprintf(agent, sizeof(agent), "%s", agentId.c_str());
  portENTER_CRITICAL(&lock);
  shared.server = server;
  memcpy(shared.agent, agent, sizeof(agent));
  shared.free = free;
  portEXIT_CRITICAL(&lock);
}

// Take the pictures from this computer. An empty address means from none.
static void follow(const String &url, const String &agent, bool keep) {
  serverURL = url;
  agentId = agent;
  kept = keep;
  server = {};
  if (!server.parse(url.c_str())) serverURL = "";
  if (keep) {
    removed = false;
    saveComputer(serverURL, agentId, false);
  }
  share();
}

static void printHex(const String &text) {
  if (text.isEmpty()) Serial.print('-');
  for (size_t i = 0; i < text.length(); ++i) Serial.printf("%02x", static_cast<uint8_t>(text[i]));
}

static const char *stateName() {
  if (ssid.isEmpty()) return "setup";
  if (WiFi.status() != WL_CONNECTED) return "connecting";
  if (serverURL.isEmpty()) return "free";
  return lostAt ? "offline" : "online";
}

// Look for networks without waiting, because a phone may be connected.
static void lookAround() {
  // Not while the radio tries to connect.
  if (!ssid.isEmpty()) {
    WiFi.disconnect();
    delay(100);
  }
  lastAttempt = millis();
  around.clear();
  looking = WiFi.scanNetworks(true) == WIFI_SCAN_RUNNING;
}

static void readAround() {
  const int count = looking ? WiFi.scanComplete() : WIFI_SCAN_RUNNING;
  if (count == WIFI_SCAN_RUNNING) return;
  looking = false;
  for (int i = 0; i < count; ++i) around.add(WiFi.SSID(i).c_str(), WiFi.RSSI(i), WiFi.encryptionType(i) == WIFI_AUTH_OPEN);
  WiFi.scanDelete();
}

static void scanNetworks() {
  for (; looking; delay(50)) readAround();
  int count = WiFi.scanNetworks();
  for (int i = 0; i < count; ++i) {
    Serial.printf("%snet ", usb_setup::kPrefix);
    printHex(WiFi.SSID(i));
    Serial.printf(" %d %d\n", static_cast<int>(WiFi.RSSI(i)), WiFi.encryptionType(i) == WIFI_AUTH_OPEN ? 0 : 1);
  }
  WiFi.scanDelete();
  Serial.printf("%sdone\n", usb_setup::kPrefix);
}

static void saveAndRestart(const String &name, const String &secret, String url) {
  while (url.endsWith("/")) url.remove(url.length() - 1);
  saveWiFi(name, secret);
  saveComputer(url, "", false);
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
      Serial.printf("%sinfo firmware=%s model=%s id=%s state=%s ssid=", usb_setup::kPrefix, FIRMWARE_VERSION, MODEL, deviceId,
                    stateName());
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
      Serial.printf("PERF tracing %s seconds=%lu wifi_lost=%d reason=%d direct=%d powered=%d alone=%d memory=%u stack=%u picture=%d sum=%08x\n",
                    tracing ? "on" : "off", millis() / 1000, wifiLost, wifiReason, direct, powered, alone,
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

// ---------------------------------------------------------------- own pages

// Draw a page into the place of a picture. The computer does not know it.
template <typename Draw>
static void drawPage(Draw draw) {
  pages::Canvas canvas(sheet, letters);
  draw(canvas);
  shown.take(sheet);
  lastVersion = -1;
  pending = true;
}

// The time, from a computer. The clock in the device goes on without power.
static void tellTime(wall_clock::Seconds time) {
  if (!wall.set(time, millis()) || !M5.Rtc.isEnabled()) return;
  const auto now = wall_clock::moment(time);
  const m5::rtc_date_t date(now.year, now.month, now.day, now.weekday);
  const m5::rtc_time_t hour(now.hour, now.minute, now.second);
  M5.Rtc.setDateTime(&date, &hour);
}

static void readTime() {
  m5::rtc_datetime_t now;
  if (!M5.Rtc.isEnabled() || M5.Rtc.getVoltLow() || !M5.Rtc.getDateTime(&now) || now.date.month < 1 || now.date.month > 12) return;
  wall.set(wall_clock::seconds({now.date.year, now.date.month, now.date.date, 0, now.time.hours, now.time.minutes, now.time.seconds}),
           millis());
}

// There are no pictures. Say why.
static void lost(const char *what, const char *why) {
  if (!lostAt) lostAt = max(millis(), 1UL);
  if (advice != why) reasonAt = millis();
  label = what;
  advice = why;
}

// The clock takes the place of pictures that stay away.
static void showClock() {
  if (!lostAt || arriving) return;
  const unsigned long now = millis();
  // Somebody may stand in front of it and wait to be told what to do.
  const bool told = advice == texts::waiting || advice == texts::several || portalMode;
  if (!alone && !told && now - lostAt < (anew ? PATIENCE_AT_START_MS : PATIENCE_MS)) return;
  const pages::Standby next = {wall.known() ? wall.now(now) / 60 : -1, battery, label, advice};
  // The reason may be another one for a moment only.
  if (alone && (next == clockNow || (next.advice != clockNow.advice && now - reasonAt < 2000))) return;
  drawPage([&](pages::Canvas &canvas) { pages::draw(canvas, next); });
  clockNow = next;
  alone = true;
}

// How to give the screen a Wi-Fi, with a code that leads a phone into its own.
static void showSetup(const char *hotspot) {
  char about[48], code[64];
  snprintf(about, sizeof(about), texts::about, MODEL, FIRMWARE_VERSION);
  snprintf(code, sizeof(code), "WIFI:T:nopass;S:%s;;", hotspot);
  constexpr uint8_t VERSION = 3;
  uint8_t modules[128];
  QRCode qr;
  const bool made = lgfx_qrcode_getBufferSize(VERSION) <= sizeof(modules) && lgfx_qrcode_initText(&qr, modules, VERSION, 0, code) == 0;
  drawPage([&](pages::Canvas &canvas) {
    pages::setUp(canvas, hotspot, about, made ? qr.size : 0, [&](int x, int y) { return lgfx_qrcode_getModule(&qr, x, y); });
  });
}

// The Wi-Fi can be set with a phone, which joins one of the screen.
static void startPortal() {
  portalMode = true;
  // The station side looks for networks, and loop() tries the saved one.
  WiFi.mode(WIFI_AP_STA);
  // Several new screens must not open networks of the same name.
  char network[24];
  snprintf(network, sizeof(network), "Paper-Setup-%s", deviceId + 8);
  WiFi.softAP(network);
  // Whatever a phone looks for, it finds the form. That makes it open by itself.
  names.start(53, "*", WiFi.softAPIP());
  portal.on("/", HTTP_GET, []() {
    portal.send(200, "text/html; charset=utf-8", portal_page::make<String>(around, looking));
  });
  portal.on("/scan", HTTP_GET, []() {
    lookAround();
    portal.sendHeader("Location", "/");
    portal.send(302, "text/plain", "");
  });
  portal.on("/save", HTTP_POST, []() {
    String s = portal.arg("ssid"), p = portal.arg("password"), u = portal.arg("server");
    u.trim();
    frame_link::Server target;
    if (s.isEmpty() || s.length() > 32 || (!p.isEmpty() && p.length() < 8) || p.length() > 64 || u.length() > 160 ||
        (!u.isEmpty() && !target.parse(u.c_str()))) {
      portal.send(400, "text/html; charset=utf-8", portal_page::answer<String>(false));
      return;
    }
    while (u.endsWith("/")) u.remove(u.length() - 1);
    saveWiFi(s, p);
    // Without an address the present computer stays, if there is one.
    saveComputer(u.isEmpty() ? serverURL : u, u.isEmpty() ? agentId : String(), false);
    portal.send(200, "text/html; charset=utf-8", portal_page::answer<String>(true));
    delay(700);
    ESP.restart();
  });
  portal.onNotFound([]() {
    portal.sendHeader("Location", "http://" + WiFi.softAPIP().toString() + "/");
    portal.send(302, "text/plain", "");
  });
  portal.begin();
  lookAround();
  if (ssid.isEmpty()) {
    showSetup(network);
  } else {
    snprintf(hotspotAdvice, sizeof(hotspotAdvice), texts::hotspot, network);
    lost(texts::noWifi, hotspotAdvice);
  }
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
  answer = {};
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
                        MODEL, static_cast<int>(WiFi.RSSI()), level);
  if (length <= 0 || length >= static_cast<int>(sizeof(text)) ||
      pictures.write(reinterpret_cast<const uint8_t *>(text), length) != static_cast<size_t>(length)) {
    pictures.stop();
    return false;
  }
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
    if (answer.clock()) tellTime(answer.clock());
    return Received::Failed;
  }
  asking = arriving = false;
  if (!answer.staysOpen()) pictures.stop();
  if (answer.clock()) tellTime(answer.clock());
  // Whoever gives pictures is the computer of this screen.
  if (!kept || (*answer.agent() && agentId != answer.agent())) follow(serverURL, answer.agent(), true);
  // Keys of a remote and the voice are only known to the computer.
  if (answer.idle() >= 0 && millis() / 1000 >= static_cast<unsigned long>(answer.idle())) {
    const unsigned long used = millis() - answer.idle() * 1000UL;
    if (static_cast<long>(used - lastUse) > 0) lastUse = used;
  }
  if (answer.unchanged()) return Received::Unchanged;
  lastVersion = static_cast<int>(answer.version());
  return Received::Picture;
}

struct Panel : lgfx::Panel_EPD {
  static uint8_t *memory() { return static_cast<Panel *>(M5.Display.getPanel())->_buf; }
};

// The driver of the PaperS3 keeps its picture the way it is kept here: the
// same direction, two pixels in a byte, the left one in the high half. So
// pictures can be written into its memory, without a copy. Compare the two
// after a picture was drawn the general way, and stay with that if they
// differ.
static void usePanelMemory() {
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
}

// Bring a rectangle of the known picture onto the panel. A fast refresh only
// knows black and white, and leaves traces.
static void put(const Rect &r, bool thorough) {
  M5.Display.setEpdMode(thorough ? epd_quality : epd_fast);
  // Explicit bounds also make the driver write the cache of its buffer back
  // for this rectangle, unlike its automatic update without a size.
  if (direct) {
    M5.Display.display(r.x, r.y, r.w, r.h);
  } else {
    M5.Display.setClipRect(r.x, r.y, r.w, r.h);
    M5.Display.startWrite();
    // M5GFX's grayscale source uses the high nibble for the left pixel.
    M5.Display.pushGrayscaleImage(0, 0, WIDTH, HEIGHT, frame, lgfx::grayscale_4bit, TFT_WHITE, TFT_BLACK);
    M5.Display.display(r.x, r.y, r.w, r.h);
    M5.Display.endWrite();
    M5.Display.clearClipRect();
  }
  if (thorough) wear.thorough(r, millis());
  else wear.fast(shown.changed, r, millis());
}

// Whether the panel takes something new. With its own memory it does while it
// still refreshes, so nobody ever waits for it.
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
  if (anew || pending || arriving || now - used < QUIET_MS || now - lastFrame < 700 || !ready()) return;
  picture::Tiles tiles;
  if (!wear.worth(tiles)) return;
  const auto parts = refresh_plan::plan(tiles, {});
  for (int i = 0; i < parts.count; ++i) put(parts.list[i].rect, true);
  if (tracing) Serial.printf("PERF at=%lu cleaned parts=%d\n", now, parts.count);
}

// Ask the whole network for computers. The router may have given the one of
// this screen another address. A screen without any takes the only one there
// is, and its user has to agree before there are pictures. Until a computer
// has told its name the screen stays with the address it was given: anybody
// else would answer as well.
static void search() {
  searchedAt = millis();
  const bool lonely = serverURL.isEmpty();
  if (lonely ? removed : agentId.isEmpty()) return;
  WiFiUDP udp;
  if (!udp.begin(static_cast<uint16_t>(0))) return;
  udp.beginPacket(WiFi.broadcastIP(), lonely ? neighbours::PORT : server.port);
  udp.print(neighbours::LOOKING_FOR_COMPUTER);
  udp.endPacket();
  neighbours::Computer found;
  String url;
  int count = 0;
  for (unsigned long start = millis(); millis() - start < (lonely ? 1000 : 400); delay(10)) {
    if (udp.parsePacket() <= 0) continue;
    char text[neighbours::LONGEST];
    const int size = udp.read(text, sizeof(text) - 1);
    text[size > 0 ? size : 0] = 0;
    udp.flush();
    neighbours::Computer one;
    if (!one.read(text)) continue;
    // Never move to somebody else's computer, or to the user's second one.
    if (!lonely && agentId != one.agent) continue;
    // One with two ways into the network answers twice.
    if (count && !strcmp(one.agent, found.agent)) continue;
    found = one;
    url = "http://" + udp.remoteIP().toString() + ":" + String(one.port);
    ++count;
    if (!lonely) break;
  }
  udp.stop();
  if (lonely && count != 1) {
    lost(texts::noComputer, count ? texts::several : texts::searching);
    return;
  }
  if (!count) return;
  if (found.clock) tellTime(found.clock);
  if (url != serverURL) follow(url, found.agent, kept);
}

// There is no picture, but maybe an answer that says why.
static void noPicture() {
  const unsigned long now = millis();
  nextAsk = now + 3000;
  if (answer.waiting()) return lost(texts::notAdded, texts::waiting);
  if (answer.refused()) {
    // The user does not want it there. It is up to them to add it again.
    follow("", "", false);
    removed = true;
    saveComputer("", "", true);
    return lost(texts::noComputer, texts::several);
  }
  if (answer.status() == 404) return lost(texts::noComputer, texts::tooOld);
  if (!kept) {
    // It was only found, and is gone again.
    follow("", "", false);
    return lost(texts::noComputer, texts::searching);
  }
  lost(texts::noComputer, texts::silent);
  nextAsk = now + (now - lostAt < 60000 ? 1000 : 5000);
}

// Other tasks have learned something.
static void readShared() {
  portENTER_CRITICAL(&lock);
  const bool offered = shared.offered;
  const auto told = shared.told;
  const frame_link::Server offer = shared.offer;
  char agent[17];
  memcpy(agent, shared.offerAgent, sizeof(agent));
  shared.offered = false;
  shared.told = 0;
  portEXIT_CRITICAL(&lock);
  if (told) tellTime(told);
  if (!offered) return;
  stopAsking();
  follow(String("http://") + offer.host + ":" + String(offer.port), agent, true);
  nextAsk = millis();
}

static void followPictures() {
  if (hurry) {
    hurry = false;
    nextAsk = millis();
    searchedAt = 0;
  }
  if (asking) {
    switch (receive()) {
      case Received::Waiting:
        return;
      case Received::Failed:
        noPicture();
        return;
      case Received::Unchanged:
        // A server that does not know how to wait must not be flooded.
        nextAsk = millis() - askedAt < 1000 ? millis() + 100 : millis();
        break;
      case Received::Picture:
        nextAsk = millis();
        pending = true;
        alone = false;
        break;
    }
    lostAt = 0;
  }
  if (serverURL.isEmpty() || (lostAt && !answer.waiting())) {
    if (!searchedAt || millis() - searchedAt > SEARCH_EVERY_MS) search();
    if (serverURL.isEmpty()) return;
  }
  // The next request goes out before this picture is drawn.
  if (static_cast<long>(millis() - nextAsk) >= 0 && !ask()) noPicture();
}

// -------------------------------------------------------------------- input

// Touches and keys have a task of their own. Neither a picture that arrives
// nor one that is drawn may delay them, or miss a short touch.
static WiFiClient touches;
// When the last one was sent, or 0 once it was answered.
static unsigned long sentAt = 0;

// Tell the application what the user did.
static void sendTouch(int x, int y) {
  char body[40];
  snprintf(body, sizeof(body), "{\"x\":%d,\"y\":%d}", x, y);
  portENTER_CRITICAL(&lock);
  const frame_link::Server to = shared.server;
  portEXIT_CRITICAL(&lock);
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

static void touched(int x, int y) {
  lastUse = millis();
  if (alone) hurry = true;
  else sendTouch(x, y);
}

static void readInput() {
  auto touch = M5.Touch.getDetail();
  if (touch.wasPressed()) touched(touch.x, touch.y);
  if (pretended >= 0) {
    const int place = pretended;
    pretended = -1;
    touched(place >> 16, place & 0xffff);
  }
}

// Computers look for screens. One that is free follows the first whose user
// adds it; one that is in use only tells that it is there.
static void listen() {
  static WiFiUDP network;
  static bool open = false;
  if (!open) open = network.begin(neighbours::PORT);
  while (network.parsePacket() > 0) {
    char text[neighbours::LONGEST], agent[17];
    const int size = network.read(text, sizeof(text) - 1);
    text[size > 0 ? size : 0] = 0;
    network.flush();
    const auto message = neighbours::read(text, deviceId);
    if (message.kind == neighbours::Message::None) continue;
    const bool order = message.kind == neighbours::Message::Order;
    frame_link::Server from;
    snprintf(from.host, sizeof(from.host), "%s", network.remoteIP().toString().c_str());
    from.port = message.port;
    portENTER_CRITICAL(&lock);
    memcpy(agent, shared.agent, sizeof(agent));
    // An answer may get lost, so an order may come twice.
    const bool free = shared.free, taken = order && (free || !strcmp(agent, message.agent));
    if (taken) {
      shared.offer = from;
      memcpy(shared.offerAgent, message.agent, sizeof(shared.offerAgent));
      shared.offered = true;
    }
    if (free && message.clock) shared.told = message.clock;
    portEXIT_CRITICAL(&lock);
    if (order && !taken) continue;
    if (order) snprintf(text, sizeof(text), "%s", neighbours::TAKEN);
    else neighbours::answer(text, sizeof(text), deviceId, MODEL, FIRMWARE_VERSION, battery, free, agent);
    network.beginPacket(network.remoteIP(), network.remotePort());
    network.print(text);
    network.endPacket();
  }
}

static void watchInput(void *) {
  unsigned long heard = 0;
  for (unsigned long last = millis();; delay(10)) {
    const unsigned long now = millis();
    if (now - last > blindFor) blindFor = now - last;
    last = now;
    M5.update();
    if (WiFi.status() != WL_CONNECTED) {
      touches.stop();
      continue;
    }
    if (now - heard >= 50) {
      heard = now;
      listen();
    }
    // The computer may be back at another address.
    if (alone) touches.stop();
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

static void readBattery() {
  if (batteryAt && millis() - batteryAt <= 60000) return;
  batteryAt = millis();
  int level = M5.Power.getBatteryLevel();
  battery = level >= 0 && level <= 100 ? level : -1;
  // It is being charged, or stays full.
  powered = battery >= 95 || M5.Power.isCharging() == m5::Power_Class::is_charging_t::is_charging;
}

static void savePower() {
  static int sleeping = -1;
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
  sheet = memory(picture::PLANE_SIZE, false);
  uint8_t *plane = memory(picture::PLANE_SIZE, true), *window = memory(Unpacker::WINDOW, true);
  uint8_t *unpacked = memory(pages::LETTERS_SIZE, false);
  auto *inflater = reinterpret_cast<tinfl_decompressor *>(memory(sizeof(tinfl_decompressor), true));
  if (!frame || !sheet || !plane || !window || !unpacked || !inflater) {
    M5.Display.println("Not enough PSRAM");
    while (true) delay(1000);
  }
  shown.begin(plane, frame);
  unpacker.begin(inflater, window);
  letters.open(unpacked, unpackAll(inflater, packedLetters, packedLettersEnd - packedLetters, unpacked, pages::LETTERS_SIZE));
  loadSettings();
  if (server.parse(serverURL.c_str())) kept = true;
  else serverURL = "";
  readTime();
  readBattery();
  lastUse = millis();
  if (ssid.isEmpty() || !connectWiFi()) {
    startPortal();
    return;
  }
  // Until the first picture is here.
  lost(texts::noComputer, kept ? texts::silent : removed ? texts::several : texts::searching);
  share();
  // On this core, because the driver of the panel uses the other one.
  xTaskCreatePinnedToCore(watchInput, "input", 6144, nullptr, 2, &inputTask, xPortGetCoreID());
}

void loop() {
  readUsb();
  readBattery();
  if (portalMode) {
    M5.update();
    names.processNextRequest();
    portal.handleClient();
    readAround();
    // A router that boots slower than the device must not leave it stuck in
    // setup mode: keep retrying saved Wi-Fi and restart once it connects.
    if (!ssid.isEmpty()) {
      if (WiFi.status() == WL_CONNECTED) ESP.restart();
      if (!looking && millis() - lastAttempt > 30000) {
        lastAttempt = millis();
        WiFi.begin(ssid.c_str(), password.c_str());
      }
    }
  } else if (WiFi.status() != WL_CONNECTED) {
    stopAsking();
    lost(texts::noWifi, texts::wifiLost);
    if (millis() - lastAttempt > 10000) {
      lastAttempt = millis();
      WiFi.reconnect();
    }
  } else {
    savePower();
    readShared();
    share();
    followPictures();
  }
  showClock();
  showPicture();
  cleanWhenQuiet();
  delay(portalMode ? 10 : 2);
}
