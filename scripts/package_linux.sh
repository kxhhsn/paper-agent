#!/usr/bin/env bash
# Pack a finished build: scripts/package_linux.sh <program> <output folder>
# Makes a .deb for Debian and Ubuntu, a .rpm for Fedora and openSUSE if rpmbuild
# is there, and a .tar.gz for everything else.
set -euo pipefail
cd "$(dirname "$0")/.."
program=$(realpath "$1"); out=$2; mkdir -p "$out"; out=$(realpath "$out")
version=$("$program" --version | awk '{print $3}')
case $(uname -m) in
  x86_64) arch=x86_64 debian=amd64 ;;
  aarch64) arch=aarch64 debian=arm64 ;;
  *) echo "unsupported machine $(uname -m)" >&2; exit 1 ;;
esac
# The oldest C library this build runs with, taken from the program itself.
libc=$(objdump -T "$program" | grep -oE 'GLIBC_[0-9.]+' | sed 's/GLIBC_//' | sort -V | tail -1)

work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
python3 scripts/licenses.py "$work/THIRD-PARTY-LICENSES.txt"
root=$work/deb
install -Dm755 "$program" "$root/usr/bin/paper-agent"
install -Dm644 packaging/linux/paper-agent.desktop -t "$root/usr/share/applications"
install -Dm644 assets/icon/paper-agent.svg -t "$root/usr/share/icons/hicolor/scalable/apps"
install -Dm644 assets/icon/paper-agent-256.png "$root/usr/share/icons/hicolor/256x256/apps/paper-agent.png"
install -Dm644 assets/digits.LICENSE.txt "$work/THIRD-PARTY-LICENSES.txt" -t "$root/usr/share/doc/paper-agent"
gzip -9n "$root/usr/share/doc/paper-agent/THIRD-PARTY-LICENSES.txt"
{
  echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
  echo "Upstream-Name: Paper Agent"
  echo
  echo "Files: *"
  echo "Copyright: the Paper Agent contributors"
  echo "License: GPL-3"
  echo " On Debian systems the full text is in /usr/share/common-licenses/GPL-3."
} | install -Dm644 /dev/stdin "$root/usr/share/doc/paper-agent/copyright"
install -d "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: paper-agent
Version: $version
Architecture: $debian
Maintainer: Paper Agent contributors <noreply@users.noreply.github.com>
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: libc6 (>= $libc), libgcc-s1
Recommends: fonts-noto-cjk, libwebkitgtk-6.0-4 | libwebkit2gtk-4.1-0, pkexec | policykit-1, xdg-utils
Suggests: bluez, ffmpeg, gstreamer1.0-libav
Section: utils
Priority: optional
Description: Dashboard and voice assistant for e-paper displays
 Shows weather, quotes and music on an M5Stack PaperS3, a ZECTRIX NOTE4 or any
 device with a web browser, and answers questions spoken into a Bluetooth
 voice remote. Includes the control page, a tray symbol and firmware
 installation over USB.
CONTROL
dpkg-deb --root-owner-group -Zxz --build "$root" "$out/paper-agent_${version}_${debian}.deb" >/dev/null

if command -v rpmbuild >/dev/null; then
  cp -a "$root" "$work/rpm-files"; rm -r "$work/rpm-files/DEBIAN"
  rpmbuild -bb --quiet --target "$arch" --define "_topdir $work/rpm" --define "_rpmdir $work" --define "app_version $version" \
    --define "app_files $work/rpm-files" --define '_build_id_links none' --define '__strip /bin/true' packaging/linux/paper-agent.spec
  cp "$work/$arch"/*.rpm "$out/"
fi

folder=paper-agent-$version-linux-$arch
install -Dm755 "$program" "$work/$folder/paper-agent"
install -m644 LICENSE README.md "$work/THIRD-PARTY-LICENSES.txt" -t "$work/$folder"
tar -C "$work" --owner=0 --group=0 --sort=name -czf "$out/$folder.tar.gz" "$folder"
ls -l "$out"
