#!/usr/bin/env bash
# Install (or upgrade) the CIV1 bridge relayer for one committee member.
#
#   sudo ./install-bridge.sh /path/to/civ1-bridge
#
# Creates the `civ1-bridge` system user and /etc/civ1-bridge (config and the member's two
# keys; 0700), and installs the binary and the systemd unit. It never creates, reads or moves keys
# (see deploy/bridge/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/civ1-bridge" >&2
  exit 1
fi
BIN=${1:?usage: $0 /path/to/civ1-bridge}
if [[ ! -x "$BIN" ]]; then
  echo "not an executable: $BIN" >&2
  exit 1
fi
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id civ1-bridge >/dev/null 2>&1; then
  useradd --system --home-dir /etc/civ1-bridge --shell /usr/sbin/nologin civ1-bridge
fi
install -d -m 0755 /opt/civ1/bin
install -d -m 0700 -o civ1-bridge -g civ1-bridge /etc/civ1-bridge

install -m 0755 "$BIN" /opt/civ1/bin/civ1-bridge.new
mv -f /opt/civ1/bin/civ1-bridge.new /opt/civ1/bin/civ1-bridge

install -m 0644 "$HERE/civ1-bridge.service" /etc/systemd/system/civ1-bridge.service
systemctl daemon-reload

echo "installed: $(/opt/civ1/bin/civ1-bridge --version)"
if [[ ! -f /etc/civ1-bridge/bridge.json ]]; then
  echo "next: put the member keys and bridge.json in /etc/civ1-bridge (deploy/bridge/README.md),"
  echo "      then: systemctl enable --now civ1-bridge"
else
  echo "upgrade: systemctl restart civ1-bridge"
fi
