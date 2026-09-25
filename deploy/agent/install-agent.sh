#!/usr/bin/env bash
# Install (or upgrade) the Tessarq DePIN node agent on a systemd Linux device.
#
#   sudo ./install-agent.sh /path/to/tessarq-agent [/path/to/tessarq]
#
# Creates the `tessarq-agent` system user, /opt/tessarq/bin and /etc/tessarq-agent (config and node
# key; 0700), and installs the binaries and the systemd unit. The optional `tessarq` CLI is needed
# on the device only to create the node key and sign the enrollment request. It never creates,
# reads or moves keys (see deploy/agent/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/tessarq-agent [/path/to/tessarq]" >&2
  exit 1
fi
AGENT=${1:?usage: $0 /path/to/tessarq-agent [/path/to/tessarq]}
CLI=${2:-}
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id tessarq-agent >/dev/null 2>&1; then
  useradd --system --home-dir /etc/tessarq-agent --shell /usr/sbin/nologin tessarq-agent
fi
install -d -m 0755 /opt/tessarq/bin
install -d -m 0700 -o tessarq-agent -g tessarq-agent /etc/tessarq-agent

install_bin() { install -m 0755 "$1" "/opt/tessarq/bin/$2.new" && mv -f "/opt/tessarq/bin/$2.new" "/opt/tessarq/bin/$2"; }
install_bin "$AGENT" tessarq-agent
if [[ -n "$CLI" ]]; then
  install_bin "$CLI" tessarq
  ln -sf /opt/tessarq/bin/tessarq /usr/local/bin/tessarq
fi

install -m 0644 "$HERE/tessarq-agent.service" /etc/systemd/system/tessarq-agent.service
systemctl daemon-reload

echo "installed: $(/opt/tessarq/bin/tessarq-agent --version)"
if [[ ! -f /etc/tessarq-agent/agent.json ]]; then
  echo "next: create the node key and agent.json as the tessarq-agent user (deploy/agent/README.md),"
  echo "      then: systemctl enable --now tessarq-agent"
else
  echo "upgrade: systemctl restart tessarq-agent"
fi
