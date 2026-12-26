<p align="center"><img src="assets/icon/paper-agent-256.png" width="96" alt=""></p>

# Paper Agent

[中文](README.md) | English

**A desk dashboard and voice assistant for e-paper displays**

Paper Agent turns e-paper displays such as the M5Stack PaperS3 and the ZECTRIX NOTE4 into an information terminal for the desk. It shows the weather, prices, the time and synchronised lyrics, and answers questions, plays music and controls devices through a Bluetooth voice remote or the microphone of the display. Without an e-paper display, any tablet or phone with a web browser can take its place.

- **Self-contained**: one program writes the firmware, configures the network and holds all settings.
- **Choice of models**: conversation, speech recognition and speech synthesis can each use Ollama on the same computer or any service compatible with OpenAI, up to fully offline operation.
- **Replaceable data sources**: several services for weather and prices that stand in for each other, plus interfaces of your own.
- **Extensible**: tools through MCP (Model Context Protocol) and HTTP endpoints.
- **Quick**: the display starts to refresh about 27 ms after a key, and takes the next key while it still refreshes.
- **Light**: written in Rust, about 20 MB of memory when idle.

The interface and the voice commands are in Chinese.

![The application](docs/images/app.png)

## Download

Get the file for your system from [**Releases**](../../releases/latest):

| System | File | Status |
| --- | --- | --- |
| Ubuntu 22.04, Debian 12, Linux Mint 21 or later | `paper-agent_<version>_amd64.deb` | ✅ main platform |
| Fedora, openSUSE | `paper-agent-<version>-1.x86_64.rpm` | 🧪 preview |
| Arch and other Linux | `paper-agent-<version>-linux-x86_64.tar.gz` | ✅ needs glibc 2.35 or later |
| Linux without a desktop | one command, see below | 🧪 preview |
| Windows 10, 11 (64 bit) | `paper-agent-<version>-windows-x86_64-setup.exe` | 🧪 preview |
| macOS 14 or later, Apple silicon | `paper-agent-<version>-macos-arm64.dmg` | 🧪 preview, no remotes yet |

All Linux packages also exist for ARM (`arm64`, `aarch64`). The previews were installed and used on Windows 11, macOS 27 and Ubuntu Server 26.04; Windows 10, and connecting screens or remotes on Windows and macOS, have not been tried yet. Nothing is signed: on Windows choose “More info → Run anyway”, on macOS open the application once and then allow it in “System Settings → Privacy & Security”.

## Devices

Several screens and several remotes can be used at the same time. One of them is the main screen, which remotes and the voice control; it is a PaperS3 unless you choose another one. All others follow it, are used on their own, or always show one page.

- **Screens**: M5Stack PaperS3; ZECTRIX NOTE4, the black and white version, which keeps its own firmware and brings a microphone and a speaker, also for music; any tablet, phone or e-reader with a web browser.
- **Remotes**: Xiaomi Bluetooth Voice Remote 2; the 2 Pro and other Bluetooth voice remotes for Android TV, which mostly use the same protocol but were not all tested; other Bluetooth remotes and those with a USB receiver (Linux only) for keys without speech.

## First steps

1. Start the program.
2. Connect the PaperS3 by USB, open the page **屏幕** and press **安装固件** (install firmware). The firmware is downloaded from this repository's releases, by default through a mirror that can be changed or switched off on the page **设置**. On Linux, press **授权** once to allow access to the USB port. If a PaperS3 is not found, hold its power button until the red light on the back blinks.
3. Enter your Wi-Fi (2.4 GHz only) on the same page and press **写入并添加** (write and add). Without a cable, scan the code on the display with a phone, choose your Wi-Fi from the list and enter its password, then press **搜索屏幕** (find screens) and **添加** (add). No address has to be typed.
   For a tablet, open the address shown under **平板与手机** and add it on the same page. The first touch fills its display.
   A NOTE4 needs no firmware: with version 3.7.2 or later, turn on **联网保持** (Keep connected) in its settings under **网络同步** (Network Sync), then press **搜索屏幕** and **添加**. Holding both side keys for three seconds brings back its own pages.
4. Choose the models on the page **AI 模型**.
5. Optionally pair a remote in your system's Bluetooth settings. The first voice remote is used by itself; others can be added on the page **遥控器**.

On a computer without a desktop this installs a service (systemd, x86_64 or ARM64) whose page is opened from any other device in the network. The first visitor chooses the password:

```bash
curl -fsSL https://github.com/kxhhsn/paper-agent/releases/latest/download/install-server.sh | sudo sh
```

`paper-agent --help` lists all options.

## Features

- **Screens**: found in the network and added with one press. A PaperS3 that loses its computer shows the time, its charge and what is wrong, and goes on by itself later.
- **Dashboard**: up to eight cards for prices, the weather, music, a calendar and values from your own interfaces. Any of them can be the large one, and from the fifth on they share a second page. The control panel shows a live preview; an idle page can be set, and only what has changed is refreshed.
- **Weather**: current conditions and a ten-day forecast for places all over the world, from Open-Meteo, MET Norway, WeatherAPI.com, QWeather or Caiyun.
- **Prices**: shares, funds, indexes, currencies, metals, futures and cryptocurrencies with charts, from Tencent, Sina, Binance, OKX and Gate, and [any JSON interface](docs/data-sources.md) of your own.
- **Music**: local files, Subsonic servers such as Navidrome, internet radio, and the official pages of NetEase, QQ and Kugou Music with your own account. The six sources are switched on the display, with the remote, by voice or in the control panel; see [keys and touches](docs/controls.md) (Chinese).
- **Memory**: facts and conversations are kept on your computer and can be searched by meaning, sound or time.
- **Tools**: built-in functions by category, [MCP services and HTTP endpoints](docs/tools.md).
- **Remotes**: a drawing of the device to assign its keys.

## Security

By default only this computer can open the control page. When remote control is enabled, everybody in the same network can open it as well, so set a password at the same time on the page **设置**; without one they can change the settings, read stored conversations and use the online services you configured. A computer without a desktop always asks for the password, which can only be chosen from the local network. Connections are not encrypted, so do not expose the page to the internet. Only screens that you added get pictures and may send touches. A PaperS3 without a computer accepts the first one in the same network that adds it. The network protocol of the NOTE4, which its maker defines, has neither encryption nor authentication. Please report vulnerabilities as described in [SECURITY.md](SECURITY.md).

## Development

```bash
cargo run                     # Rust 1.92 or later, no system development packages
cargo test
pio run -d firmware           # firmware of the PaperS3, needs PlatformIO
```

See [docs/architecture.md](docs/architecture.md) and [CONTRIBUTING.md](CONTRIBUTING.md). Licensed under [GPL-3.0-only](LICENSE). This project is not affiliated with Xiaomi, M5Stack, ZECTRIX or any of the services it can use; the acknowledgements are in the [Chinese README](README.md#声明).
