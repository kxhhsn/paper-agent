#pragma once

// The pages the firmware shows by itself: a clock while there are no pictures
// from the computer, and how to set up the Wi-Fi. They are drawn into a plane
// like the one of a picture and take the same way to the panel.
//
// Independent of Arduino, so that it can be tested on a computer.
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "picture.h"
#include "texts.h"
#include "wall_clock.h"

namespace pages {

using picture::HEIGHT;
using picture::PLANE_ROW;
using picture::PLANE_SIZE;
using picture::WIDTH;

// The same order as in examples/firmware_letters.rs.
enum Font : uint16_t { Time, Head, Label, Text, Small };
// Signs among the letters.
constexpr uint16_t BATTERY = 0xe000, LABEL_LEFT = 0xe001, LABEL_RIGHT = 0xe002;

struct Letter {
  uint16_t code, font;
  // From the place of the pen, in the middle of a line, to the upper left corner.
  int16_t left, top;
  // Eight pixels in a byte, the left one in the highest bit, 1 is black.
  uint16_t width, height, advance;
  const uint8_t *bits;
};

// More than all letters take unpacked.
constexpr size_t LETTERS_SIZE = 96 * 1024;

// The file made by examples/firmware_letters.rs, unpacked.
class Letters {
 public:
  bool open(const uint8_t *data, size_t size) {
    count_ = 0;
    if (size < 2) return false;
    const int count = number(data);
    const size_t head = 2 + count * ENTRY;
    if (!count || size < head) return false;
    size_t used = head;
    data_ = data;
    for (int i = 0; i < count; ++i) {
      const Letter one = read(i, 0);
      used += bytes(one);
    }
    if (used != size) return false;
    count_ = count;
    return true;
  }

  // False if there is no such letter.
  bool find(Font font, uint16_t code, Letter &out) const {
    size_t at = 2 + count_ * ENTRY;
    for (int i = 0; i < count_; ++i) {
      out = read(i, at);
      if (out.code == code && out.font == font) return true;
      at += bytes(out);
    }
    return false;
  }

 private:
  static constexpr size_t ENTRY = 14;

  static uint16_t number(const uint8_t *at) { return static_cast<uint16_t>(at[0] | at[1] << 8); }
  static size_t bytes(const Letter &one) { return static_cast<size_t>((one.width + 7) / 8) * one.height; }
  Letter read(int i, size_t at) const {
    const uint8_t *entry = data_ + 2 + i * ENTRY;
    const auto value = [&](int n) { return number(entry + n * 2); };
    return {value(0), value(1), static_cast<int16_t>(value(2)), static_cast<int16_t>(value(3)), value(4), value(5), value(6), data_ + at};
  }

  const uint8_t *data_ = nullptr;
  int count_ = 0;
};

enum class Align { Left, Middle, Right };

class Canvas {
 public:
  Canvas(uint8_t *plane, const Letters &letters) : plane_(plane), letters_(letters) { memset(plane_, 0xff, PLANE_SIZE); }

  void fill(int x, int y, int w, int h) {
    for (int row = y; row < y + h; ++row) for (int col = x; col < x + w; ++col) dot(col, row, true);
  }

  int width(Font font, const char *text) const {
    int sum = 0;
    Letter one;
    while (const uint16_t code = next(text)) sum += letters_.find(font, code, one) ? one.advance : 0;
    return sum;
  }

  // One line around `y`. Returns where it ends.
  int text(Font font, const char *text, int x, int y, Align align = Align::Left, bool black = true) {
    if (align == Align::Middle) x -= (width(font, text) + 1) / 2;
    if (align == Align::Right) x -= width(font, text);
    while (const uint16_t code = next(text)) x += sign(font, code, x, y, black);
    return x;
  }

  // Returns how far the pen moves.
  int sign(Font font, uint16_t code, int x, int y, bool black = true) {
    Letter one;
    if (!letters_.find(font, code, one)) return 0;
    const int row = (one.width + 7) / 8;
    for (int dy = 0; dy < one.height; ++dy) for (int dx = 0; dx < one.width; ++dx) {
      if (one.bits[dy * row + dx / 8] >> (7 - dx % 8) & 1) dot(x + one.left + dx, y + one.top + dy, black);
    }
    return one.advance;
  }

