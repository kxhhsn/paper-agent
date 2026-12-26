#pragma once

// The page on which a phone enters the Wi-Fi of the screen. It lists the
// networks around, so that only the password has to be typed.
#include <string.h>

namespace portal_page {

struct Network {
  char name[33];
  int signal;
  bool open;
};

// The strongest networks, every name once.
class Networks {
 public:
  void clear() { count_ = 0; }
  int count() const { return count_; }
  const Network &operator[](int i) const { return list_[i]; }

  void add(const char *name, int signal, bool open) {
    // Hidden ones have no name.
    if (!*name || strlen(name) >= sizeof(Network::name)) return;
    int at = 0;
    for (; at < count_ && list_[at].signal >= signal; ++at) {
      if (!strcmp(list_[at].name, name)) return;
    }
    // It replaces a weaker sender of the same network, or the weakest one.
    int gone = at;
    while (gone < count_ && strcmp(list_[gone].name, name)) ++gone;
    if (gone == MOST) --gone;
    else if (gone == count_) ++count_;
    if (at > gone) return;
    memmove(list_ + at + 1, list_ + at, (gone - at) * sizeof(Network));
    strcpy(list_[at].name, name);
    list_[at].signal = signal;
    list_[at].open = open;
  }

 private:
  static constexpr int MOST = 12;
  Network list_[MOST];
  int count_ = 0;
};

constexpr char START[] = R"HTML(<!doctype html>
<html lang="zh">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<link rel="icon" href="data:,">
)HTML";

// While the screen is still looking, the page asks again by itself.
constexpr char AGAIN[] = R"HTML(<meta http-equiv="refresh" content="2">
)HTML";

constexpr char STYLE[] = R"HTML(<title>Paper Agent 屏幕设置</title>
<style>
body { font: 17px/1.5 system-ui, sans-serif; max-width: 30rem; margin: 0 auto; padding: 1.5rem; color: #22243b; }
h1 { font-size: 1.5rem; margin: 0 0 1rem; }
input, button { box-sizing: border-box; width: 100%; padding: .8rem; font: inherit; border: 1px solid #c9ccdb; border-radius: .6rem; }
label, details { display: block; margin-bottom: 1.1rem; }
label > input, details > input { margin-top: .3rem; }
a, summary { color: #5b4dd6; }
small { color: #666; }
.head { display: flex; justify-content: space-between; }
.near { margin: .3rem 0 1.1rem; max-height: 17rem; overflow: auto; border: 1px solid #c9ccdb; border-radius: .6rem; }
.near button { display: flex; justify-content: space-between; gap: 1rem; border: 0; border-radius: 0; background: none; color: inherit; text-align: left; }
.near button + button { border-top: 1px solid #e6e8f0; }
.near button.chosen { background: #f0edff; font-weight: 600; }
.near small { flex: none; }
.near p { margin: 0; padding: .8rem; }
.check input { width: 1.1rem; margin: 0 .5rem 0 0; }
.save { background: #5b4dd6; color: #fff; border: 0; }
</style>
)HTML";

constexpr char FORM[] = R"HTML(<h1>连接 Wi-Fi</h1>
<form method="post" action="/save">
<div class="head"><span>附近的网络</span><a href="/scan">重新查找</a></div>
<div class="near">
)HTML";

constexpr char FIELDS[] = R"HTML(</div>
<label>Wi-Fi 名称<input required name="ssid" maxlength="32" autocapitalize="off" autocorrect="off" autocomplete="off">
<small>屏幕只支持 2.4 GHz，不会列出 5 GHz 网络。</small></label>
<label>密码<input name="password" type="password" minlength="8" maxlength="64"></label>
<label class="check"><input type="checkbox" onclick="this.form.password.type = this.checked ? 'text' : 'password'">显示密码</label>
<details><summary>指定电脑的地址（可选）</summary><input name="server" placeholder="http://192.168.1.10:8765" autocapitalize="off">
<small>留空时，屏幕自动查找局域网中的 Paper Agent。</small></details>
<button class="save">保存并连接</button>
</form>
<script>
document.querySelector('.near').onclick = function (event) {
  var form = document.forms[0], row = event.target;
  while (row && row.tagName !== 'BUTTON') row = row.parentElement;
  if (!row) return;
  for (var i = 0; i < this.children.length; i++) this.children[i].className = '';
  row.className = 'chosen';
  form.ssid.value = row.value;
  form.password.value = '';
  if (row.name !== 'open') form.password.focus();
};
</script>
</html>
)HTML";

// A name may contain anything, also what means something in HTML.
template <typename Text>
void addEscaped(Text &page, const char *name) {
  for (; *name; ++name) {
    switch (*name) {
      case '&': page += "&amp;"; break;
      case '<': page += "&lt;"; break;
      case '>': page += "&gt;"; break;
      case '"': page += "&quot;"; break;
      default: page += *name;
    }
  }
}

// `looking` while the list is not complete yet.
template <typename Text>
Text make(const Networks &networks, bool looking) {
  Text page = START;
  if (looking) page += AGAIN;
  page += STYLE;
  page += FORM;
  for (int i = 0; i < networks.count(); ++i) {
    const Network &network = networks[i];
    page += network.open ? "<button type=\"button\" name=\"open\" value=\"" : "<button type=\"button\" value=\"";
    addEscaped(page, network.name);
    page += "\"><span>";
    addEscaped(page, network.name);
    page += "</span><small>信号";
    page += network.signal > -60 ? "强" : network.signal > -75 ? "中" : "弱";
    page += network.open ? " · 无密码</small></button>\n" : "</small></button>\n";
  }
  if (!networks.count()) page += looking ? "<p>正在查找，几秒后显示。</p>\n" : "<p>没有找到网络，请在下面填写名称。</p>\n";
  page += FIELDS;
  return page;
}

// What the phone is told after it has sent the form.
template <typename Text>
Text answer(bool saved) {
  Text page = START;
  page += STYLE;
  page += saved ? "<h1>已保存</h1><p>屏幕正在重启并连接 Wi-Fi。请在电脑上打开 Paper Agent 的“屏幕”页，添加这块屏幕。</p>"
                : "<h1>未保存</h1><p>请检查 Wi-Fi 名称、密码（至少 8 位）和电脑的地址（以 http:// 开头）。</p><a href=\"/\">返回</a>";
  return page;
}

}  // namespace portal_page
