// Pictures arrive packed, in pieces, and mostly as a difference. Whatever
// comes, the panel must show exactly the picture that was sent.
#include <zlib.h>
#include <cassert>
#include <cstdio>
#include <random>
#include <vector>
#include "../src/unpack.h"

using namespace picture;
using Bytes = std::vector<uint8_t>;
static std::mt19937 dice(7);
static int roll(int from, int to) { return std::uniform_int_distribution<int>(from, to)(dice); }

// A page the way the application sees it.
struct Page {
  Bytes plane = Bytes(PLANE_SIZE, 0xff), shades;
  Rect gray = {};

  void ink(int x, int y, bool black) {
    if (x >= gray.x && x < gray.x + gray.w && y >= gray.y && y < gray.y + gray.h) return;
    uint8_t &byte = plane[y * PLANE_ROW + x / 8];
    const uint8_t bit = 0x80 >> x % 8;
    byte = black ? byte & ~bit : byte | bit;
  }
  void block(int x, int y, int w, int h, bool black) {
    for (int j = y; j < y + h; ++j) for (int i = x; i < x + w; ++i) ink(i, j, black);
  }
  // Below shades the plane is white.
  void cover(Rect r) {
    gray = {};
    block(r.x, r.y, r.w, r.h, false);
    gray = r;
    shades.resize(static_cast<size_t>(r.w / 2) * r.h);
    for (auto &pair : shades) pair = static_cast<uint8_t>(roll(0, 255));
  }
  void uncover() { gray = {}; shades.clear(); }

  Bytes frame() const {
    Bytes out(FRAME_SIZE);
    for (int y = 0; y < HEIGHT; ++y) for (int x = 0; x < WIDTH; ++x) {
      const int v = plane[y * PLANE_ROW + x / 8] >> (7 - x % 8) & 1 ? 15 : 0;
      out[y * FRAME_ROW + x / 2] |= x % 2 ? v : v << 4;
    }
    for (int y = 0; y < gray.h; ++y) memcpy(&out[(gray.y + y) * FRAME_ROW + gray.x / 2], &shades[y * gray.w / 2], gray.w / 2);
    return out;
  }

  // Everything, or the difference to an earlier page.
  Bytes body(const Page *old) const {
    Bytes out = plane;
    if (old) for (size_t i = 0; i < PLANE_SIZE; ++i) out[i] ^= old->plane[i];
    const bool same = old && !gray.empty() && old->gray == gray && old->shades == shades;
    out.push_back(gray.empty() ? 0 : same ? 2 : 1);
    for (int v : {gray.x, gray.y, gray.w, gray.h}) { out.push_back(v & 255); out.push_back(v >> 8); }
    if (!gray.empty() && !same) out.insert(out.end(), shades.begin(), shades.end());
    return out;
  }
};

static Bytes packed(const Bytes &raw) {
  uLongf size = compressBound(raw.size());
  Bytes out(size);
  assert(compress2(out.data(), &size, raw.data(), raw.size(), 4) == Z_OK);
  out.resize(size);
  return out;
}

struct Device {
  Bytes plane = Bytes(PLANE_SIZE), frame = Bytes(FRAME_SIZE), window = Bytes(Unpacker::WINDOW);
  tinfl_decompressor inflater;
  Picture shown;
  Unpacker unpacker;

  Device() { shown.begin(plane.data(), frame.data()); unpacker.begin(&inflater, window.data()); }

  bool take(const Bytes &data, bool difference, size_t step) {
    unpacker.start();
    shown.start(difference);
    for (size_t at = 0; at < data.size(); at += step) {
      if (!unpacker.add(&data[at], std::min(step, data.size() - at), shown)) return false;
    }
    return unpacker.complete();
  }
};

