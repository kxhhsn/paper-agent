#pragma once

// The picture of the panel and what changed in it. It arrives as a plane with
// one bit for every pixel, and perhaps one area in shades of gray. Usually
// only the difference to the last picture is sent, which is mostly zeros.
//
// Independent of Arduino, so that it can be tested on a computer.
#include <stddef.h>
#include <stdint.h>
#include <string.h>

namespace picture {

constexpr int WIDTH = 960, HEIGHT = 540;
// Eight pixels in a byte, the left one in the highest bit, 1 is white.
constexpr int PLANE_ROW = WIDTH / 8;
constexpr size_t PLANE_SIZE = PLANE_ROW * HEIGHT;
// Two pixels in a byte, the left one in the high half, 15 is white.
constexpr int FRAME_ROW = WIDTH / 2;
constexpr size_t FRAME_SIZE = FRAME_ROW * HEIGHT;
// Changes are noted for tiles of this size.
constexpr int TILE_W = 32, TILE_H = 30;
constexpr int COLS = WIDTH / TILE_W, ROWS = HEIGHT / TILE_H;
using Tiles = bool[ROWS][COLS];

struct Rect {
  int x, y, w, h;
  bool empty() const { return w <= 0 || h <= 0; }
  bool operator==(const Rect &o) const { return x == o.x && y == o.y && w == o.w && h == o.h; }
  bool touches(const Rect &o) const {
    return !empty() && !o.empty() && x < o.x + o.w && o.x < x + w && y < o.y + o.h && o.y < y + h;
  }
};

// Four bytes at an address divisible by four. The processor is slow with single ones.
inline uint32_t load(const uint8_t *from) {
  uint32_t word;
  memcpy(&word, __builtin_assume_aligned(from, 4), 4);
  return word;
}
inline void store(uint8_t *to, uint32_t word) { memcpy(__builtin_assume_aligned(to, 4), &word, 4); }

class Picture {
 public:
  // Which tiles have to be shown. They stay marked until they are.
  Tiles changed = {};
  // Where shades of gray are now, and where they are on the panel. Such pixels
  // need a slower refresh.
  Rect gray = {}, shownGray = {};

  void begin(uint8_t *plane, uint8_t *frame) {
    plane_ = plane;
    frame_ = frame;
    for (int v = 0; v < 256; ++v) {
      uint8_t pairs[4];
      for (int i = 0; i < 4; ++i) {
        pairs[i] = static_cast<uint8_t>((v >> (7 - i * 2) & 1 ? 0xf0 : 0) | (v >> (6 - i * 2) & 1 ? 0x0f : 0));
      }
      memcpy(&wide_[v], pairs, 4);
    }
    forget();
  }

  // The frame may live somewhere else, with the same contents.
  void move(uint8_t *frame) { frame_ = frame; }

  // Nothing is known any more: the next picture has to be a complete one, and
  // all of it has to be shown.
  void forget() {
    memset(plane_, 0xff, PLANE_SIZE);
    memset(frame_, 0xff, FRAME_SIZE);
    memset(changed, 1, sizeof(changed));
    gray = {};
  }

  // These changes were brought onto the panel.
  void noteShown(const Rect &r) {
    for (int row = r.y / TILE_H; row * TILE_H < r.y + r.h; ++row) {
      for (int col = r.x / TILE_W; col * TILE_W < r.x + r.w; ++col) changed[row][col] = false;
    }
  }

  // Start with a new picture, or with the difference to the present one.
  void start(bool difference) {
    difference_ = difference;
    at_ = headed_ = 0;
    next_ = {};
    state_ = Plane;
  }

  // Take unpacked bytes in their order; false if they make no sense. The
  // first one of a picture has to come from an address divisible by four, and
  // so on.
  bool add(const uint8_t *data, size_t size) {
    while (size) {
      size_t used = 0;
      if (state_ == Plane) used = plane(data, size);
      else if (state_ == Head) used = head(data, size);
      else if (state_ == Pixels) used = pixels(data, size);
      if (!used || state_ == Wrong) return false;
      data += used;
      size -= used;
    }
    return true;
  }

  bool complete() const { return state_ == Done; }
  // Everything but the shades is here.
  bool legible() const { return state_ == Pixels || state_ == Done; }

  // Something else was drawn over this part of the panel. Bring the picture
  // back, if that is possible without asking for it.
  bool restore(const Rect &r) {
    if (r.touches(gray)) return false;
    widen(r, gray);
    mark(r);
    return true;
  }

 private:
  enum State { Plane, Head, Pixels, Done, Wrong };
  // The kind of the gray area, then its place as four numbers.
  static constexpr size_t HEAD = 9;

  size_t plane(const uint8_t *data, size_t size) {
    const size_t part = size < PLANE_SIZE - at_ ? size : PLANE_SIZE - at_;
    if (difference_) plane<true>(data, data + part, at_);
    else plane<false>(data, data + part, at_);
    at_ += part;
    if (at_ == PLANE_SIZE) state_ = Head;
    return part;
  }

