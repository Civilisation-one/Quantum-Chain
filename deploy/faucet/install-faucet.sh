#!/usr/bin/env bash
# Install (or upgrade) the Tessarq testnet faucet, usually on the public RPC server.
#
#   sudo ./install-faucet.sh /path/to/tessarq-faucet
#
# Creates the `tessarq-faucet` system user and /etc/tessarq-faucet (config and faucet key; 0700),
# and installs the binary and the systemd unit. It never creates, reads or moves keys (see
# deploy/faucet/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/tessarq-faucet" >&2
  exit 1
fi
BIN=${1:?usage: $0 /path/to/tessarq-faucet}
if [[ ! -x "$BIN" ]]; then
  echo "not an executable: $BIN" >&2
  exit 1
fi
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id tessarq-faucet >/dev/null 2>&1; then
  useradd --system --home-dir /etc/tessarq-faucet --shell /usr/sbin/nologin tessarq-faucet
fi
install -d -m 0755 /opt/tessarq/bin
install -d -m 0700 -o tessarq-faucet -g tessarq-faucet /etc/tessarq-faucet

install -m 0755 "$BIN" /opt/tessarq/bin/tessarq-faucet.new
mv -f /opt/tessarq/bin/tessarq-faucet.new /opt/tessarq/bin/tessarq-faucet

install -m 0644 "$HERE/tessarq-faucet.service" /etc/systemd/system/tessarq-faucet.service
systemctl daemon-reload

echo "installed: $(/opt/tessarq/bin/tessarq-faucet --version)"
if [[ ! -f /etc/tessarq-faucet/faucet.json ]]; then
  echo "next: put the faucet key and faucet.json in /etc/tessarq-faucet (deploy/faucet/README.md),"
  echo "      then: systemctl enable --now tessarq-faucet"
else
  echo "upgrade: systemctl restart tessarq-faucet"
fi
