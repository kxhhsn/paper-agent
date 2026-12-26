<p align="center"><img src="assets/icon/paper-agent-256.png" width="96" alt=""></p>

# Paper Agent

[![CI](../../actions/workflows/ci.yml/badge.svg)](../../actions/workflows/ci.yml)
[![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue)](LICENSE)

中文 | [English](README.en.md)

**面向墨水屏的桌面信息看板与语音助手**

Paper Agent 将 M5Stack PaperS3、ZECTRIX NOTE4 等墨水屏变为常驻桌面的信息终端，集中显示天气、行情、时钟与同步歌词，并通过蓝牙语音遥控器或屏幕自带的麦克风完成提问、点歌与设备控制。没有墨水屏时，任何带浏览器的平板或手机都可以作为显示端。

- **开箱即用**：单一程序，固件写入、网络配置与全部设置均在内置控制台完成，无需命令行或额外服务。
- **模型自由组合**：对话、语音识别与语音合成可分别选择本机 Ollama 或任意 OpenAI 兼容服务，支持完全离线运行。
- **数据源可替换**：天气与行情内置多家来源，故障时自动切换，也可接入自有接口。
- **可扩展**：支持 MCP（Model Context Protocol）与 HTTP 接口，为助手增加新的能力。
- **反应迅速**：按键后约 27 毫秒屏幕开始刷新，刷新期间可继续操作。
- **轻量**：使用 Rust 编写，空闲内存约 20 MB。

| 首页 | 首页，任选一张卡片放大 |
| --- | --- |
| ![首页](docs/images/home.png) | ![天气放大的首页](docs/images/home-weather.png) |
| **行情** | **天气** |
| ![行情](docs/images/assets.png) | ![天气](docs/images/weather.png) |
| **预报** | **日历** |
| ![预报](docs/images/forecast.png) | ![日历](docs/images/calendar.png) |
| **正在播放** | **歌单与音源** |
| ![正在播放](docs/images/music.png) | ![歌单与音源](docs/images/list.png) |
| **时钟** | **对话** |
| ![时钟](docs/images/clock.png) | ![对话](docs/images/talk.png) |

ZECTRIX NOTE4 使用单独设计的页面，按键功能显示在画面底部：

| 首页 | 天气 | 正在播放 | 对话 |
| --- | --- | --- | --- |
| ![NOTE4 首页](docs/images/note4-home.png) | ![NOTE4 天气](docs/images/note4-weather.png) | ![NOTE4 正在播放](docs/images/note4-music.png) | ![NOTE4 对话](docs/images/note4-talk.png) |

![控制台](docs/images/app.png)

## 下载

从 [**Releases**](../../releases/latest) 下载对应的文件：

