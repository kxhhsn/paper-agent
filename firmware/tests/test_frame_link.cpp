// g++ -std=c++17 -Wall -Wextra -Werror test_frame_link.cpp && ./a.out
#include <cassert>
#include <cstdio>
#include <string>
#include "../src/frame_link.h"
#include "../src/usb_setup.h"

using frame_link::Answer;
using frame_link::Server;

// What arrived as the body of the answer.
static std::string body;

static size_t feed(Answer &answer, const std::string &text, size_t step) {
  size_t used = 0;
  body.clear();
  while (used < text.size() && !answer.complete() && !answer.broken()) {
    size_t part = std::min(step, text.size() - used);
    used += answer.feed(reinterpret_cast<const uint8_t *>(text.data()) + used, part, [](const uint8_t *data, size_t size) {
      body.append(reinterpret_cast<const char *>(data), size);
      return body.find('!') == std::string::npos;
    });
  }
  return used;
}

static void answers() {
  const std::string picture = "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\nX-Frame-Version: 123456789\r\n"
                              "x-frame-base: 123456780\r\nx-idle: 42\r\nx-agent-id: 0123456789abcdef\r\nx-long: " +
                              std::string(500, 'a') + "\r\nContent-Length: 11\r\n\r\nhello world";
  // Packets may be cut anywhere, and bytes of a later answer are left alone.
  for (size_t step = 1; step <= picture.size() + 4; ++step) {
    Answer answer;
    assert(feed(answer, picture + "HTTP", step) == picture.size());
    assert(answer.complete() && !answer.unchanged() && answer.staysOpen());
    assert(answer.version() == 123456789 && answer.base() == 123456780 && answer.idle() == 42);
    assert(answer.length() == 11 && body == "hello world" && !strcmp(answer.agent(), "0123456789abcdef"));
  }
  for (const char *turned : {"403 Forbidden\r\nx-screen: waiting", "410 Gone\r\nx-screen: refused", "403 Forbidden", "410 Gone"}) {
    Answer answer;
    feed(answer, "HTTP/1.1 " + std::string(turned) + "\r\nx-clock: 1798070400\r\ncontent-length: 3\r\n\r\nabc", 4);
    assert(answer.broken() && answer.clock() == 1798070400);
    assert(answer.waiting() == !!strstr(turned, "waiting") && answer.refused() == !!strstr(turned, "refused"));
  }
  Answer same;
  feed(same, "HTTP/1.1 304 Not Modified\r\nx-frame-version: 7\r\nconnection: close\r\n\r\n", 5);
  assert(same.complete() && same.unchanged() && !same.staysOpen() && same.version() == 7);
  assert(!*same.agent() && same.base() == -1 && same.idle() == -1 && same.clock() == 0);
  for (const char *bad : {"HTTP/1.1 200 OK\r\n\r\n", "HTTP/1.1 200 OK\r\nContent-Length: 262145\r\n\r\n",
                          "HTTP/1.1 404 Not Found\r\nContent-Length: 3\r\n\r\nabc", "SSH-2.0\r\n",
                          "HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\n", "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
                          "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nno!no"}) {
    Answer answer;
    feed(answer, bad, 3);
    assert(answer.broken() && !answer.complete());
  }
}

static void addresses() {
  Server server;
  assert(server.parse("http://192.168.1.10:8765") && !strcmp(server.host, "192.168.1.10") && server.port == 8765 && !server.path[0]);
  assert(server.parse("HTTP://paper.local/") && !strcmp(server.host, "paper.local") && server.port == 80 && !server.path[0]);
  assert(server.parse("http://a:1/x/y/") && !strcmp(server.path, "/x/y"));
  for (const char *bad : {"https://a", "http://", "http://a:0", "http://a:99999", "http://a:x", "a", "http://a:1x"}) assert(!server.parse(bad));
}

static void setup() {
  usb_setup::Lines lines;
  const char *command = nullptr;
  auto type = [&](const std::string &text) {
    command = nullptr;
    for (char c : text) if (const char *found = lines.feed(c)) command = found;
    return command ? std::string(command) : std::string();
  };
  assert(type("noise\n@paper info\r\n") == "info");
  assert(type("@paper " + std::string(700, 'a') + "\n").empty());
  assert(type("@paper scan\n") == "scan");
  assert(type("T\n\n").empty());
  usb_setup::Settings s;
  // "家", "password", "http://a"
  assert(usb_setup::readSettings("e5aeb6 70617373776f7264 687474703a2f2f61", s));
  assert(!strcmp(s.ssid, "家") && !strcmp(s.password, "password") && !strcmp(s.server, "http://a"));
  assert(usb_setup::readSettings("61 - 687474703a2f2f61", s) && !s.password[0]);
  for (const char *bad : {"", "61", "61 -", "- - 687474703a2f2f61", "61 6161 687474703a2f2f61", "61 - 6674703a2f2f61", "6 - 687474703a2f2f61",
                          "61 - 687474703a2f2f61 61", "zz - 687474703a2f2f61", "00 - 687474703a2f2f61"}) {
    usb_setup::Settings other;
    assert(!usb_setup::readSettings(bad, other));
  }
  char url[161];
  assert(usb_setup::readServer("687474703a2f2f61", url) && !strcmp(url, "http://a"));
  for (const char *bad : {"", "-", "6674703a2f2f61", "687474703a2f2f61 61"}) assert(!usb_setup::readServer(bad, url));
  std::string longName;
  for (int i = 0; i < 33; ++i) longName += "61";
  assert(!usb_setup::readSettings((longName + " - 687474703a2f2f61").c_str(), s));
}

int main() {
  answers();
  addresses();
  setup();
  puts("frame link and usb setup: ok");
}
