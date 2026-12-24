#pragma once

// Settings over the USB cable. The Paper Agent application sends lines that
// start with "@paper "; texts are hexadecimal UTF-8, "-" stands for nothing.
#include <stddef.h>
#include <stdint.h>
#include <string.h>

namespace usb_setup {

constexpr char kPrefix[] = "@paper ";

struct Settings {
  char ssid[33] = "", password[65] = "", server[161] = "";
};

inline int nibble(char c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  return -1;
}

// Read one text and move on to the next word.
inline bool readText(const char *&input, char *output, size_t size) {
  while (*input == ' ') ++input;
  size_t length = 0;
  if (*input == '-') {
    ++input;
  } else {
    if (!*input) return false;
    while (*input && *input != ' ') {
      int high = nibble(input[0]), low = high < 0 ? -1 : nibble(input[1]);
      if (low < 0 || length + 1 >= size || (high | low) == 0) return false;
      output[length++] = static_cast<char>(high << 4 | low);
      input += 2;
    }
  }
  output[length] = 0;
  return *input == 0 || *input == ' ';
}

// The three words behind "set".
inline bool readSettings(const char *input, Settings &out) {
  if (!readText(input, out.ssid, sizeof(out.ssid)) || !readText(input, out.password, sizeof(out.password)) ||
      !readText(input, out.server, sizeof(out.server)) || *input) return false;
  size_t password = strlen(out.password);
  return out.ssid[0] && (password == 0 || password >= 8) && strncmp(out.server, "http://", 7) == 0;
}

// The word behind "server": another computer in the same network.
inline bool readServer(const char *input, char (&out)[161]) {
  return readText(input, out, sizeof(out)) && !*input && strncmp(out, "http://", 7) == 0;
}

// Collects characters until a line is complete.
class Lines {
 public:
  // Returns the command behind the prefix, or nullptr.
  const char *feed(char c) {
    if (c != '\n' && c != '\r') {
      if (fill_ < sizeof(text_) - 1) text_[fill_++] = c;
      else overlong_ = true;
      return nullptr;
    }
    text_[fill_] = 0;
    bool wanted = fill_ > 0 && !overlong_ && strncmp(text_, kPrefix, sizeof(kPrefix) - 1) == 0;
    fill_ = 0;
    overlong_ = false;
    return wanted ? text_ + sizeof(kPrefix) - 1 : nullptr;
  }

 private:
  char text_[600];
  size_t fill_ = 0;
  bool overlong_ = false;
};

}  // namespace usb_setup
