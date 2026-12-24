# 发布新版本

1. 确认 `main` 上的 CI 通过。
2. 修改 `Cargo.toml` 的 `version`，然后运行一次 `cargo check` 更新 `Cargo.lock`。固件会自动使用同一个版本号。
3. 在 `CHANGELOG.md` 把“未发布”的内容移到新版本标题下，例如 `## [1.5.0]`，再留一个空的 `## [未发布]`。
4. 提交后打标签并推送，标签必须是 `v` 加程序版本号：

   ```bash
   git tag v1.5.0
   git push origin main v1.5.0
   ```

[Release 工作流](../.github/workflows/release.yml)会编译固件和三个平台的程序，以 CHANGELOG 中这个版本的内容为说明创建 Release，并上传：

| 文件 | 内容 |
| --- | --- |
| `paper-agent-papers3-v1.5.0.bin`、`paper-agent-m5paper-v1.5.0.bin` | 两种屏幕的固件，应用从这里下载。文件名的开头不能改 |
| `firmware-licenses.txt` | 固件所用库的许可 |
| `paper-agent_1.5.0_amd64.deb`、`…_arm64.deb` | Debian、Ubuntu |
| `paper-agent-1.5.0-linux-….tar.gz` | 其他 Linux |
| `paper-agent-1.5.0-windows-x86_64.zip` | Windows |
| `paper-agent-1.5.0-macos.zip` | macOS（Intel 和 Apple 芯片通用） |
| `SHA256SUMS.txt` | 校验值 |

编译时会自动记下所在的 GitHub 仓库，发布出去的程序就从同一个仓库获取固件和检查更新。复刻（fork）后发布也不用改代码。

## 在自己电脑上打包

```bash
cargo build --release
scripts/package_linux.sh target/release/paper-agent dist

pio run -d firmware
python3 scripts/merge_firmware.py papers3 dist/paper-agent-papers3-test.bin
python3 scripts/merge_firmware.py m5paper dist/paper-agent-m5paper-test.bin
```

合并后的固件可以在“屏幕”页用“选择电脑上的 .bin 文件”先试装一次。
