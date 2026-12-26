#pragma once

// The time on the wall, as the computer tells it. A screen that is alone goes
// on by itself.
#include <stdint.h>

namespace wall_clock {

struct Moment {
  int year, month, day;
  // 0 is Sunday.
  int weekday, hour, minute, second;
};

// Seconds since the beginning of 1970, as if the wall showed UTC.
using Seconds = int64_t;
// Nobody asks a screen for the time before it was made.
constexpr Seconds EARLIEST = 1735689600, LATEST = 4102444800;

constexpr bool plausible(Seconds time) { return time >= EARLIEST && time < LATEST; }

// Days since the beginning of 1970. The year begins in March here, so that
// the day that comes every four years is its last one.
inline int64_t days(int year, int month, int day) {
  const int y = month > 2 ? year : year - 1, century = y / 400;
  const int inside = y - century * 400, since = (153 * (month + (month > 2 ? -3 : 9)) + 2) / 5 + day - 1;
  return century * 146097LL + inside * 365 + inside / 4 - inside / 100 + since - 719468;
}

inline Seconds seconds(const Moment &m) {
  return days(m.year, m.month, m.day) * 86400 + m.hour * 3600 + m.minute * 60 + m.second;
}

inline Moment moment(Seconds time) {
  const int64_t day = time / 86400;
  const int rest = static_cast<int>(time % 86400);
  Moment m = {1970 + static_cast<int>(day / 366), 1, 1, static_cast<int>((day + 4) % 7), rest / 3600, rest / 60 % 60, rest % 60};
  while (days(m.year + 1, 1, 1) <= day) ++m.year;
  while (m.month < 12 && days(m.year, m.month + 1, 1) <= day) ++m.month;
  m.day = static_cast<int>(day - days(m.year, m.month, 1)) + 1;
  return m;
}

class Clock {
 public:
  bool known() const { return known_; }

  // Returns whether it was wrong by more than a blink.
  bool set(Seconds time, uint32_t now) {
    if (!plausible(time)) return false;
    const Seconds difference = known_ ? time - this->now(now) : LATEST;
    if (difference >= -1 && difference <= 1) return false;
    time_ = time;
    at_ = now;
    known_ = true;
    return true;
  }

  // Has to be asked now and then, because the counter starts over after 49 days.
  Seconds now(uint32_t now) {
    const uint32_t passed = (now - at_) / 1000;
    time_ += passed;
    at_ += passed * 1000;
    return time_;
  }

 private:
  Seconds time_ = 0;
  uint32_t at_ = 0;
  bool known_ = false;
};

}  // namespace wall_clock
