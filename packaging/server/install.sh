#!/bin/sh
# Installs Paper Agent on a Linux computer without a desktop, or updates it:
#
#   curl -fsSL https://github.com/kxhhsn/paper-agent/releases/latest/download/install-server.sh | sudo sh
#
# Options are given after `sudo sh -s --`:
#   --user NAME    run as this user, who can read your music, instead of one of its own
#   --mirror URL   download through this address; an empty one means directly from GitHub
#   --uninstall    remove the program, keep settings and data
#   --purge        remove settings and data as well
set -eu

repository=kxhhsn/paper-agent
mirror=https://github.662002.xyz
bin=/usr/local/bin/paper-agent
share=/usr/local/share/paper-agent
unit=/etc/systemd/system/paper-agent.service
rules=/etc/udev/rules.d/71-paper-agent.rules
data=/var/lib/paper-agent

say() { printf '%s\n' "$*"; }
fail() { printf '%s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

user=''; action=install
while [ $# -gt 0 ]; do
  case $1 in
    --user) user=${2:?--user 后面需要用户名}; shift ;;
    --mirror) mirror=${2?--mirror 后面需要地址}; shift ;;
    --uninstall) action=uninstall ;;
    --purge) action=purge ;;
    *) fail "不认识的选项：$1" ;;
  esac
  shift
done

[ "$(uname -s)" = Linux ] || fail "这个脚本用于 Linux。Windows 与 macOS 请从 https://github.com/$repository/releases 下载。"
[ "$(id -u)" = 0 ] || fail "需要管理员权限，请在命令中使用 sudo。"
have systemctl && [ -d /run/systemd/system ] || fail "这个系统没有使用 systemd。可以解压安装包，直接运行：./paper-agent --server"

if [ $action != install ]; then
  systemctl disable --now paper-agent 2>/dev/null || true
  rm -f "$unit" "$rules" "$bin"
  rm -rf /usr/local/share/paper-agent
  systemctl daemon-reload
  if [ $action = purge ]; then
    rm -rf /var/lib/paper-agent
    if id paper-agent >/dev/null 2>&1; then userdel paper-agent 2>/dev/null || true; fi
    say "Paper Agent 已卸载，设置与数据已删除。"
  else
    say "Paper Agent 已卸载。设置与数据保留在 $data，重新安装后继续使用。"
  fi
  exit 0
fi

case $(uname -m) in
  x86_64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *) fail "没有适用于 $(uname -m) 的安装包，支持 x86_64 与 aarch64。" ;;
esac

fetch() { # ADDRESS FILE
  if have curl; then curl -fsSL --retry 2 --connect-timeout 10 -o "$2" "$1"
  elif have wget; then wget -q --timeout=20 --tries=2 -O "$2" "$1"
  else fail "需要 curl 或 wget。"; fi
}
files=https://github.com/$repository/releases/latest/download
direct() { fetch "$files/$1" "$2"; } # NAME FILE
mirrored() { [ -n "$mirror" ] && fetch "${mirror%/}/$files/$1" "$2" 2>/dev/null; }

# In an unpacked package the files are already there.
here=$(cd "$(dirname "$0")" 2>/dev/null && pwd || echo /)
work=''
if [ ! -x "$here/paper-agent" ] || [ ! -f "$here/paper-agent.service" ]; then
  work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
  say "正在下载…"
  # From GitHub itself if possible, or the mirror would vouch for its own files.
  if ! direct SHA256SUMS.txt "$work/sums" 2>/dev/null; then
    mirrored SHA256SUMS.txt "$work/sums" || fail "无法连接 GitHub 与镜像地址，请检查网络。"
    say "无法直接连接 GitHub，校验值取自镜像地址。"
  fi
  line=$(grep "paper-agent-server-.*-$arch\.tar\.gz\$" "$work/sums" | head -n 1)
  [ -n "$line" ] || fail "最新版本中没有适用于 $arch 的安装包。"
  name=$(printf '%s' "$line" | sed 's/^[0-9a-f]* [ *]*//')
  # GitHub is slow in some countries.
  mirrored "$name" "$work/package.tar.gz" || direct "$name" "$work/package.tar.gz" || fail "下载 $name 没有成功，请重试。"
  [ "$(sha256sum "$work/package.tar.gz" | cut -d ' ' -f 1)" = "${line%% *}" ] || fail "下载的文件与校验值不一致，没有安装。请重试。"
  tar -xzf "$work/package.tar.gz" -C "$work" --strip-components=1
  here=$work
fi
version=$("$here/paper-agent" --version | sed 's/.* //')

if [ -z "$user" ] && [ -f "$unit" ]; then
  # An update keeps the user that was chosen before.
  user=$(sed -n 's/^User=//p' "$unit" | head -n 1)
fi
user=${user:-paper-agent}
if ! id "$user" >/dev/null 2>&1; then
  [ "$user" = paper-agent ] || fail "没有名为 $user 的用户。"
  useradd --system --user-group --home-dir "$data" --no-create-home --shell "$(command -v nologin || echo /bin/false)" "$user"
fi
# Some systems only let this group talk to Bluetooth.
if getent group bluetooth >/dev/null 2>&1; then usermod -aG bluetooth "$user"; fi

install -d "$share"
# A running program cannot be written to, but its file can be replaced.
install -m755 "$here/paper-agent" "$bin.new"
mv -f "$bin.new" "$bin"
for file in "$here"/*.otf "$here"/*.txt "$here/LICENSE" "$here/install.sh"; do
  if [ -f "$file" ]; then install -m644 "$file" "$share/"; fi
done
sed "s/^User=.*/User=$user/; s/--owner paper-agent/--owner $user/" "$here/paper-agent.service" > "$unit.new"
mv -f "$unit.new" "$unit"
if have restorecon; then restorecon "$bin" "$unit" 2>/dev/null || true; fi
systemctl daemon-reload
systemctl enable paper-agent 2>/dev/null
rm -f "$data/instance.json"
systemctl restart paper-agent || fail "服务没有启动。查看原因：journalctl -u paper-agent -n 30"

# The program takes the next free port if another one uses its own.
port=''
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
  port=$(sed -n 's/.*"port": *\([0-9]*\).*/\1/p' "$data/instance.json" 2>/dev/null || true)
  [ -z "$port" ] || break
  sleep 0.5
done
[ -n "$port" ] || fail "服务没有启动。查看原因：journalctl -u paper-agent -n 30"

if have ufw && ufw status 2>/dev/null | grep -q '^Status: active'; then
  ufw allow "$port" >/dev/null && say "已在防火墙（ufw）中放行端口 $port。"
elif have firewall-cmd && firewall-cmd --state >/dev/null 2>&1; then
  for protocol in tcp udp; do firewall-cmd -q --permanent --add-port="$port/$protocol"; done
  firewall-cmd -q --reload && say "已在防火墙（firewalld）中放行端口 $port。"
fi

# On some systems sudo does not look into /usr/local/bin.
[ "$(command -v paper-agent || true)" = "$bin" ] && command=paper-agent || command=$bin
address=$(ip -4 route get 223.5.5.5 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1)
say "
Paper Agent $version 已安装，开机后自动运行。

  打开网页  http://${address:-本机地址}:$port
  首次打开时设置访问密码。

  重设密码  sudo $command reset-password
  运行状态  systemctl status paper-agent
  卸载      sudo sh $share/install.sh --uninstall
"
