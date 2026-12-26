// The pages the firmware shows by itself, and the time. Give it a folder to
// look at them.
#include <cassert>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>
#include <string>
#include <vector>

#include "../src/neighbours.h"
#include "../src/pages.h"
#include "../src/refresh_plan.h"
#include "../src/unpack.h"

using namespace pages;
using Plane = std::vector<uint8_t>;

static std::vector<uint8_t> file;
static Letters letters;

static void open() {
  std::ifstream in("../letters.bin", std::ios::binary);
  const std::vector<char> packed(std::istreambuf_iterator<char>(in), {});
  const auto *from = reinterpret_cast<const uint8_t *>(packed.data());
  static tinfl_decompressor inflater;
  file.resize(LETTERS_SIZE);
  assert(unpackAll(&inflater, from, packed.size(), file.data(), 1000) == 0 && unpackAll(&inflater, from, 1000, file.data(), LETTERS_SIZE) == 0);
  const size_t size = unpackAll(&inflater, from, packed.size(), file.data(), LETTERS_SIZE);
  file.resize(size);
  assert(letters.open(file.data(), size));
  Letters broken;
  assert(!broken.open(file.data(), size - 1) && !broken.open(file.data(), 1));
}

// Every letter of a text is there, and it is not wider than the place for it.
static int complete(Font font, const char *text) {
  Plane plane(PLANE_SIZE);
  Canvas canvas(plane.data(), letters);
  for (const char *at = text; *at;) {
    char one[5] = "";
    int length = 1;
    while ((at[length] & 0xc0) == 0x80) ++length;
    memcpy(one, at, length);
    if (canvas.width(font, one) <= 0) {
      printf("no letter for %s in %s\n", one, text);
      assert(false);
    }
    at += length;
  }
  return canvas.width(font, text);
}

static void everythingCanBeWritten() {
  const char *hotspot = "Paper-Setup-WWWW";
  char text[128];
  for (int day = 0; day < 7; ++day) {
    snprintf(text, sizeof(text), "28 月 28 日  星期%.3s", texts::weekdays + day * 3);
    assert(complete(Head, text) < 840);
  }
  assert(complete(Head, texts::setUp) < 500 && complete(Time, "0123456789:-") > 0 && complete(Small, "0123456789%") > 0);
  int label = 0;
  for (const char *one : {texts::noWifi, texts::noComputer, texts::notAdded}) label = std::max(label, complete(Label, one));
  snprintf(text, sizeof(text), texts::hotspot, hotspot);
  for (const char *one : {static_cast<const char *>(text), texts::wifiLost, texts::silent, texts::searching, texts::several, texts::waiting,
                          texts::tooOld}) {
    const int width = complete(Text, one);
    if (60 + label + 58 + width > 906) printf("%d too wide: %s\n", 60 + label + 58 + width - 906, one);
    assert(60 + label + 58 + width <= 906);
  }
  snprintf(text, sizeof(text), texts::step1, hotspot);
  for (const char *one : {static_cast<const char *>(text), texts::step2, texts::step2more, texts::step3}) {
    if (complete(Text, one) > 580) printf("%d: %s\n", complete(Text, one), one);
    assert(complete(Text, one) <= 580);
  }
  assert(complete(Text, texts::cable) <= 840);
}

static void save(const char *folder, const char *name, const Plane &plane) {
  if (!folder) return;
  std::ofstream out(std::string(folder) + "/" + name + ".pbm", std::ios::binary);
  out << "P4\n960 540\n";
  for (uint8_t byte : plane) out.put(static_cast<char>(~byte));
}

static Plane clockPage(const Standby &page) {
  Plane plane(PLANE_SIZE);
  Canvas canvas(plane.data(), letters);
  draw(canvas, page);
  return plane;
}