  template <bool DIFFERENCE>
  void plane(const uint8_t *data, const uint8_t *end, size_t place) {
    static_assert(TILE_W == 32, "a word belongs to one tile");
    const auto change = [&](int word) {
      return load(data + word * 4) ^ (DIFFERENCE ? 0 : load(plane_ + place + word * 4));
    };
    while (data < end) {
      if (place % 4 || end - data < 4) {
        const uint8_t now = DIFFERENCE ? plane_[place] ^ *data : *data;
        if (now != plane_[place]) {
          plane_[place] = now;
          store(frame_ + place * 4, wide_[now]);
          changed[place / PLANE_ROW / TILE_H][place % PLANE_ROW / 4] = true;
        }
        ++data;
        ++place;
        continue;
      }
      // Most of a picture stays as it is.
      while (end - data >= 32 && !(change(0) | change(1) | change(2) | change(3) | change(4) | change(5) | change(6) | change(7))) {
        data += 32;
        place += 32;
      }
      for (int i = 0; i < 8 && end - data >= 4; ++i, data += 4, place += 4) {
        const uint32_t bits = change(0);
        if (!bits) continue;
        const uint32_t now = load(plane_ + place) ^ bits;
        store(plane_ + place, now);
        for (int byte = 0; byte < 4; ++byte) {
          // The others may lie below shades.
          if (bits >> byte * 8 & 255) store(frame_ + (place + byte) * 4, wide_[now >> byte * 8 & 255]);
        }
        changed[place / PLANE_ROW / TILE_H][place % PLANE_ROW / 4] = true;
      }
    }
  }

  size_t head(const uint8_t *data, size_t size) {
    size_t used = 0;
    while (used < size && headed_ < HEAD) head_[headed_++] = data[used++];
    if (headed_ < HEAD) return used;
    at_ = 0;
    auto number = [&](int i) { return head_[1 + i * 2] | head_[2 + i * 2] << 8; };
    next_ = {number(0), number(1), number(2), number(3)};
    const bool fits = next_.x % 8 == 0 && next_.w % 8 == 0 && next_.x + next_.w <= WIDTH && next_.y + next_.h <= HEIGHT;
    const uint8_t kind = head_[0];
    if (kind == 2) {
      // The same shades at the same place.
      state_ = difference_ && next_ == gray && !gray.empty() ? Done : Wrong;
    } else if (kind > 1 || !fits || (kind == 1) == next_.empty()) {
      state_ = Wrong;
    } else {
      // Only the plane knows what is below shades that go. Those that stay
      // are still there, because the plane is white below them.
      const Rect old = gray;
      gray = next_;
      widen(old, gray);
      state_ = kind == 1 ? Pixels : Done;
    }
    return used;
  }

  size_t pixels(const uint8_t *data, size_t size) {
    const size_t row = gray.w / 2, bytes = row * gray.h;
    size_t used = 0;
    while (used < size && at_ < bytes) {
      const int x = gray.x + at_ % row * 2, y = gray.y + at_ / row;
      // Up to the next tile or the end of the row.
      size_t part = (TILE_W - x % TILE_W) / 2;
      if (part > row - at_ % row) part = row - at_ % row;
      if (part > size - used) part = size - used;
      uint8_t *old = frame_ + y * FRAME_ROW + x / 2;
      if (memcmp(old, data + used, part) != 0) {
        memcpy(old, data + used, part);
        changed[y / TILE_H][x / TILE_W] = true;
      }
      used += part;
      at_ += part;
    }
    if (at_ == bytes) state_ = Done;
    return used;
  }

  // Bring the plane back in one area, but not in the other.
  void widen(const Rect &r, const Rect &without) {
    for (int y = r.y; y < r.y + r.h; ++y) for (int x = r.x / 8; x < (r.x + r.w + 7) / 8; ++x) {
      const Rect pixels = {x * 8, y, 8, 1};
      uint8_t *old = frame_ + y * FRAME_ROW + x * 4;
      const uint32_t now = wide_[plane_[y * PLANE_ROW + x]];
      if (load(old) == now || pixels.touches(without)) continue;
      store(old, now);
      mark(pixels);
    }
  }

  void mark(const Rect &r) {
    if (r.empty()) return;
    for (int row = r.y / TILE_H; row <= (r.y + r.h - 1) / TILE_H; ++row) {
      for (int col = r.x / TILE_W; col <= (r.x + r.w - 1) / TILE_W; ++col) changed[row][col] = true;
    }
  }

  uint8_t *plane_ = nullptr, *frame_ = nullptr;
  // Four bytes of the frame for one of the plane.
  uint32_t wide_[256];
  uint8_t head_[HEAD];
  // Bytes of this part of the picture so far.
  size_t at_ = 0, headed_ = 0;
  Rect next_ = {};
  bool difference_ = false;
  State state_ = Done;
};

}  // namespace picture
