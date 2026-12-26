# 无桌面主机

服务器、树莓派与虚拟机上没有图形桌面，Paper Agent 作为系统服务运行，全部操作在网页中完成。适用于使用 systemd 的 Linux 发行版，支持 x86_64 与 ARM64。

## 安装

```bash
curl -fsSL https://github.com/kxhhsn/paper-agent/releases/latest/download/install-server.sh | sudo sh
```

安装脚本依次完成：下载并核对安装包、创建名为 `paper-agent` 的系统用户、注册并启动服务。防火墙（ufw 或 firewalld）启用时，会放行网页使用的端口。完成后终端显示网页地址，例如 `http://192.168.1.20:8765`。

选项写在 `sudo sh -s --` 之后，例如 `… | sudo sh -s -- --user 用户名`：

| 选项 | 作用 |
| --- | --- |
| `--user 用户名` | 以已有用户的身份运行，可以读取该用户的音乐 |
| `--mirror 地址` | 通过其他镜像下载；留空（`--mirror ''`）则直接从 GitHub 下载 |
| `--uninstall` | 卸载程序，保留设置与数据 |
| `--purge` | 卸载程序，并删除设置与数据 |

不能联网的主机可以先在别处下载 `paper-agent-server-<版本>-x86_64.tar.gz`，解压后在文件夹中运行 `sudo sh install.sh`。

## 使用

- **访问密码**：首次打开网页时设置，只接受来自局域网的访问。之后每台设备登录一次，90 天未使用时需要重新登录。忘记密码时，在主机上运行 `sudo paper-agent reset-password`，然后重新打开网页。
- **时区**：服务器常使用 UTC 时间。首次打开网页时，未设置时区的主机会采用浏览器所在的时区，之后可在“设置”页更改；主机本身的时间不受影响。
- **更新**：重新运行安装命令。“设置”页检查到新版本时会显示这条命令。
- **运行状态与日志**：`systemctl status paper-agent`、`journalctl -u paper-agent`，网页的“设置”页也显示最近的日志。
- **数据**：保存在 `/var/lib/paper-agent`，备份这个文件夹即可。

## 音乐文件夹

服务默认以 `paper-agent` 用户运行，只能读取允许其他用户读取的文件夹。音乐放在自己的主文件夹中时，任选一种方法：

- 允许同组用户读取，并把 `paper-agent` 加入自己的用户组：

  ```bash
  chmod g+x ~ && sudo usermod -aG "$(id -gn)" paper-agent && sudo systemctl restart paper-agent
  ```

- 重新运行安装命令，加上 `--user 自己的用户名`。

NAS 上的共享文件夹先挂载到 `/mnt` 或 `/media`，再在“音乐”页选择。

## 设备

- **PaperS3 与 NOTE4**：在“屏幕”页搜索并添加，与有桌面的电脑相同。通过 USB 安装固件时，服务启动时已获得访问权限。
- **遥控器**：主机需要蓝牙适配器与 `bluez` 软件包。运行 `bluetoothctl`，输入 `scan on`，使遥控器进入配对状态，再依次输入 `pair 地址`、`trust 地址`、`connect 地址`，然后在“遥控器”页添加并点击“授权”。
- **声音**：服务器通常没有声音输出，可以由 NOTE4 播放音乐与语音。网易云、QQ 与酷狗音乐通过官方网页播放，需要图形桌面，因此不可用。

## 反向代理

网页本身不加密，从局域网以外访问时，请使用 VPN，或通过启用 HTTPS 的反向代理。代理需要支持 WebSocket，并保留 `Host`：

```nginx
location / {
    proxy_pass http://127.0.0.1:8765;
    proxy_http_version 1.1;
    proxy_set_header Host $http_host;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
}
```

## 不使用 systemd

解压安装包后直接运行：

```bash
./paper-agent --server
```

`--headless` 与它的区别是网页仅限本机打开，不需要密码，适合只通过 SSH 端口转发使用的场合。
