# 参与贡献

欢迎提交 Issue 和 Pull Request，中文或英文都可以。Contributions in English are welcome too.

## 开发环境

安装 [Rust](https://rustup.rs/) 1.92 以上即可，Linux 上不需要额外的开发包。

```bash
cargo run -- --verbose        # 数据在 ~/.local/share/paper-agent，可用 --data-dir 换一个文件夹
cargo test                    # 不访问网络，也不会发出声音
cargo run --example screens -- 文件夹    # 把每一页画成图片，改页面时用来看效果
cargo clippy --all-targets
cargo fmt
```

固件在 `firmware/`，用 [PlatformIO](https://platformio.org/) 编译：`pio run -d firmware`。`firmware/tests/` 里的测试在电脑上运行，命令写在 [CI 配置](.github/workflows/ci.yml) 里。

代码结构见 [docs/architecture.md](docs/architecture.md)。

## 提交 Pull Request 前

- 一个 PR 只做一件事，说明改了什么、为什么改。
- 新功能和缺陷修复请附带测试。
- 用户能看到的变化写进 [CHANGELOG.md](CHANGELOG.md) 的“未发布”部分。
- 修改类接口要保留同源检查，密钥不能回传到网页。
- 不要提交密钥、数据文件夹里的文件或音乐平台的登录信息。

## 报告问题

使用 Issue 模板，附上版本、系统和“设置 → 运行日志”。日志里可能有地址，提交前请检查。安全问题请按 [SECURITY.md](SECURITY.md) 私下报告。

提交贡献即表示你同意以 [GPL-3.0-only](LICENSE) 许可发布你的代码。
