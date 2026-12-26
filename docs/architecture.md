# 代码结构

一个 Rust 程序，加上屏幕的固件。

```
src/
  main.rs        命令行和启动、退出
  app.rs         把看板、网页服务、固件和桌面连在一起，查找和添加屏幕
  config.rs      用户的设置
  core/          看板状态：页面、首页卡片、屏幕、遥控器、刷新、语音对话、自带的工具
  render/        画出画面并压缩：scene.rs 描述画面的内容，pages.rs 与 home.rs 是 960×540 的页面，
                 note.rs 是 NOTE4 的 400×300
  server/        控制页和屏幕使用的 HTTP、WebSocket 接口，login.rs 是访问密码
  ai/            在线服务、Ollama、语音识别和合成
  audio/         解码、播放、音量（Linux：PipeWire，其他：cpal）
  music/         曲库、音乐服务器、电台、官方网页、播放控制
  sources.rs     天气和行情有哪些来源、先后顺序、密钥和最近的状态
  weather/       天气和地点，services.rs 是各家天气服务
  quotes/        公开行情、自定义行情和自建行情服务
  queries.rs     HTTP 接口
  memory.rs      长期记忆和对话记录的保存
  recall.rs      按内容、读音和时间检索记忆
  mcp/           MCP 客户端
  remote/        遥控器：语音协议、按键
  note4/         ZECTRIX NOTE4 的局域网协议：查找、连接、画面、按键和声音
  papers3.rs     在局域网中查找 PaperS3，并让它使用这台电脑
  firmware/      检查和刷写固件，通过 USB 设置 Wi-Fi
  releases.rs    GitHub 上的版本、镜像地址，下载并核对文件
  update.rs      安装程序的新版本
  desktop/       窗口、托盘、音乐网页、单实例、自动启动、授权
  intents.rs     不经过模型的口令；intents/ 中是音乐的说法、不指明歌名的愿望，以及接着上文说的话
web/             控制页，编译时放进程序：page.js 是各页共用的部分，drag.js 是拖动排序，其余每页一个文件
firmware/        PaperS3 的固件（Arduino、PlatformIO）
tests/           用模拟服务运行整个程序的测试
examples/        screens.rs 画出全部页面，firmware_letters.rs 生成固件自带的文字
```

## 几个约定

- **一把锁**：看板状态都在 `core::State` 里，锁只在很短的同步步骤中持有，不跨越 `await`。耗时的工作在任务里完成，再用同样的步骤写回结果。
- **画面是数据**：`render::Frame` 描述要画的内容，内容相同就不重画，像素相同就不改变版本号。屏幕因此不会无谓刷新。
- **首页由卡片的顺序决定**：设置只保存卡片的种类和顺序，第一张就是大卡片。`home::home_cards` 给出每个位置的大小，绘制、触摸和方向键都使用它。新增一种卡片时，在 `config::CARDS` 登记，在 `scene::Card` 描述内容，再在 `core/cards.rs` 给出数据和打开后的去处。
- **每块屏幕看一个视图**：主屏和跟随它的副屏共用名字为空的视图；单独操作或固定页面的屏幕有自己的视图。遥控器、语音和控制页操作 `State::led()` 给出的视图：通常是主屏，主屏不在线时是另一块单独操作的屏幕。对话只显示在提问的那块屏幕上。所有视图共用一个版本计数，所以屏幕换到另一个视图时不会认错画面。
- **屏幕要先添加**：同一网络里的任何设备都能请求画面，所以没有添加过的屏幕只会得到 403，并出现在“屏幕”页等待用户决定。
- **数据源互为备用**：`Sources::order` 给出某类数据要依次询问的来源，首选在前，刚失败过的排到最后。每次询问的结果都用 `Sources::note` 记下，页面据此显示状态。新增来源时，在 `sources.rs` 登记，再在 `weather/services.rs` 或 `quotes/public.rs` 里把它的回答转成统一的格式。
- **音乐由程序执行**：本机不能直接理解的句子，由模型转换为 JSON 步骤（`prompts::MUSIC_STEPS`），`core/choose.rs` 逐步执行；按心情选歌时，模型只从编号的歌单中选编号。实测这比让模型调用工具可靠得多。会员歌曲在歌单中带有标记（`OnlineTrack::members`），账号没有会员时不会主动选中。
- **模型的话要有依据**：模型会模仿历史中自己说过的话。由程序完成的操作和查到的数据因此不作为模型的回答放进历史（`Turn::done`），而是和时间、音乐状态一起写在提问之前（`prompts::situation`）。模型没有调用工具却说已经完成时，`core/agent.rs` 不播报这句话，先要求它重做，再由程序代为执行或说明没有成功。
- **没人看就不取数据**：只有屏幕在线或网页打开时才刷新行情和天气，语音提问时再按需获取。
- **网页只收变化，也只发变化**：WebSocket 第一条消息是全部状态，之后只发送有变化的部分；`POST /api/config` 只需要包含要改的设置。
- **窗口和音乐网页是独立进程**：`paper-agent window`（Linux）和 `paper-agent music-site` 在运行时加载系统的 GTK 和 WebKit，所以编译和运行都不强制依赖它们，用完就释放内存。