 private:
  void dot(int x, int y, bool black) {
    if (x < 0 || y < 0 || x >= WIDTH || y >= HEIGHT) return;
    uint8_t &byte = plane_[y * PLANE_ROW + x / 8];
    const uint8_t bit = static_cast<uint8_t>(0x80 >> x % 8);
    byte = static_cast<uint8_t>(black ? byte & ~bit : byte | bit);
  }

  // The next character of a UTF-8 text, or 0 at its end.
  static uint16_t next(const char *&text) {
    const uint8_t first = static_cast<uint8_t>(*text);
    if (!first) return 0;
    ++text;
    if (first < 0x80) return first;
    const int more = first >= 0xf0 ? 3 : first >= 0xe0 ? 2 : 1;
    uint32_t code = first & (0x3f >> more);
    for (int i = 0; i < more && (*text & 0xc0) == 0x80; ++i) code = code << 6 | (*text++ & 0x3f);
    // There are no letters beyond.
    return code && code <= 0xffff ? static_cast<uint16_t>(code) : '?';
  }

  uint8_t *plane_;
  const Letters &letters_;
};

// What the clock shows. It is drawn again when any of it changes.
struct Standby {
  // Minutes since the beginning of 1970, or -1 if nobody told the time yet.
  int64_t minute;
  // In percent, or -1.
  int battery;
  const char *label, *advice;

  bool operator==(const Standby &o) const {
    return minute == o.minute && battery == o.battery && label == o.label && advice == o.advice;
  }
};

// The clock looks like the one of the application, with the charge and a
// reason why there is nothing else.
inline void draw(Canvas &to, const Standby &page) {
  char text[64];
  if (page.battery >= 0) {
    // The same sign as on the start page. What stands beside the number must
    // not move with it.
    constexpr int RIGHT = 900, Y = 40;
    const int left = RIGHT - to.width(Small, "100%") - 57;
    snprintf(text, sizeof(text), "%d%%", page.battery);
    to.text(Small, text, RIGHT, Y, Align::Right);
    to.sign(Small, BATTERY, left, Y);
    to.fill(left + 4, Y - 7, 37 * (page.battery < 100 ? page.battery : 100) / 100, 15);
  }
  if (page.minute < 0) {
    to.text(Time, "--:--", 480, 200, Align::Middle);
  } else {
    const auto now = wall_clock::moment(page.minute * 60);
    snprintf(text, sizeof(text), "%02d:%02d", now.hour, now.minute);
    to.text(Time, text, 480, 200, Align::Middle);
    // Each of these letters is three bytes long.
    snprintf(text, sizeof(text), "%.3s", texts::weekdays + now.weekday * 3);
    const char day[4] = {text[0], text[1], text[2], 0};
    snprintf(text, sizeof(text), texts::date, now.month, now.day, day);
    to.text(Head, text, 480, 386, Align::Middle);
  }
  to.fill(60, 432, 841, 2);
  constexpr int LEFT = 60, Y = 486;
  const int width = to.width(Label, page.label);
  to.sign(Label, LABEL_LEFT, LEFT, Y);
  to.fill(LEFT + 26, Y - 26, width - 16, 53);
  to.sign(Label, LABEL_RIGHT, LEFT + width + 10, Y);
  to.text(Label, page.label, LEFT + 18, Y, Align::Left, false);
  to.text(Text, page.advice, LEFT + width + 58, Y);
}

// How to give the screen a Wi-Fi. `dark` tells which squares of the code that
// leads a phone into the network are black.
template <typename Dark>
void setUp(Canvas &to, const char *hotspot, const char *about, int squares, Dark dark) {
  char text[96];
  to.text(Head, texts::setUp, 60, 78);
  to.fill(60, 124, 841, 2);
  constexpr int SIZE = 8, TOP = 160;
  const int left = 900 - squares * SIZE;
  for (int y = 0; y < squares; ++y) for (int x = 0; x < squares; ++x) {
    if (dark(x, y)) to.fill(left + x * SIZE, TOP + y * SIZE, SIZE, SIZE);
  }
  snprintf(text, sizeof(text), texts::step1, hotspot);
  to.text(Text, text, 60, 180);
  to.text(Text, texts::step2, 60, 240);
  to.text(Text, texts::step2more, 60, 284);
  to.text(Text, texts::step3, 60, 344);
  to.fill(60, 432, 841, 2);
  to.text(Text, texts::cable, 60, 486);
  to.text(Text, about, 900, 78, Align::Right);
}

}  // namespace pages
