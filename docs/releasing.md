# 发布新版本

1. 确认 `main` 上的 CI 通过。
2. 修改 `Cargo.toml` 的 `version`，然后运行一次 `cargo check` 更新 `Cargo.lock`。固件会自动使用同一个版本号。
3. 在 `CHANGELOG.md` 把“未发布”的内容移到新版本标题下，例如 `## [1.5.0]`，再留一个空的 `## [未发布]`。
4. 提交后打标签并推送，标签必须是 `v` 加程序版本号：

   ```bash
   git tag v1.5.0
   git push origin main v1.5.0
   ```

[Release 工作流](../.github/workflows/release.yml)会编译固件和各个平台的程序，以 CHANGELOG 中这个版本的内容为说明创建 Release，并上传：

| 文件 | 内容 |
| --- | --- |
| `paper-agent-papers3-v1.5.0.bin` | PaperS3 的固件，应用从这里下载。文件名的开头不能改 |
| `firmware-licenses.txt` | 固件所用库的许可 |
| `paper-agent_1.5.0_amd64.deb`、`…_arm64.deb` | Debian、Ubuntu |
| `paper-agent-1.5.0-1.x86_64.rpm`、`….aarch64.rpm` | Fedora、openSUSE |
| `paper-agent-1.5.0-linux-….tar.gz` | 其他 Linux |
| `paper-agent-server-1.5.0-….tar.gz` | 没有桌面的 Linux，静态链接，自带中文字体 |
| `install-server.sh` | 下载并安装上一项的脚本，文件名不能改 |
| `paper-agent-1.5.0-windows-x86_64-setup.exe` | Windows |
| `paper-agent-1.5.0-macos-arm64.dmg` | macOS（Apple 芯片） |
| `SHA256SUMS.txt` | 校验值 |

程序从 `src/releases.rs` 中 `REPOSITORY` 指定的仓库获取固件和检查更新，安装脚本使用 `packaging/server/install.sh` 中的同名设置。复刻（fork）后发布前，请把两处改为自己的仓库。

发布前，工作流会在 x86 与 ARM 上各安装一次 `.deb` 与无桌面版，确认网页能打开，否则不发布。CI 另外在 Ubuntu 22.04、24.04、26.04，Debian 12、13，Fedora，openSUSE Leap、Tumbleweed 与 Arch 中安装并启动程序（`scripts/try_package.sh`）。

## 在自己电脑上打包

```bash
cargo build --release
scripts/package_linux.sh target/release/paper-agent dist

# 没有桌面的主机：静态链接，需要 musl 工具链与 fonttools
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
scripts/package_server.sh target/x86_64-unknown-linux-musl/release/paper-agent dist

pio run -d firmware
python3 scripts/merge_firmware.py papers3 dist/paper-agent-papers3-test.bin
```

合并后的固件可以在“屏幕”页用“选择电脑上的 .bin 文件”先试装一次。
