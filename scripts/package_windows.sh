#!/usr/bin/env bash
# Make the installer for Windows out of a finished build, on Linux and with NSIS:
# scripts/package_windows.sh <program.exe> <output folder>
set -euo pipefail
cd "$(dirname "$0")/.."
program=$(realpath "$1"); out=$2; mkdir -p "$out"; out=$(realpath "$out")
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
python3 scripts/licenses.py "$work/THIRD-PARTY-LICENSES.txt" x86_64-pc-windows-msvc
makensis -V2 -INPUTCHARSET UTF8 -DVERSION="$version" -DSOURCE="$PWD" -DBUILT="$program" -DLICENSES="$work/THIRD-PARTY-LICENSES.txt" \
  -DOUT="$out/paper-agent-$version-windows-x86_64-setup.exe" packaging/windows/installer.nsi
ls -l "$out"