| 系统 | 文件 | 状态 |
| --- | --- | --- |
| Ubuntu 22.04、Debian 12、Linux Mint 21 及更新版本 | `paper-agent_<版本>_amd64.deb` | ✅ 主要支持平台 |
| Fedora、openSUSE | `paper-agent-<版本>-1.x86_64.rpm` | 🧪 预览版 |
| Arch 等其他 Linux | `paper-agent-<版本>-linux-x86_64.tar.gz`，解压后运行 `paper-agent` | ✅ 需要 glibc 2.35 以上 |
| **没有桌面的 Linux**（服务器、树莓派） | [一条命令安装](#没有桌面的主机)，之后通过网页使用 | 🧪 预览版 |
| Windows 10、11（64 位） | `paper-agent-<版本>-windows-x86_64-setup.exe` | 🧪 预览版 |
| macOS 14 以上（Apple 芯片） | `paper-agent-<版本>-macos-arm64.dmg`，打开后把应用拖进“应用程序” | 🧪 预览版，暂不支持遥控器 |

Linux 的安装包同时提供 ARM 版本，文件名中为 `arm64` 或 `aarch64`。预览版已在 Windows 11、macOS 27 与 Ubuntu Server 26.04 上实际安装并测试过基本功能；Windows 10，以及在 Windows 与 macOS 上连接屏幕和遥控器，尚未验证，欢迎[反馈问题](../../issues)。

安装包未进行代码签名，首次打开时系统会提示：

- **Windows**：显示“Windows 已保护你的电脑”时，选择“更多信息 → 仍要运行”。
- **macOS**：先打开一次并关闭提示，再到“系统设置 → 隐私与安全性”中点击“仍要打开”。

PaperS3 的固件由程序自动下载，无需单独获取。之后的版本在“设置”页检查，除压缩包与 macOS 外均可直接安装。程序与固件默认经镜像地址下载，可在“设置”页或“屏幕”页的固件安装处更换、关闭。

## 支持的设备

支持同时使用多块屏幕与多个遥控器。其中一块为主屏，由遥控器与语音控制，默认是 PaperS3；其余为副屏，可以跟随主屏、独立操作，或固定显示时钟、天气、行情、音乐、日历中的一页。

| 屏幕 | 状态 |
| --- | --- |
| [M5Stack PaperS3](https://docs.m5stack.com/en/core/PaperS3) | ✅ 已在真机上测试 |
| [ZECTRIX NOTE4](https://www.zectrix.com/products.html)（黑白版） | ✅ 已在真机上测试。保留原厂固件，通过其局域网接口连接；自带麦克风与扬声器，无需遥控器即可语音提问，也可以播放音乐 |
| 平板、手机、电子书等带浏览器的设备 | ✅ 无需安装 |

| 遥控器 | 支持范围 |
| --- | --- |
| 小米蓝牙语音遥控器（2 代） | 语音与按键，✅ 已在真机上测试 |
| 小米蓝牙遥控器 2 Pro，以及其他安卓电视的蓝牙语音遥控器 | 语音与按键。多数型号使用相同的语音协议，未逐一测试 |
| 其他蓝牙遥控器，使用 USB 接收器的遥控器（仅 Linux） | 按键 |

没有遥控器时，可通过触摸屏幕操作，并在控制台输入文字提问。各页面的操作方式见[按键与触摸](docs/controls.md)。

## 快速开始

1. **启动程序**，“概览”页会引导完成以下步骤。使用 NOTE4、平板或手机时无需安装固件，请参阅[下方说明](#连接-note4平板与手机)。
2. **安装固件**：使用 USB 数据线连接 PaperS3，在“屏幕”页的“PaperS3”中点击“安装固件”。
   Linux 首次使用需点击一次“授权”。无法识别 PaperS3 时，按住侧边电源键直至背面红灯闪烁，松开后重试。
3. **配置 Wi-Fi**：在同一页填写 Wi-Fi 名称和密码（仅支持 2.4 GHz），点击“写入并添加”，数秒后屏幕显示看板。
   没有数据线时，按屏幕提示用手机扫码，从列表中选择 Wi-Fi 并填写密码，再在“屏幕”页点击“搜索屏幕”并添加，无需填写电脑的地址。
   改用另一台电脑时，先在原电脑上移除这块屏幕，再到新电脑上搜索并添加。
4. **配置模型**：在“AI 模型”页选择在线服务并填写密钥，或选择本机 Ollama。详见 [AI 模型](docs/ai.md)。
5. **添加遥控器**（可选）：先在系统蓝牙设置中配对，程序会自动使用首个语音遥控器，其他遥控器在“遥控器”页添加。Linux 上同样需要授权一次，授权后遥控器的电源键不会使电脑休眠。

关闭窗口后，程序在系统托盘中继续运行。“设置”页可启用开机自动启动。

### 连接 NOTE4、平板与手机

**ZECTRIX NOTE4**（原厂固件 3.7.2 或更高版本，与电脑处于同一局域网）：

1. 在设备“设置 → 网络同步”中启用“联网保持”。
2. 在 Paper Agent 的“屏幕”页点击“搜索屏幕”，找到后点击“添加”。

连接期间画面、按键与录音由 Paper Agent 处理，原厂的 AI 服务暂停。音乐可以由电脑或 NOTE4 播放，在“音乐”页选择。同时按住上、下键三秒即可返回原厂界面，设备中的数据和设置不受影响；之后可在“屏幕”页重新连接，或在设备“设置 → 网络同步”中选择“连接管理端”。

**平板与手机**：在设备的浏览器中打开“屏幕”页给出的地址，再在该页点击“添加”。第一次点击画面进入全屏，之后的点击等同于触摸屏幕。

## 功能

| 模块 | 说明 |
| --- | --- |
| **屏幕** | 自动搜索局域网中的 PaperS3 与 NOTE4，区分主屏与副屏。连接中断时，PaperS3 自行显示时钟、电量与未连接提示，恢复后自动继续 |
| **看板** | 首页可放行情、天气、音乐、日历与自有接口的数据，最多 8 张卡片，任选一张放大，超过 4 张时其余收入“更多”，控制台提供实时预览。无操作时可自动切换为时钟等待机页面。画面按变化区域局部刷新，刷新期间可继续操作 |
| **天气** | 全球城市与区县的实况和 10 天预报。内置 Open-Meteo、挪威气象局、WeatherAPI.com、和风天气与彩云天气 |
| **行情** | 股票、基金、指数、外汇、贵金属、期货与加密货币，含走势图。内置腾讯财经、新浪财经、Binance、OKX 与 Gate，支持[自定义行情](docs/data-sources.md) |
| **音乐** | 本地音乐（MP3、FLAC、AAC、ALAC、Ogg、Opus、WAV）与同步歌词，Subsonic 兼容服务器（如 [Navidrome](https://www.navidrome.org/)），全球网络电台；网易云、QQ 与酷狗音乐通过官方网页播放，需登录个人账号。六个音源可在屏幕、遥控器、语音与控制台中切换 |
| **语音助手** | 按住说话，回答边生成边播报，可随时打断；查询天气、行情，打开页面，调节音量与控制播放等明确指令在本机直接处理 |
| **记忆** | 长期记忆与对话记录仅保存在本机，可按内容、读音或时间检索，例如“上周我说车停在哪里” |
| **工具** | 按类别管理模型可调用的功能，并可接入 [MCP 服务与 HTTP 接口](docs/tools.md) |
| **遥控器** | 图形化按键映射，支持同时使用多个遥控器 |
| **远程控制** | 手机或其他电脑可通过浏览器打开同一控制台，默认关闭 |

语音示例：“周末上海天气怎么样”“茅台股价多少”“放周杰伦的歌”“换一首中文歌”“来点适合下雨天听的歌”“切换到网易云”“快进三十秒”“打开比特币行情”“在 NOTE4 上播放”“帮我记一下，我的车停在三楼”。

| 数据源 | 工具 |
| --- | --- |
| ![天气与数据源](docs/images/data.png) | ![工具](docs/images/tools.png) |
| **音乐与音源** | **AI 模型** |
| ![音乐与音源](docs/images/sources.png) | ![AI 模型](docs/images/ai.png) |
| **遥控器** | **屏幕与固件** |
| ![遥控器](docs/images/remotes.png) | ![屏幕与固件](docs/images/screens.png) |

## 工作方式

```mermaid
%%{init: {"flowchart": {"nodeSpacing": 24, "rankSpacing": 48}}}%%
flowchart TB
  remote["遥控器"] -- "按键、语音" --> app["Paper Agent（电脑）"]
  browser["浏览器"] -- "控制台" --> app
  app <-- "画面、触摸" --> paper["屏幕"]
  app -- "声音" --> speaker["音箱"]
  app <-- "对话、语音" --> ai["AI 模型"]
  app <-- "天气、行情" --> data["数据源"]
```

全部计算在电脑上完成，屏幕仅负责显示与回传操作。两者保持长连接，画面变化时立即推送；PaperS3 只接收变化的部分。

## 性能

在 PaperS3 真机与一台 16 核的 Linux 电脑上测得：

| 项目 | 结果 |
| --- | --- |
| 按键到屏幕开始刷新（含 Wi-Fi 传输，中位数） | 27 ms |
| 其中电脑生成画面 | 1.1 ms |
| 触摸读取间隔 | 不超过 11 ms，屏幕刷新期间同样如此 |
| 程序启动到可用 | 约 3 ms |
| 空闲内存 / 使用一段时间后 | 约 20 MB / 约 35 MB，连接 NOTE4 时相同 |

打开窗口或播放网易云、QQ、酷狗音乐时会另行启动系统网页组件，使用后释放。

## 没有桌面的主机

适用于使用 systemd 的各种 Linux 发行版，支持 x86_64 与 ARM64。安装包自带中文字体，不依赖其他软件：

```bash
curl -fsSL https://github.com/kxhhsn/paper-agent/releases/latest/download/install-server.sh | sudo sh
```

无法连接 GitHub 时使用镜像地址：

```bash
curl -fsSL https://github.662002.xyz/https://github.com/kxhhsn/paper-agent/releases/latest/download/install-server.sh | sudo sh
```

安装后服务随系统启动，终端会显示网页地址。在同一网络的电脑或手机上打开，首次访问时设置密码。更新时重新运行安装命令，设置与数据会保留。

音乐文件夹的权限、遥控器配对、反向代理与卸载方法见[无桌面主机](docs/server.md)。

固件也可通过命令行写入：`paper-agent flash 固件.bin`。完整选项见 `paper-agent --help`。

## 常见问题

- **未检测到 USB 连接的屏幕**：请使用支持数据传输的 USB 线。PaperS3 可按住侧边电源键直至背面红灯闪烁，进入下载模式。
- **屏幕显示“未连接到电脑”**：确认程序正在运行、“设置”中已启用“局域网访问”，且两者位于同一网络；屏幕被移除后，需要在“屏幕”页重新搜索并添加。电脑 IP 变化后，屏幕会在半分钟内自动重新发现。防火墙需放行 8765 端口（TCP 与 UDP），例如 `sudo ufw allow 8765`。
- **找不到 NOTE4，或连接后中断**：确认设备已启用“联网保持”且固件不低于 3.7.2。路由器启用访客网络或 AP 隔离时，电脑无法访问设备。自动搜索失败时，可展开搜索结果下方的“按 IP 地址查找”；在设备“设置 → 网络同步”中选择“连接管理端”，界面会显示该地址。同一时间只有一台电脑可以使用设备。
- **汉字显示为方框**：安装中文字体，例如 `sudo apt install fonts-noto-cjk`，然后重启程序。
- **关闭窗口后找不到程序**：再次启动 Paper Agent 即可恢复窗口。GNOME 需要 AppIndicator 扩展才能显示托盘图标，Ubuntu 已预装。
- **启动后打开浏览器而非窗口，或无法使用网易云、QQ、酷狗音乐**：系统缺少 WebKitGTK，请安装 `libwebkitgtk-6.0-4` 或 `libwebkit2gtk-4.1-0`；网页播放无声时另需安装 `gstreamer1.0-libav`。
- **播放 WMA、APE 等格式**：安装 `ffmpeg`。
- **列表中没有 USB 遥控器**：部分接收器会被识别为键盘，在“添加遥控器”中展开“列表中没有？”即可选择。

## 安全与隐私

- 控制台默认仅允许本机访问。启用“远程网页控制”后，同一网络中的设备也可以打开；建议同时设置访问密码，否则任何人都可以修改设置、查看对话记忆并使用已配置的在线服务。
- 没有桌面的主机始终需要访问密码，首次设置只接受来自局域网的访问。密码仅保存加盐的散列值，多次输错后需要等待。网页未加密传输，切勿直接映射到公网。
- 仅启用“局域网访问”时，其他设备无法读取设置与密钥；只有在“屏幕”页添加过的屏幕才能获取画面和发送触摸。
- 尚未连接电脑的 PaperS3 会接受同一局域网中第一台添加它的电脑。
- 与 NOTE4 的通信采用原厂定义的局域网协议，该协议没有加密和身份验证，画面与录音在局域网内以明文传输。
- 密钥保存在本机数据目录，仅当前用户可读，不会回传到网页。音乐平台的登录信息同样仅保存在本机，退出登录时删除。
- 使用在线模型时，录音、文字以及启用的记忆会发送至所选服务商。天气与行情请求仅包含城市坐标与行情代码。

安全问题请按 [SECURITY.md](SECURITY.md) 的说明私下报告。

## 开发

```bash
cargo run                     # 需要 Rust 1.92 以上，不需要额外的系统开发包
cargo test
pio run -d firmware           # 编译 PaperS3 的固件，需要 PlatformIO
```

代码结构见 [docs/architecture.md](docs/architecture.md)，贡献方式见 [CONTRIBUTING.md](CONTRIBUTING.md)，发布流程见 [docs/releasing.md](docs/releasing.md)。

## 声明

本项目是个人开源项目，与小米、M5Stack、极趣实验室（ZECTRIX）、网易云音乐、QQ 音乐、酷狗音乐及各 AI 服务商均无关联，也未获得其认可。产品名称和商标归各自权利人所有，仅用于说明兼容性。网易云、QQ 和酷狗的功能通过官方网页实现，使用你自己的账号，请遵守各平台的用户协议和版权规定。

行情数据来自公开接口，可能存在延迟或错误，仅供参考，不构成投资建议。

按 [GPL-3.0-only](LICENSE) 发布。

- 遥控器语音协议和解码改编自 [remote-mic-app / SayAll](https://github.com/HD838A/remote-mic-app)（GPL-3.0-only），按键映射参考了 [MiControl](https://github.com/Lucasmantou/MiControl)。
- NOTE4 的连接依据原厂公开的局域网协议文档实现，并参考了 [zectrix-local-push-sdk](https://github.com/itopinion/zectrix-local-push-sdk)（MIT）；录音与播报的编解码使用 [ropus](https://github.com/0x4D44/ropus)（BSD-3-Clause）。
- 天气数据来自 [Open-Meteo](https://open-meteo.com/)（CC BY 4.0，免费接口仅限非商业用途）与 [MET Norway](https://api.met.no/)（CC BY 4.0），以及用户自行配置的 [WeatherAPI.com](https://www.weatherapi.com/)、[和风天气](https://www.qweather.com/)、[彩云天气](https://caiyunapp.com/)。地点数据来自 Open-Meteo 与 [OpenStreetMap](https://www.openstreetmap.org/copyright) 贡献者（ODbL）。
- 行情数据来自腾讯财经、新浪财经、Binance、OKX 与 Gate 的公开接口。电台目录来自 [Radio Browser](https://www.radio-browser.info/)。
- 界面图标来自 [Lucide](https://lucide.dev)（ISC），看板数字使用 DejaVu Sans Bold 的子集（[许可](assets/digits.LICENSE.txt)）。
- 固件使用 [M5Unified](https://github.com/m5stack/M5Unified) 和 [M5GFX](https://github.com/m5stack/M5GFX)。固件自带的文字由 [Noto Sans CJK](https://github.com/notofonts/noto-cjk)（SIL OFL 1.1）与 DejaVu Sans Bold 绘制。
