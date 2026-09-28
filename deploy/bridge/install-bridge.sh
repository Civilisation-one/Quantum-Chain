#!/usr/bin/env bash
# Install (or upgrade) the Tessarq bridge relayer for one committee member.
#
#   sudo ./install-bridge.sh /path/to/tessarq-bridge
#
# Creates the `tessarq-bridge` system user and /etc/tessarq-bridge (config and the member's two
# keys; 0700), and installs the binary and the systemd unit. It never creates, reads or moves keys
# (see deploy/bridge/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/tessarq-bridge" >&2
  exit 1
fi
BIN=${1:?usage: $0 /path/to/tessarq-bridge}
if [[ ! -x "$BIN" ]]; then
  echo "not an executable: $BIN" >&2
  exit 1
fi
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id tessarq-bridge >/dev/null 2>&1; then
  useradd --system --home-dir /etc/tessarq-bridge --shell /usr/sbin/nologin tessarq-bridge
fi
install -d -m 0755 /opt/tessarq/bin
install -d -m 0700 -o tessarq-bridge -g tessarq-bridge /etc/tessarq-bridge

install -m 0755 "$BIN" /opt/tessarq/bin/tessarq-bridge.new
mv -f /opt/tessarq/bin/tessarq-bridge.new /opt/tessarq/bin/tessarq-bridge

install -m 0644 "$HERE/tessarq-bridge.service" /etc/systemd/system/tessarq-bridge.service
systemctl daemon-reload

echo "installed: $(/opt/tessarq/bin/tessarq-bridge --version)"
if [[ ! -f /etc/tessarq-bridge/bridge.json ]]; then
  echo "next: put the member keys and bridge.json in /etc/tessarq-bridge (deploy/bridge/README.md),"
  echo "      then: systemctl enable --now tessarq-bridge"
else
  echo "upgrade: systemctl restart tessarq-bridge"
fi
