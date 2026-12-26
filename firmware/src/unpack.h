#pragma once

// Unpacks a picture while it still arrives. The decompressor is the one in the
// chip. The tests on a computer use one from the display library, which is the
// same except that it does not check the sum at the end.
#include <stddef.h>
#include <stdint.h>

#if defined(ESP_PLATFORM)
#include <rom/miniz.h>
#else
#define MINIZ_NO_ZLIB_COMPATIBLE_NAMES
#include "lgfx_miniz.h"
using tinfl_decompressor = lgfx_tinfl_decompressor;
#define tinfl_decompress lgfx_tinfl_decompress
#undef tinfl_init
#define tinfl_init lgfx_tinfl_init
#endif

#include "picture.h"

// Unpack something that is there as a whole. Returns its size, or 0.
inline size_t unpackAll(tinfl_decompressor *inflater, const uint8_t *data, size_t size, uint8_t *to, size_t room) {
  tinfl_init(inflater);
  const auto status = tinfl_decompress(inflater, data, &size, to, to, &room, TINFL_FLAG_PARSE_ZLIB_HEADER | TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
  return status == TINFL_STATUS_DONE ? room : 0;
}

class Unpacker {
 public:
  // Earlier bytes a zlib stream may repeat.
  static constexpr size_t WINDOW = 32768;

  void begin(tinfl_decompressor *inflater, uint8_t *window) {
    inflater_ = inflater;
    window_ = window;
  }

  void start() {
    tinfl_init(inflater_);
    place_ = 0;
    ended_ = false;
  }

  // Unpack some bytes and hand them on; false if they are no picture.
  bool add(const uint8_t *data, size_t size, picture::Picture &to) {
    if (ended_) return size == 0;
    for (;;) {
      size_t taken = size, made = WINDOW - place_;
      const auto status = tinfl_decompress(inflater_, data, &taken, window_, window_ + place_, &made,
                                           TINFL_FLAG_PARSE_ZLIB_HEADER | TINFL_FLAG_HAS_MORE_INPUT);
      data += taken;
      size -= taken;
      if (made) {
        if (!to.add(window_ + place_, made)) return false;
        place_ = (place_ + made) % WINDOW;
      }
      if (status < TINFL_STATUS_DONE) return false;
      if (status == TINFL_STATUS_DONE) {
        ended_ = to.complete();
        return ended_ && size == 0;
      }
      if (status == TINFL_STATUS_NEEDS_MORE_INPUT && size == 0) return true;
    }
  }

  bool complete() const { return ended_; }

 private:
  tinfl_decompressor *inflater_ = nullptr;
  uint8_t *window_ = nullptr;
  size_t place_ = 0;
  bool ended_ = false;
};
