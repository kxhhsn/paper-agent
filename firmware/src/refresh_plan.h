#pragma once

// Which parts of the panel are refreshed, and when traces of earlier pages are
// cleaned. Independent of Arduino, so that it can be tested on a computer.
#include <stdint.h>
#include <string.h>

#include "picture.h"

namespace refresh_plan {

using picture::COLS;
using picture::HEIGHT;
using picture::ROWS;
using picture::Rect;
using picture::TILE_H;
using picture::TILE_W;
using picture::Tiles;
using picture::WIDTH;

inline Rect around(const Rect &a, const Rect &b) {
  if (a.empty()) return b;
  if (b.empty()) return a;
  const int x = a.x < b.x ? a.x : b.x, y = a.y < b.y ? a.y : b.y;
  const int right = a.x + a.w > b.x + b.w ? a.x + a.w : b.x + b.w;
  const int bottom = a.y + a.h > b.y + b.h ? a.y + a.h : b.y + b.h;
  return {x, y, right - x, bottom - y};
}

// Tiles that are refreshed together.
struct Part {
  Rect rect;
  // Some of them show shades of gray, which takes a slow refresh. A fast one
  // would spoil them, so they are never joined with others.
  bool slow;
  int marked;

  int cells() const { return (rect.w / TILE_W) * (rect.h / TILE_H); }
};

struct Parts {
  // The driver of the panel begins with one of them in every frame, so more
  // are shown later. Shades take one of their own, and there may have to be
  // one on each side of them.
  static constexpr int FEW = 3, MOST = 5;
  Part list[MOST];
  int count;
};

// Cover the marked tiles with a few rectangles, those with shades last.
inline Parts plan(const Tiles &marked, const Rect &gray) {
  // Tiles further apart than this do not belong together. That leaves four
  // pieces of a row at most, and two more around the shades.
  constexpr int GAP = 8;
  Part pieces[ROWS * 6];
  int count = 0;
  for (int row = 0; row < ROWS; ++row) {
    int open = -1;
    for (int col = 0; col < COLS; ++col) {
      const Rect tile = {col * TILE_W, row * TILE_H, TILE_W, TILE_H};
      const bool slow = tile.touches(gray);
      if (open >= 0) {
        const Part &last = pieces[open];
        if (slow != last.slow || tile.x - last.rect.x - last.rect.w >= GAP * TILE_W) open = -1;
      }
      if (!marked[row][col]) continue;
      if (open < 0) pieces[open = count++] = {tile, slow, 0};
      pieces[open].rect = around(pieces[open].rect, tile);
      ++pieces[open].marked;
    }
  }
  const auto join = [&](int i, int j) {
    return Part{around(pieces[i].rect, pieces[j].rect), pieces[i].slow, pieces[i].marked + pieces[j].marked};
  };
  const auto fits = [&](int i, int j, const Part &both) {
    return pieces[i].slow == pieces[j].slow && (both.slow || !both.rect.touches(gray));
  };
  const auto replace = [&](int i, int j, const Part &both) {
    pieces[i] = both;
    pieces[j] = pieces[--count];
  };
  // Join what leaves few gaps, at most a third.
  for (int i = 0; i < count; ++i) for (int j = i + 1; j < count; ++j) {
    const Part both = join(i, j);
    if (!fits(i, j, both) || both.cells() * 2 > both.marked * 3) continue;
    replace(i, j, both);
    j = i;
  }
  // Then what leaves the fewest gaps. Only parts on different sides of the
  // shades cannot be joined.
  while (count > Parts::FEW) {
    int a = 0, b = 0, least = 0;
    for (int i = 0; i < count; ++i) for (int j = i + 1; j < count; ++j) {
      const Part both = join(i, j);
      const int gaps = both.cells() - both.marked;
      if (fits(i, j, both) && (a == b || gaps < least)) { a = i; b = j; least = gaps; }
    }
    if (a == b) break;
    replace(a, b, join(a, b));
  }
  Parts parts = {};
  for (int pass = 0; pass < 2; ++pass) for (int i = 0; i < count; ++i) {
    if (pieces[i].slow == (pass == 1)) parts.list[parts.count++] = pieces[i];
  }
  return parts;
}

// Fast refreshes leave traces of what was there before. This counts them for
// every tile since it was cleaned.
class Wear {
 public:
  // After turning pages all of the panel is cleaned, so that it looks the
  // same everywhere. A place that changes by itself, like the time, can wait.
  static constexpr int PAGES = 2, PLACE = 30;
  // How long a thorough refresh takes. A fast one before that spoils it.
  static constexpr uint32_t THOROUGH_MS = 500;

  void fast(const Tiles &changed, const Rect &r, uint32_t now) {
    const bool spoiled = now - cleanedAt_ < THOROUGH_MS;
    each(r, [&](int row, int col) {
      uint8_t &tile = tiles_[row][col];
      if (!changed[row][col]) return;
      if (spoiled && tile == 0) tile = PLACE;
      else if (tile < 255) ++tile;
    });
  }

  void thorough(const Rect &r, uint32_t now) {
    each(r, [&](int row, int col) { tiles_[row][col] = 0; });
    cleanedAt_ = now;
  }

  // Mark what is worth cleaning while nobody does anything.
  bool worth(Tiles &tiles) const {
    int turned = 0, places = 0;
    for (int row = 0; row < ROWS; ++row) for (int col = 0; col < COLS; ++col) {
      turned += tiles_[row][col] >= PAGES;
      places += tiles[row][col] = tiles_[row][col] >= PLACE;
    }
    if (turned * 3 >= ROWS * COLS) memset(tiles, 1, sizeof(Tiles));
    return places || turned * 3 >= ROWS * COLS;
  }

 private:
  template <typename Work>
  void each(const Rect &r, Work work) {
    for (int row = r.y / TILE_H; row * TILE_H < r.y + r.h; ++row) {
      for (int col = r.x / TILE_W; col * TILE_W < r.x + r.w; ++col) work(row, col);
    }
  }

  uint8_t tiles_[ROWS][COLS] = {};
  uint32_t cleanedAt_ = 0;
};

}  // namespace refresh_plan
