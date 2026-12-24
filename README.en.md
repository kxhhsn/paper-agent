<p align="center"><img src="assets/icon/paper-agent-256.png" width="96" alt=""></p>

# Paper Agent

[中文](README.md) | English

**A desk dashboard and voice assistant for e-paper displays**

Paper Agent turns e-paper displays such as the M5Stack PaperS3 and M5Paper into an information terminal for the desk. It shows the weather, prices, the time and synchronised lyrics, and answers questions, plays music and controls devices through a Bluetooth voice remote. Without an e-paper display, any tablet or phone with a web browser can take its place.

- **Self-contained**: one program writes the firmware, configures the network and holds all settings.
- **Choice of models**: conversation, speech recognition and speech synthesis can each use Ollama on the same computer or any service compatible with OpenAI, up to fully offline operation.
- **Replaceable data sources**: several services for weather and prices that stand in for each other, plus interfaces of your own.
- **Extensible**: tools through MCP (Model Context Protocol) and HTTP endpoints.
- **Quick**: the display starts to refresh about 27 ms after a key, and takes the next key while it still refreshes.
- **Light**: written in Rust, about 13 MB of memory when idle.

The interface and the voice commands are in Chinese.

![The application](docs/images/app.png)

## Download

Get the file for your system from [**Releases**](../../releases/latest):

| System | File | Status |
| --- | --- | --- |
| Debian, Ubuntu | `paper-agent_<version>_amd64.deb` (or `arm64`) | ✅ main platform |
| Other Linux | `paper-agent-<version>-linux-x86_64.tar.gz` | ✅ needs glibc 2.35 or later |
| Windows 10/11 | `paper-agent-<version>-windows-x86_64.zip` | 🧪 preview |
| macOS 11 or later | `paper-agent-<version>-macos.zip` | 🧪 preview, no remotes yet |

The previews come from the automatic build and have not been fully tested on real computers. They are not signed, so Windows and macOS ask for confirmation at the first start.

## Devices

Several screens and several remotes can be used at the same time. A screen follows the others, is used on its own, or always shows one page.

- **Screens**: M5Stack PaperS3; M5Stack M5Paper (firmware included, not yet tested on a real device); any tablet, phone or e-reader with a web browser.
- **Remotes**: Xiaomi Bluetooth Voice Remote 2; the 2 Pro and other Bluetooth voice remotes for Android TV, which mostly use the same protocol but were not all tested; other Bluetooth remotes and those with a USB receiver (Linux only) for keys without speech.

## First steps

1. Start the program.
2. Connect the display by USB, open the page **屏幕** and press **安装固件** (install firmware). The matching firmware is downloaded from this repository's releases. On Linux, press **授权** once to allow access to the USB port. If a PaperS3 is not found, hold its power button until the red light on the back blinks.
3. Enter your Wi-Fi (2.4 GHz only) on the same page and press **写入屏幕** (write to the display). For a tablet, open the address shown on that page instead.
4. Choose the models on the page **AI 模型**.
5. Optionally pair a remote in your system's Bluetooth settings. The first voice remote is used by itself; others can be added on the page **遥控器**.

Without a display, run `paper-agent --headless`; see [paper-agent.service](packaging/linux/paper-agent.service). `paper-agent --help` lists all options.

## Features

- **Dashboard**: up to three cards on the start page with a live preview in the control panel, an idle page, and partial refreshes of what has changed.
- **Weather**: current conditions and a ten-day forecast for places all over the world, from Open-Meteo, MET Norway, WeatherAPI.com, QWeather or Caiyun.
- **Prices**: shares, funds, indexes, currencies, metals, futures and cryptocurrencies with charts, from Tencent, Sina, Binance, OKX and Gate, and [any JSON interface](docs/data-sources.md) of your own.
- **Music**: local files, Subsonic servers such as Navidrome, internet radio, and the official pages of NetEase, QQ and Kugou Music with your own account. The six sources are switched on the display, with the remote, by voice or in the control panel; see [keys and touches](docs/controls.md) (Chinese).
- **Memory**: facts and conversations are kept on your computer and can be searched by meaning, sound or time.
- **Tools**: built-in functions by category, [MCP services and HTTP endpoints](docs/tools.md).
- **Remotes**: a drawing of the device to assign keys, with separate actions for pressing and holding.

## Security

The control page has no password. By default only this computer can open it. When remote control is enabled, everybody in the same network can change its settings, read stored conversations and use the online services you configured. Do not expose it to the internet. Please report vulnerabilities as described in [SECURITY.md](SECURITY.md).

## Development

```bash
cargo run                     # Rust 1.92 or later, no system development packages
cargo test
pio run -d firmware           # firmware for both displays, needs PlatformIO
```

See [docs/architecture.md](docs/architecture.md) and [CONTRIBUTING.md](CONTRIBUTING.md). Licensed under [GPL-3.0-only](LICENSE). This project is not affiliated with Xiaomi, M5Stack or any of the services it can use; the acknowledgements are in the [Chinese README](README.md#声明).
