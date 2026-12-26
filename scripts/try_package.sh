#!/bin/sh
# Install a package in a fresh system, start the program without a desktop and
# ask for its page: scripts/try_package.sh <package>
# Meant for containers of the distributions, see .github/workflows/ci.yml.
set -eu
package=$1
case $package in
  *.deb) apt-get update -qq && apt-get install -y -qq --no-install-recommends curl "$package" >/dev/null ;;
  *.rpm)
    if command -v zypper >/dev/null; then zypper -q -n install --no-recommends --allow-unsigned-rpm curl "$package"
    else dnf -q -y install --setopt=install_weak_deps=False curl "$package"; fi ;;
  *.tar.gz)
    command -v curl >/dev/null || pacman -Sy --noconfirm curl >/dev/null
    tar -xzf "$package" -C /tmp && install -m755 /tmp/paper-agent-*/paper-agent /usr/bin/ ;;
esac
paper-agent --version
paper-agent --headless --silent --data-dir /tmp/data &
for _ in $(seq 50); do
  if curl -fs http://127.0.0.1:8765/ | grep -q page.js; then echo "works here"; paper-agent quit --data-dir /tmp/data; exit 0; fi
  sleep 0.2
done
echo "no answer" >&2; exit 1
