#!/usr/bin/env bash
# Install (or upgrade) the CIV1 testnet faucet, usually on the public RPC server.
#
#   sudo ./install-faucet.sh /path/to/civ1-faucet
#
# Creates the `civ1-faucet` system user and /etc/civ1-faucet (config and faucet key; 0700),
# and installs the binary and the systemd unit. It never creates, reads or moves keys (see
# deploy/faucet/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/civ1-faucet" >&2
  exit 1
fi
BIN=${1:?usage: $0 /path/to/civ1-faucet}
if [[ ! -x "$BIN" ]]; then
  echo "not an executable: $BIN" >&2
  exit 1
fi
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id civ1-faucet >/dev/null 2>&1; then
  useradd --system --home-dir /etc/civ1-faucet --shell /usr/sbin/nologin civ1-faucet
fi
install -d -m 0755 /opt/civ1/bin
install -d -m 0700 -o civ1-faucet -g civ1-faucet /etc/civ1-faucet

install -m 0755 "$BIN" /opt/civ1/bin/civ1-faucet.new
mv -f /opt/civ1/bin/civ1-faucet.new /opt/civ1/bin/civ1-faucet

install -m 0644 "$HERE/civ1-faucet.service" /etc/systemd/system/civ1-faucet.service
systemctl daemon-reload

echo "installed: $(/opt/civ1/bin/civ1-faucet --version)"
if [[ ! -f /etc/civ1-faucet/faucet.json ]]; then
  echo "next: put the faucet key and faucet.json in /etc/civ1-faucet (deploy/faucet/README.md),"
  echo "      then: systemctl enable --now civ1-faucet"
else
  echo "upgrade: systemctl restart civ1-faucet"
fi
