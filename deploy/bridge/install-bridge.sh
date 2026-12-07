#!/usr/bin/env bash
# Install (or upgrade) the CIV1 bridge relayer for one committee member.
#
#   sudo ./install-bridge.sh /path/to/civ1-bridge [/path/to/civ1]
#
# Give the `civ1` CLI as well on a machine that doesn't already have it: the member's CIV1 key
# is made with it (deploy/bridge/README.md, step 2).
#
# Creates the `civ1-bridge` system user and /etc/civ1-bridge (config and the member's two
# keys; 0700), and installs the binary and the systemd unit. It never creates, reads or moves keys
# (see deploy/bridge/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/civ1-bridge [/path/to/civ1]" >&2
  exit 1
fi
BIN=${1:?usage: $0 /path/to/civ1-bridge [/path/to/civ1]}
CLI=${2:-}
for f in "$BIN" ${CLI:+"$CLI"}; do
  if [[ ! -x "$f" ]]; then
    echo "not an executable: $f" >&2
    exit 1
  fi
done
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id civ1-bridge >/dev/null 2>&1; then
  useradd --system --home-dir /etc/civ1-bridge --shell /usr/sbin/nologin civ1-bridge
fi
install -d -m 0755 /opt/civ1/bin
install -d -m 0700 -o civ1-bridge -g civ1-bridge /etc/civ1-bridge

install -m 0755 "$BIN" /opt/civ1/bin/civ1-bridge.new
mv -f /opt/civ1/bin/civ1-bridge.new /opt/civ1/bin/civ1-bridge
if [[ -n "$CLI" ]]; then
  install -m 0755 "$CLI" /opt/civ1/bin/civ1.new
  mv -f /opt/civ1/bin/civ1.new /opt/civ1/bin/civ1
  ln -sf /opt/civ1/bin/civ1 /usr/local/bin/civ1
fi

install -m 0644 "$HERE/civ1-bridge.service" /etc/systemd/system/civ1-bridge.service
systemctl daemon-reload

echo "installed: $(/opt/civ1/bin/civ1-bridge --version)"
if [[ ! -f /etc/civ1-bridge/bridge.json ]]; then
  echo "next: put the member keys and bridge.json in /etc/civ1-bridge (deploy/bridge/README.md),"
  echo "      then: systemctl enable --now civ1-bridge"
else
  echo "upgrade: systemctl restart civ1-bridge"
fi