static void change(Page &page) {
  switch (roll(0, 5)) {
    case 0: page = Page(); for (int i = 0; i < 40; ++i) page.block(roll(0, 900), roll(0, 500), roll(1, 60), roll(1, 40), true); break;
    case 1: page.cover({roll(0, 80) * 8, roll(0, 300), roll(1, 30) * 8, roll(1, 200)}); break;
    case 2: page.uncover(); break;
    default: page.block(roll(0, 800), roll(0, 400), roll(1, 160), roll(1, 140), roll(0, 1)); break;
  }
}

static void sequences() {
  Device device;
  Page page, before;
  bool known = false;
  for (int turn = 0; turn < 400; ++turn) {
    change(page);
    const Bytes old = device.frame, now = page.frame();
    const bool difference = known && roll(0, 3) > 0;
    memset(device.shown.changed, 0, sizeof(Tiles));
    const size_t steps[] = {1, 7, 1460, 5000, 1 << 20};
    assert(device.take(packed(page.body(difference ? &before : nullptr)), difference, steps[turn % 5]));
    assert(device.frame == now);
    // Exactly what looks different now is marked.
    for (int row = 0; row < ROWS; ++row) for (int col = 0; col < COLS; ++col) {
      bool differs = false;
      for (int y = row * TILE_H; y < (row + 1) * TILE_H; ++y) differs |= memcmp(&old[y * FRAME_ROW + col * TILE_W / 2], &now[y * FRAME_ROW + col * TILE_W / 2], TILE_W / 2) != 0;
      assert(device.shown.changed[row][col] == differs);
    }
    device.shown.noteShown({0, 0, WIDTH, HEIGHT});
    device.shown.shownGray = device.shown.gray;
    before = page;
    known = true;
    // Something else is drawn over a part, and goes again.
    if (roll(0, 9) == 0) {
      const Rect sign = {roll(300, 900), 0, 60, 48};
      for (int y = 0; y < sign.h; ++y) memset(&device.frame[y * FRAME_ROW + sign.x / 2], 0, sign.w / 2);
      if (device.shown.restore(sign)) assert(device.frame == now);
      else { assert(sign.touches(page.gray)); device.shown.forget(); known = false; }
    }
    // A picture stops halfway. After that only a complete one helps.
    if (roll(0, 9) == 0) {
      change(page);
      Bytes part = packed(page.body(&before));
      part.resize(part.size() / 2);
      assert(!device.take(part, true, 1460));
      assert(device.take(packed(page.body(nullptr)), false, 1460) && device.frame == page.frame());
      before = page;
    }
  }
}

static void nonsense() {
  Page page;
  page.block(100, 100, 300, 20, true);
  page.cover({400, 200, 80, 60});
  const Bytes good = packed(page.body(nullptr));
  assert(Device().take(good, false, 999));
  Bytes bad = good; bad.push_back(0);
  assert(!Device().take(bad, false, 999));
  bad = good; bad.pop_back();
  assert(!Device().take(bad, false, 999));
  assert(!Device().take(Bytes(1000, 0x55), false, 100));
  // The same shades as before, but there are none.
  Bytes raw = page.body(nullptr); raw[PLANE_SIZE] = 2; raw.resize(PLANE_SIZE + 9);
  assert(!Device().take(packed(raw), true, 999));
  // Areas that do not fit: too wide, uneven, empty, of an unknown kind.
  const auto area = [&](int kind, int x, int y, int w, int h) {
    Bytes b(PLANE_SIZE, 0xff);
    b.push_back(kind);
    for (int v : {x, y, w, h}) { b.push_back(v & 255); b.push_back(v >> 8); }
    b.resize(b.size() + static_cast<size_t>(w / 2) * h);
    return packed(b);
  };
  assert(Device().take(area(1, 0, 0, 960, 540), false, 999));
  for (const Bytes &b : {area(1, 8, 0, 960, 540), area(1, 0, 1, 960, 540), area(1, 4, 0, 8, 8), area(1, 0, 0, 12, 8), area(1, 0, 0, 0, 8),
                         area(3, 0, 0, 8, 8), area(0, 0, 0, 8, 8)}) {
    assert(!Device().take(b, false, 999));
  }
}

int main() {
  sequences();
  nonsense();
  puts("picture ok");
}
