// g++ -std=c++17 -Wall -Wextra -Werror test_portal_page.cpp && ./a.out
#include <cassert>
#include <cstdio>
#include <string>
#include "../src/portal_page.h"

using portal_page::Networks;

static std::string names(const Networks &networks) {
  std::string all;
  for (int i = 0; i < networks.count(); ++i) all += std::string(networks[i].name) + ' ' + std::to_string(networks[i].signal) + ' ';
  return all;
}

static bool has(const std::string &page, const char *text) { return page.find(text) != std::string::npos; }

static void strongestFirst() {
  Networks networks;
  networks.add("weak", -80, false);
  networks.add("strong", -40, false);
  networks.add("", -20, true);
  networks.add("a name of more than 32 characters", -30, false);
  assert(names(networks) == "strong -40 weak -80 ");
  // The same network from several senders.
  networks.add("weak", -50, false);
  networks.add("weak", -90, false);
  networks.add("strong", -45, false);
  assert(names(networks) == "strong -40 weak -50 ");
  networks.add("weak", -30, true);
  assert(names(networks) == "weak -30 strong -40 " && networks[0].open && !networks[1].open);
  networks.clear();
  assert(networks.count() == 0);
}

static void onlySoMany() {
  Networks networks;
  for (int i = 0; i < 40; ++i) networks.add(("n" + std::to_string(i % 20)).c_str(), -90 + (i * 7) % 60, false);
  assert(networks.count() == 12);
  for (int i = 1; i < 12; ++i) {
    assert(networks[i - 1].signal >= networks[i].signal);
    for (int k = 0; k < i; ++k) assert(strcmp(networks[i].name, networks[k].name));
  }
  const int weakest = networks[11].signal;
  networks.add("too weak", weakest - 1, false);
  assert(networks.count() == 12 && networks[11].signal == weakest && strcmp(networks[11].name, "too weak"));
  networks.add("best", -1, false);
  assert(networks.count() == 12 && !strcmp(networks[0].name, "best"));
}

static void pages() {
  Networks networks;
  std::string page = portal_page::make<std::string>(networks, true);
  assert(has(page, "正在查找") && has(page, "http-equiv=\"refresh\"") && !has(page, "没有找到"));
  page = portal_page::make<std::string>(networks, false);
  assert(has(page, "没有找到") && !has(page, "refresh") && has(page, "name=\"ssid\"") && has(page, "action=\"/save\""));
  networks.add("a \"b\" <script>&amp;'", -58, false);
  networks.add("客厅", -70, true);
  networks.add("far", -76, false);
  page = portal_page::make<std::string>(networks, false);
  assert(has(page, "value=\"a &quot;b&quot; &lt;script&gt;&amp;amp;'\"") && !has(page, "\"b\" <script>"));
  assert(has(page, "<span>客厅</span><small>信号中 · 无密码</small>") && has(page, "<span>far</span><small>信号弱</small>"));
}

int main() {
  strongestFirst();
  onlySoMany();
  pages();
  puts("ok");
}