## NOTE4

NOTE4 保留原厂固件。它的局域网协议 LAN v1 使用 UDP 32342 端口，同一时间只接受一台电脑，文档和参考实现见 [zectrix-local-push-sdk](https://github.com/itopinion/zectrix-local-push-sdk)（MIT）。参考实现依赖 C 编译器，所以这里另写了一份：`note4/wire.rs` 是报文，`link.rs` 是一次连接，`sound.rs` 是 Opus 录音与播放（[ropus](https://crates.io/crates/ropus)，纯 Rust），`find.rs` 查找设备并接受设备发起的连接请求。

- **由程序主动连接**：`core/notes.rs` 为设置中的每台设备运行一个任务，断开后自动重试。用户在设备上退出后，设置中的 `on` 变为 `false`，只有再次点击“连接”或设备发来连接请求才会恢复，这是协议的要求。
- **只传黑白画面**：带灰阶的画面刷新需要 2.5 秒，黑白画面约 0.9 秒，封面因此转成黑白网点。设备正在刷新时回答“忙”，程序稍后重试并总是发送最新的画面，过期的画面不会排队。
- **声音按时间发送**：设备最多缓存六个 60 毫秒的声音包，并按包的序号计时，所以没有声音可播时也要发送静音包。
- **音乐**：设备的音量只在一段声音开始时设定，所以音乐总以 100% 发送，音量由程序调节，随时生效。暂停会结束这段声音，继续时从没有播放的地方重新开始。旧版原厂固件会在播放一段时间后自行停止，程序随即接着播放。网易云等网页播放器的声音在 Linux 上先送到名为 `paper_agent_note4` 的虚拟声卡，再转给设备；其他系统只能由电脑播放。
- **测试**：`tests/common/note.rs` 按协议文档模拟一台设备，可以设置刷新时间和丢包。`cargo test --test relay -- --ignored` 用系统的音频服务测试网页播放器的声音，会短暂发出声音。

## 屏幕接口

| 接口 | 用途 |
| --- | --- |
| `GET /api/picture?after=<版本>&wait=<秒>` | 比 `after` 更新的画面，格式见下。没有变化时最多等 `wait` 秒（不超过 12），再返回 304 |
| `GET /api/screen.png?after=<版本>&wait=<秒>` | 同样的画面，PNG 格式，网页屏幕（`/screen`）使用 |
| `POST /api/touch` | `{"x":480,"y":270}`，或屏幕自己的按键 `{"key":"up"}`、`down`、`confirm` |

固件在请求头里带上：

| 请求头 | 内容 |
| --- | --- |
| `X-Paper-Id` | 区分每块屏幕，小写的 MAC 地址。没有它时按网络地址区分 |
| `X-Paper-Model` | 型号，例如 `PaperS3` |
| `User-Agent` | `PaperAgentFirmware/<版本>` |
| `X-Paper-Battery`、`X-Paper-Signal` | 电量百分比，信号强度（dBm） |

两个画面接口都在响应头里带上 `X-Frame-Version`（版本号）、`X-Idle`（用户多少秒没有操作这块屏幕）、`X-Clock`（当地时间，以 1970 年起的秒数表示）和 `X-Agent-Id`（这台电脑的标识）。

没有添加过的屏幕得到 403 和 `X-Screen: waiting`，用户添加后即可取得画面；被移除的屏幕得到 410 和 `X-Screen: refused`，它应当忘记这台电脑，不再自行请求。需要重新申请时，带上请求头 `X-Paper-Ask: 1`。

`/api/picture` 的内容是一个 zlib 数据流，解开后依次是：

1. 黑白平面，64800 字节：每像素一位，高位在左，1 为白。响应头有 `X-Frame-Base: <版本>` 时，这里是与那个版本按位异或的结果，没有变化的地方都是 0；没有这个响应头时是完整的画面。
2. 灰度区域，9 字节：第一个字节为 0 表示没有灰度，1 表示后面附有像素，2 表示与上一幅相同；然后是左、上、宽、高，各两个字节，低位在前，左和宽是 8 的倍数。黑白平面在这个区域内为白。
3. 灰度像素：每像素 4 位，高 4 位在左，15 为白。

先到的是文字，封面这样的灰度图在后面，所以文字可以先显示。

要支持别的屏幕，写一个会用这几个接口的客户端就行，画面固定是 960×540；最简单的办法是用 PNG。

## 屏幕和电脑怎样找到对方

两个方向都用 UDP，端口是 8765，用户改过端口的电脑在自己的端口上回答。

- **屏幕找电脑**：屏幕广播 `paper-agent?`，电脑回答 `paper-agent <端口> <标识> <时间>`。标识和 `X-Agent-Id` 相同，每台电脑一个。屏幕记住自己跟着谁，只接受同一台电脑的回答，然后改用它的新地址并保存。没有电脑的屏幕只在恰好找到一台时向它请求画面，由用户在那台电脑上决定是否添加；找到多台时，由用户在电脑上搜索。
- **电脑找屏幕**：电脑向广播地址和同一网段的每个地址发送 `paper-screen? <时间>`，屏幕回答 `paper-screen id=… model=… firmware=… battery=… state=free|busy agent=…`。没有电脑，或与电脑失去联系超过一分钟的屏幕是 `free`，会接受 `paper-screen! <屏幕> <端口> <标识>`，回答 `paper-screen ok`，然后保存这台电脑。

防火墙需放行 8765 端口的 TCP 与 UDP。

## 固件自带的页面

没有画面时，固件自己显示时钟、日期、电量和原因，与应用的时钟页外观相同；没有 Wi-Fi 设置时显示配置方法。时间来自电脑，并保存在设备的时钟芯片中。这些页面画进与画面相同的黑白平面，走同样的刷新流程，见 `firmware/src/pages.h`。

没有 Wi-Fi 设置或连不上时，设备自己开一个热点，手机连接后打开 `firmware/src/portal_page.h` 中的页面。页面列出附近的 2.4 GHz 网络，同名的只留信号最强的一个。

固件里没有字体，只有 `firmware/src/texts.h` 用到的文字的点阵。修改文字后运行 `cargo run --example firmware_letters` 重新生成 `firmware/letters.bin`，需要安装 Noto Sans CJK。

## USB 设置协议

固件在串口上识别以 `@paper ` 开头的行，文字用十六进制 UTF-8 表示，`-` 表示空。

| 命令 | 回答 |
| --- | --- |
| `@paper info` | `@paper info firmware=1.5.0 model=PaperS3 id=… state=online ssid=… server=… ip=…`。状态有 `setup`、`connecting`、`free`（没有电脑）、`offline`、`online` |
| `@paper scan` | 每个网络一行 `@paper net <名称> <dBm> <是否加密>`，最后 `@paper done` |
| `@paper set <名称> <密码> <地址>` | `@paper saved` 后重启，或 `@paper refused` |
| `@paper server <地址>` | 只换电脑，Wi-Fi 不变，回答同上 |
| `@paper trace`、`@paper trace off` | 打开后，每次更新画面输出一行 `PERF …`，内容是各步骤的耗时，不含设置和内容。命令本身的回答里有当前画面的版本和 CRC32，可以和电脑上的画面核对 |
| `@paper touch 480 270` | 和用手指点这个位置一样，测试时用 |

## 画面怎样到屏幕上

固件边接收边解压，直接写进画面，同时记下哪些 32×30 的小块变了。这些小块合并成最多几个矩形：只有黑白的用快速刷新，碰到灰度的用高质量刷新，文字先于封面。

PaperS3 的显示驱动在刷新的同时就能接收新的矩形，所以固件从不等待屏幕，按键和翻页可以打断正在进行的刷新。触摸由单独的任务每 10 毫秒读一次，不受收图和刷新影响。

快速刷新会留下残影。固件记着每个小块刷新过几次，等用户 20 秒没有操作后再清理：翻过页就重画整个屏幕，否则只重画时间、歌词这类自己变化的地方。清理期间来了新画面，同样立即显示。

PaperS3 的驱动在内存里保存画面的格式和固件相同，固件直接写进那块内存，不经过 M5GFX 逐点转换。画完第一幅画面后会先核对两边是否一致，不一致就继续用普通方法。升级 M5GFX 后请在真机上用 `@paper trace` 确认仍然显示 `direct=1`。

## 增加一种遥控器

按键的名称和默认功能在 `src/remote/profiles.rs`。大多数遥控器不用改代码：程序根据名称列出常见的按键，其余的键按过一次就会出现在列表里。语音使用安卓电视的 ATVV 协议，1.0 和 0.4 两个版本都支持，见 `src/remote/atvv.rs`。

## 四个版本

所有版本使用同一份代码，区别只在启动方式与安装包：

| 版本 | 程序 | 安装包 |
| --- | --- | --- |
| Linux 桌面版 | glibc 2.35，运行时加载 GTK 与 WebKit | `scripts/package_linux.sh`：`.deb`、`.rpm`、压缩包 |
| Linux 无桌面版 | 静态链接（musl），以 `--server` 启动 | `scripts/package_server.sh`，安装脚本与服务在 `packaging/server/` |
| Windows | 静态链接运行库 | `scripts/package_windows.sh`，NSIS 脚本在 `packaging/windows/` |
| macOS | 仅 Apple 芯片 | `scripts/package_macos.sh`：磁盘映像 |

`--server` 时没有“本机用户”：无论从哪里访问网页都需要密码，仅屏幕使用的地址除外。依赖桌面的功能（窗口、托盘、网易云等网页音源）不提供。设备的访问权限由服务在每次启动前以管理员身份写入（`ExecStartPre`），所以网页上的“授权”就是重新启动服务。

没有 Windows 或 Mac 时，CI 会在这两个系统上编译和运行测试。Windows 用 WinRT 连接遥控器，用原始输入读取按键；macOS 暂时没有遥控器支持。
