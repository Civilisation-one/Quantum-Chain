#!/usr/bin/env bash
# Install (or upgrade) a Tessarq node on a systemd Linux host.
#
#   sudo ./install.sh /path/to/tessarq
#
# Creates the `tessarq` system user, /opt/tessarq/bin, /etc/tessarq (config, keys; 0700) and
# /var/lib/tessarq (block log; 0700), installs the binary and the systemd unit. It never creates,
# reads or moves keys: the operator does that as the tessarq user (see deploy/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/tessarq" >&2
  exit 1
fi
BIN=${1:?usage: $0 /path/to/tessarq}
if [[ ! -x "$BIN" ]]; then
  echo "not an executable: $BIN" >&2
  exit 1
fi
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id tessarq >/dev/null 2>&1; then
  useradd --system --home-dir /var/lib/tessarq --shell /usr/sbin/nologin tessarq
fi
install -d -m 0755 /opt/tessarq/bin
install -d -m 0700 -o tessarq -g tessarq /etc/tessarq /var/lib/tessarq

# Atomic replace, so a running node keeps its old binary until restart.
install -m 0755 "$BIN" /opt/tessarq/bin/tessarq.new
mv -f /opt/tessarq/bin/tessarq.new /opt/tessarq/bin/tessarq
ln -sf /opt/tessarq/bin/tessarq /usr/local/bin/tessarq

install -m 0644 "$HERE/tessarq.service" /etc/systemd/system/tessarq.service
systemctl daemon-reload

echo "installed: $(/opt/tessarq/bin/tessarq --version)"
if [[ ! -f /etc/tessarq/config.json ]]; then
  echo "next: create keys and /etc/tessarq/config.json as the tessarq user (deploy/README.md, steps 3-5),"
  echo "      then: systemctl enable --now tessarq"
else
  echo "upgrade: systemctl restart tessarq   (or start, if it halted for an upgrade)"
fi