static void theClock(const char *folder) {
  const int64_t minute = wall_clock::seconds({2026, 12, 24, 0, 21, 17, 0}) / 60;
  const Standby page = {minute, 86, texts::noComputer, texts::silent};
  const Plane now = clockPage(page);
  save(folder, "standby", now);
  save(folder, "unknown", clockPage({-1, -1, texts::noWifi, texts::wifiLost}));
  save(folder, "waiting", clockPage({minute, 100, texts::notAdded, texts::waiting}));
  // Nothing but the time changes with the next minute, and it takes the way
  // of a picture.
  std::vector<uint8_t> known(PLANE_SIZE), frame(picture::FRAME_SIZE);
  picture::Picture shown;
  shown.begin(known.data(), frame.data());
  shown.take(now.data());
  assert(shown.complete());
  shown.noteShown({0, 0, WIDTH, HEIGHT});
  Standby later = page;
  later.minute += 1;
  assert(!(later == page));
  const Plane next = clockPage(later);
  shown.take(next.data());
  const auto parts = refresh_plan::plan(shown.changed, {});
  assert(parts.count == 1 && !parts.list[0].slow && parts.list[0].rect.w <= 256 && parts.list[0].rect.y >= 60 &&
         parts.list[0].rect.y + parts.list[0].rect.h <= 330);
}

static void theSetup(const char *folder) {
  Plane plane(PLANE_SIZE);
  Canvas canvas(plane.data(), letters);
  setUp(canvas, "Paper-Setup-3456", "PaperS3 · 固件 1.5.0", 29, [](int x, int y) { return (x * 7 + y * 3 + x * y) % 3 == 0; });
  save(folder, "setup", plane);
}

static void theTime() {
  using namespace wall_clock;
  for (const Moment &m : {Moment{2026, 12, 24, 4, 21, 19, 5}, Moment{2028, 2, 29, 2, 0, 0, 0}, Moment{2027, 1, 1, 5, 23, 59, 59},
                          Moment{2025, 1, 1, 3, 0, 0, 0}, Moment{2099, 12, 31, 4, 12, 0, 1}}) {
    const Moment back = moment(seconds(m));
    assert(back.year == m.year && back.month == m.month && back.day == m.day && back.weekday == m.weekday);
    assert(back.hour == m.hour && back.minute == m.minute && back.second == m.second);
  }
  assert(seconds({1970, 1, 2, 0, 0, 0, 1}) == 86401 && seconds({2026, 12, 24, 0, 0, 0, 0}) == 1798070400);
  Clock clock;
  assert(!clock.known() && !clock.set(5, 0));
  // The counter of the device starts over.
  assert(clock.set(1798070400, 4294967000u) && clock.known());
  assert(clock.now(4294967295u) == 1798070400 && clock.now(5000) == 1798070405);
  assert(!clock.set(1798070406, 5000) && clock.set(1798070500, 5000) && clock.now(65000) == 1798070560);
}

static void theNeighbours() {
  using namespace neighbours;
  const char *me = "e8f60a123456";
  assert(read("paper-screen? 1798070400", me).kind == Message::Question && read("paper-screen? 1798070400", me).clock == 1798070400);
  assert(read("paper-screen?", me).kind == Message::Question && read("paper-screen?", me).clock == 0);
  const Message order = read("paper-screen! E8F60A123456 8765 0123456789abcdef", me);
  assert(order.kind == Message::Order && order.port == 8765 && !strcmp(order.agent, "0123456789abcdef"));
  for (const char *bad : {"paper-screen! 000000000000 8765 ab", "paper-screen! e8f60a123456 0 ab", "paper-screen! e8f60a123456 99999 ab",
                          "paper-screen! e8f60a123456 8765", "paper-agent?", ""}) assert(read(bad, me).kind == Message::None);
  char text[LONGEST];
  const int size = answer(text, sizeof(text), me, "PaperS3", "1.5.0", -1, true, "");
  assert(size > 0 && size < static_cast<int>(sizeof(text)) &&
         !strcmp(text, "paper-screen id=e8f60a123456 model=PaperS3 firmware=1.5.0 battery=-1 state=free agent="));
  Computer computer;
  assert(computer.read("paper-agent 8765 0123456789abcdef 1798070400") && computer.port == 8765 && computer.clock == 1798070400);
  assert(computer.read("paper-agent 9000 ab") && computer.port == 9000 && !strcmp(computer.agent, "ab") && computer.clock == 0);
  assert(!computer.read("paper-agent 0 ab") && !computer.read("paper-agent 8765") && !computer.read("paper-screen ok"));
}

int main(int count, char **words) {
  open();
  everythingCanBeWritten();
  theClock(count > 1 ? words[1] : nullptr);
  theSetup(count > 1 ? words[1] : nullptr);
  theTime();
  theNeighbours();
  puts("pages ok");
}
