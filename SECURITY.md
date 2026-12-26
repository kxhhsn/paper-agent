# 安全策略 / Security policy

## 报告漏洞

请不要在公开 Issue 里报告安全问题。在本仓库的 **Security → Report a vulnerability** 页面私下提交，写明受影响的版本、复现步骤和可能的影响。

Please do not open a public issue for security problems. Use **Security → Report a vulnerability** on this repository and include the affected version, steps to reproduce and the impact.

只有最新的正式版本会获得安全修复。Only the latest release receives security fixes.

## 安全模型

- 控制页默认只接受本机访问。启用“局域网访问”后，其他设备只能使用屏幕需要的接口，而且只有用户在“屏幕”页添加过的屏幕才能获取画面和发送触摸；再启用“远程网页控制”后，其他设备才能打开控制页，设置了访问密码时需要先登录。退出、授权等桌面操作始终只能在本机进行。
- 没有桌面的主机上，除屏幕使用的接口外，任何访问都需要密码，从本机访问也不例外。密码只能从局域网首次设置，以加盐的 PBKDF2 散列保存；登录后发给浏览器的令牌同样只保存散列，连续输错后需要等待。
- 经反向代理转发的请求按其他设备对待。
- 没有设置密码时，只接受 IP 地址、`localhost`、本机名称和设置里列出的主机名；修改类请求始终要求同源。两者用来防御 DNS 重绑定和跨站请求。
- 密钥以明文保存在数据文件夹里，只有当前用户能读取，不会发给网页，也会从对话记忆和工具结果中去除。
- 程序与固件从本仓库的 GitHub Releases 下载，默认经过镜像地址，使用前核对 SHA-256。校验值直接取自 GitHub；只有无法连接 GitHub 时才取自镜像，这时需要信任所用的镜像，可以在“设置”页更换或关闭。
- 启动命令形式的 MCP 服务会运行程序，只能在本机打开的控制页里添加，没有桌面的主机上不提供。
- 网易云、QQ 和酷狗的网页在单独的进程里打开，每个平台的登录信息分开保存在数据文件夹里，退出登录时删除。
- 屏幕的热点 `Paper-Setup-…` 没有密码，只在设备没有设置或连不上 Wi-Fi 时出现。屏幕和电脑之间使用没有加密的 HTTP。

以下情况属于安全问题：绕过访问密码、主机名、同源或本机检查；从网页读取已保存的密钥；模型调用没有打开的工具；通过 MCP、自己的接口或音乐网页访问没有设置的地址；固件处理网络数据时的内存问题。把控制页暴露到公网或在不可信的网络中使用，不在防护范围内。

The project assumes a trusted LAN. Exposing the control page to the internet or an untrusted network is outside its threat model.
