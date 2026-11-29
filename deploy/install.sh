#!/usr/bin/env bash
# Install (or upgrade) a CIV1 node on a systemd Linux host.
#
#   sudo ./install.sh /path/to/civ1
#
# Creates the `civ1` system user, /opt/civ1/bin, /etc/civ1 (config, keys; 0700) and
# /var/lib/civ1 (block log; 0700), installs the binary and the systemd unit. It never creates,
# reads or moves keys: the operator does that as the civ1 user (see deploy/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/civ1" >&2
  exit 1
fi
BIN=${1:?usage: $0 /path/to/civ1}
if [[ ! -x "$BIN" ]]; then
  echo "not an executable: $BIN" >&2
  exit 1
fi
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id civ1 >/dev/null 2>&1; then
  useradd --system --home-dir /var/lib/civ1 --shell /usr/sbin/nologin civ1
fi
install -d -m 0755 /opt/civ1/bin
install -d -m 0700 -o civ1 -g civ1 /etc/civ1 /var/lib/civ1

# Atomic replace, so a running node keeps its old binary until restart.
install -m 0755 "$BIN" /opt/civ1/bin/civ1.new
mv -f /opt/civ1/bin/civ1.new /opt/civ1/bin/civ1
ln -sf /opt/civ1/bin/civ1 /usr/local/bin/civ1

install -m 0644 "$HERE/civ1.service" /etc/systemd/system/civ1.service
systemctl daemon-reload

echo "installed: $(/opt/civ1/bin/civ1 --version)"
if [[ ! -f /etc/civ1/config.json ]]; then
  echo "next: create keys and /etc/civ1/config.json as the civ1 user (deploy/README.md, steps 3-5),"
  echo "      then: systemctl enable --now civ1"
else
  echo "upgrade: systemctl restart civ1   (or start, if it halted for an upgrade)"
fi
