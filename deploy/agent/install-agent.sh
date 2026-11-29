#!/usr/bin/env bash
# Install (or upgrade) the CIV1 DePIN node agent on a systemd Linux device.
#
#   sudo ./install-agent.sh /path/to/civ1-agent [/path/to/civ1]
#
# Creates the `civ1-agent` system user, /opt/civ1/bin and /etc/civ1-agent (config and node
# key; 0700), and installs the binaries and the systemd unit. The optional `civ1` CLI is needed
# on the device only to create the node key and sign the enrollment request. It never creates,
# reads or moves keys (see deploy/agent/README.md).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/civ1-agent [/path/to/civ1]" >&2
  exit 1
fi
AGENT=${1:?usage: $0 /path/to/civ1-agent [/path/to/civ1]}
CLI=${2:-}
HERE=$(cd "$(dirname "$0")" && pwd)

if ! id civ1-agent >/dev/null 2>&1; then
  useradd --system --home-dir /etc/civ1-agent --shell /usr/sbin/nologin civ1-agent
fi
install -d -m 0755 /opt/civ1/bin
install -d -m 0700 -o civ1-agent -g civ1-agent /etc/civ1-agent

install_bin() { install -m 0755 "$1" "/opt/civ1/bin/$2.new" && mv -f "/opt/civ1/bin/$2.new" "/opt/civ1/bin/$2"; }
install_bin "$AGENT" civ1-agent
if [[ -n "$CLI" ]]; then
  install_bin "$CLI" civ1
  ln -sf /opt/civ1/bin/civ1 /usr/local/bin/civ1
fi

install -m 0644 "$HERE/civ1-agent.service" /etc/systemd/system/civ1-agent.service
systemctl daemon-reload

echo "installed: $(/opt/civ1/bin/civ1-agent --version)"
if [[ ! -f /etc/civ1-agent/agent.json ]]; then
  echo "next: create the node key and agent.json as the civ1-agent user (deploy/agent/README.md),"
  echo "      then: systemctl enable --now civ1-agent"
else
  echo "upgrade: systemctl restart civ1-agent"
fi
