// g++ -std=c++17 -Wall -Wextra -Werror test_refresh_plan.cpp && ./a.out
#include <cassert>
#include <cstdio>
#include <random>
#include "../src/refresh_plan.h"

using namespace refresh_plan;
static std::mt19937 dice(11);
static int roll(int from, int to) { return std::uniform_int_distribution<int>(from, to)(dice); }

static Rect tile(int row, int col) { return {col * TILE_W, row * TILE_H, TILE_W, TILE_H}; }

static Parts check(const Tiles &marked, const Rect &gray) {
  const Parts parts = plan(marked, gray);
  assert(parts.count >= 0 && parts.count <= Parts::MOST);
  bool covered[ROWS][COLS] = {};
  for (int i = 0; i < parts.count; ++i) {
    const Rect &r = parts.list[i].rect;
    assert(!r.empty() && r.x >= 0 && r.y >= 0 && r.x + r.w <= WIDTH && r.y + r.h <= HEIGHT);
    assert(r.x % TILE_W == 0 && r.w % TILE_W == 0 && r.y % TILE_H == 0 && r.h % TILE_H == 0);
    // Shades are refreshed slowly, everything else fast, and they come last.
    assert(parts.list[i].slow == r.touches(gray));
    assert(!i || parts.list[i].slow >= parts.list[i - 1].slow);
    for (int row = 0; row < ROWS; ++row) for (int col = 0; col < COLS; ++col) {
      covered[row][col] |= tile(row, col).touches(r);
      if (parts.list[i].slow && tile(row, col).touches(r)) assert(tile(row, col).touches(gray));
    }
  }
  for (int row = 0; row < ROWS; ++row) for (int col = 0; col < COLS; ++col) assert(!marked[row][col] || covered[row][col]);
  return parts;
}

static void parts() {
  Tiles none = {}, all;
  memset(all, 1, sizeof(all));
  assert(check(none, {}).count == 0);
  assert(check(all, {}).count == 1);
  // A page with a cover: around it fast, the cover itself slow.
  const Rect cover = {48, 108, 336, 336};
  Parts found = check(all, cover);
  assert(found.count <= 5 && found.list[found.count - 1].slow && !found.list[0].slow);
  // The selection moves from the first line of a list to the last one.
  Tiles moved = {};
  for (int col = 14; col < 29; ++col) moved[3][col] = moved[4][col] = moved[14][col] = moved[15][col] = true;
  found = check(moved, {});
  assert(found.count == 2 && found.list[0].rect == (Rect{448, 90, 480, 60}) && found.list[1].rect == (Rect{448, 420, 480, 60}));
  // To the next line: one part.
  memset(moved, 0, sizeof(moved));
  for (int col = 14; col < 29; ++col) moved[3][col] = moved[4][col] = moved[5][col] = moved[6][col] = true;
  assert(check(moved, {}).count == 1);
  // Lines of a text with ends at different places are one part as well.
  Tiles text = {};
  for (int row = 2; row < 16; ++row) for (int col = 2; col < 2 + 18 + row * 7 % 9; ++col) text[row][col] = true;
  assert(check(text, {}).count == 1);
  // Anything else still fits.
  for (int round = 0; round < 3000; ++round) {
    Tiles any = {};
    const int often = roll(1, 100);
    for (auto &row : any) for (bool &t : row) t = roll(1, 100) <= often;
    Rect gray = {};
    if (roll(0, 2)) gray = {roll(0, 110) * 8, roll(0, 500), 0, 0}, gray.w = roll(1, (WIDTH - gray.x) / 8) * 8, gray.h = roll(1, HEIGHT - gray.y);
    check(any, gray);
  }
}

static int cleaned(const Wear &wear) {
  Tiles tiles;
  int count = 0;
  if (!wear.worth(tiles)) return 0;
  for (const auto &row : tiles) for (bool t : row) count += t;
  return count;
}

static void traces() {
  Tiles all, minute = {};
  memset(all, 1, sizeof(all));
  minute[1][1] = minute[1][2] = true;
  const Rect panel = {0, 0, WIDTH, HEIGHT}, corner = {0, 0, 320, 90};
  Wear wear;
  wear.thorough(panel, 1000);
  assert(!cleaned(wear));
  wear.fast(all, panel, 5000);
  assert(!cleaned(wear));
  wear.fast(all, panel, 6000);
  assert(cleaned(wear) == ROWS * COLS);
  wear.thorough(panel, 30000);
  // Only the tiles that change are counted, not all of the rectangle.
  for (int i = 1; i < Wear::PLACE; ++i) wear.fast(minute, corner, 30000 + i * 60000);
  assert(!cleaned(wear));
  wear.fast(minute, corner, 5000000);
  assert(cleaned(wear) == 2);
  wear.thorough({32, 30, 64, 30}, 5100000);
  assert(!cleaned(wear));
  // Cut short: clean these again at the next occasion.
  wear.fast(minute, corner, 5100200);
  assert(cleaned(wear) == 2);
}

int main() {
  parts();
  traces();
  puts("refresh plan ok");
}
