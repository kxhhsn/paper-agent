#pragma once

// One HTTP connection that stays open. The panel asks for the next picture and
// the server answers as soon as there is one. This part only understands the
// answers, so it can be tested on a computer.
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

namespace frame_link {

struct Server {
  char host[128] = "";
  uint16_t port = 80;
  char path[64] = "";

  // Accepts http://host[:port][/path].
  bool parse(const char *url) {
    if (strncasecmp(url, "http://", 7) != 0) return false;
    const char *name = url + 7;
    size_t length = strcspn(name, ":/");
    if (length == 0 || length >= sizeof(host)) return false;
    memcpy(host, name, length);
    host[length] = 0;
    const char *rest = name + length;
    port = 80;
    if (*rest == ':') {
      char *end = nullptr;
      unsigned long value = strtoul(rest + 1, &end, 10);
      if (end == rest + 1 || value == 0 || value > 65535) return false;
      port = static_cast<uint16_t>(value);
      rest = end;
    }
    if (*rest && *rest != '/') return false;
    size_t tail = strlen(rest);
    while (tail && rest[tail - 1] == '/') --tail;
    if (tail >= sizeof(path)) return false;
    memcpy(path, rest, tail);
    path[tail] = 0;
    return true;
  }
};

class Answer {
 public:
  // No picture is larger.
  static constexpr size_t LIMIT = 256 * 1024;

  // Take the bytes that belong to this answer and return how many they were.
  // Those of its body go to `body`, which says whether they make sense.
  template <typename Sink>
  size_t feed(const uint8_t *data, size_t size, Sink body) {
    size_t used = 0;
    while (used < size && state_ == Head) {
      char c = static_cast<char>(data[used++]);
      if (c == '\n') {
        line_[fill_] = 0;
        line();
        fill_ = 0;
      } else if (c != '\r' && fill_ < sizeof(line_) - 1) {
        // The end of an overlong line is of no interest here.
        line_[fill_++] = c;
      }
    }
    if (state_ == Body && used < size) {
      size_t part = size - used < length_ - received_ ? size - used : length_ - received_;
      const bool fine = body(data + used, part);
      received_ += part;
      used += part;
      if (!fine) state_ = Broken;
      else if (received_ == length_) state_ = Complete;
    }
    return used;
  }

  bool complete() const { return state_ == Complete; }
  bool broken() const { return state_ == Broken; }
  bool unchanged() const { return status_ == 304; }
  bool staysOpen() const { return open_; }
  int status() const { return status_; }
  long version() const { return version_; }
  // The picture this one is the difference to, or -1 for a complete one.
  long base() const { return base_; }
  // For how many seconds nobody did anything with this screen, or -1.
  long idle() const { return idle_; }
  size_t length() const { return length_; }
  // What the computer calls itself.
  const char *agent() const { return agent_; }
  // The time on its wall in seconds, or 0.
  int64_t clock() const { return clock_; }
  // Why there are no pictures: the user has to add this screen first, or has
  // removed it.
  bool waiting() const { return status_ == 403 && !strcmp(standing_, "waiting"); }
  bool refused() const { return status_ == 410 && !strcmp(standing_, "refused"); }

 private:
  enum State { Head, Body, Complete, Broken };

  const char *value(const char *name) const {
    size_t length = strlen(name);
    if (strncasecmp(line_, name, length) != 0 || line_[length] != ':') return nullptr;
    const char *text = line_ + length + 1;
    while (*text == ' ') ++text;
    return text;
  }

  void line() {
    if (status_ == 0) {
      int minor = 0;
      if (sscanf(line_, "HTTP/1.%d %d", &minor, &status_) != 2 || status_ < 100) state_ = Broken;
      open_ = minor >= 1;
      return;
    }
    if (const char *text = value("Content-Length")) {
      char *end = nullptr;
      unsigned long size = strtoul(text, &end, 10);
      if (end == text || size > 0x7fffffffUL) state_ = Broken;
      length_ = size;
      sized_ = true;
    } else if (const char *text = value("X-Frame-Version")) {
      version_ = strtol(text, nullptr, 10);
    } else if (const char *text = value("X-Frame-Base")) {
      base_ = strtol(text, nullptr, 10);
    } else if (const char *text = value("X-Idle")) {
      idle_ = strtol(text, nullptr, 10);
    } else if (const char *text = value("X-Agent-Id")) {
      snprintf(agent_, sizeof(agent_), "%s", text);
    } else if (const char *text = value("X-Clock")) {
      clock_ = strtoll(text, nullptr, 10);
    } else if (const char *text = value("X-Screen")) {
      snprintf(standing_, sizeof(standing_), "%s", text);
    } else if (const char *text = value("Connection")) {
      if (strncasecmp(text, "close", 5) == 0) open_ = false;
    } else if (!line_[0]) {
      headEnds();
    }
  }

  void headEnds() {
    if (status_ == 304) {
      length_ = 0;
      state_ = Complete;
    } else if (status_ != 200 || !sized_ || length_ == 0 || length_ > LIMIT) {
      state_ = Broken;
    } else {
      state_ = Body;
    }
  }

  size_t length_ = 0, received_ = 0, fill_ = 0;
  char line_[128];
  char agent_[17] = "", standing_[12] = "";
  State state_ = Head;
  int status_ = 0;
  long version_ = -1, base_ = -1, idle_ = -1;
  int64_t clock_ = 0;
  bool open_ = false, sized_ = false;
};

}  // namespace frame_link
