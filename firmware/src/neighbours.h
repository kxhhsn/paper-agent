#pragma once

// Short messages in the network, with which screens and computers find each
// other. A screen without a computer is asked for by one, or asks itself.
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <strings.h>

#include "wall_clock.h"

namespace neighbours {

// Screens listen here, and so does a computer unless its port was changed.
constexpr uint16_t PORT = 8765;
constexpr char LOOKING_FOR_COMPUTER[] = "paper-agent?", TAKEN[] = "paper-screen ok";
constexpr size_t LONGEST = 160;

// What a computer sends to screens.
struct Message {
  enum Kind { None, Question, Order } kind = None;
  // With a question comes the time.
  wall_clock::Seconds clock = 0;
  // An order is to follow the computer that sent it.
  uint16_t port = 0;
  char agent[17] = "";
};

inline Message read(const char *text, const char *screen) {
  Message message;
  char name[13] = "";
  unsigned port = 0;
  long long clock = 0;
  if (!strncmp(text, "paper-screen?", 13)) {
    message.kind = Message::Question;
    if (sscanf(text + 13, " %lld", &clock) == 1) message.clock = clock;
  } else if (sscanf(text, "paper-screen! %12s %u %16s", name, &port, message.agent) == 3 && !strcasecmp(name, screen) &&
             port > 0 && port <= 65535) {
    message.kind = Message::Order;
    message.port = static_cast<uint16_t>(port);
  }
  return message;
}

// What a screen tells about itself. The level of the battery may be -1.
inline int answer(char *out, size_t size, const char *screen, const char *model, const char *firmware, int battery, bool free,
                  const char *agent) {
  return snprintf(out, size, "paper-screen id=%s model=%s firmware=%s battery=%d state=%s agent=%s", screen, model, firmware,
                  battery, free ? "free" : "busy", agent);
}

// A computer that answered.
struct Computer {
  uint16_t port = 0;
  char agent[17] = "";
  wall_clock::Seconds clock = 0;

  bool read(const char *text) {
    unsigned number = 0;
    long long time = 0;
    const int found = sscanf(text, "paper-agent %u %16s %lld", &number, agent, &time);
    if (found < 2 || number == 0 || number > 65535) return false;
    port = static_cast<uint16_t>(number);
    clock = found == 3 ? time : 0;
    return true;
  }
};

}  // namespace neighbours
