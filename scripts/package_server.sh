#!/usr/bin/env bash
# Pack a finished build for computers without a desktop:
# scripts/package_server.sh <program> <output folder>
# One archive for all distributions, and the script that downloads and installs it.
set -euo pipefail
cd "$(dirname "$0")/.."
program=$(realpath "$1"); out=$2; mkdir -p "$out"; out=$(realpath "$out")
fonts=${FONTS:-/usr/share/fonts/opentype/noto}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
arch=$(file -b "$program" | grep -oE 'x86-64|aarch64' | head -n 1 | sed 's/x86-64/x86_64/')
folder=paper-agent-server-$version-$arch
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
mkdir "$work/$folder"
install -m755 "$program" "$work/$folder/paper-agent"
install -m755 packaging/server/install.sh "$work/$folder/install.sh"
install -m644 packaging/server/paper-agent.service LICENSE -t "$work/$folder"
python3 scripts/licenses.py "$work/$folder/THIRD-PARTY-LICENSES.txt" "$arch-unknown-linux-musl"
install -m644 assets/NotoSansSC.LICENSE.txt -t "$work/$folder"
for weight in Regular Bold; do
  "${PYTHON:-python3}" scripts/subset_font.py "$fonts/NotoSansCJK-$weight.ttc" "$work/$folder/NotoSansSC-$weight.otf"
done
tar -C "$work" --owner=0 --group=0 --sort=name -czf "$out/$folder.tar.gz" "$folder"
install -m755 packaging/server/install.sh "$out/install-server.sh"
ls -l "$out"
