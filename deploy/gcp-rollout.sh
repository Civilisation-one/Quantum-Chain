#!/usr/bin/env bash
# Roll a new Tessarq build out to the Testnet-0 VMs on Google Cloud, from tessarq-v1.
#
#   deploy/gcp-rollout.sh install              # install the build on every VM, one at a time
#   deploy/gcp-rollout.sh install-halted       # the chain has stopped: install everywhere, then wait
#   deploy/gcp-rollout.sh signal <version>     # every validator signals the upgrade to <version>
#   deploy/gcp-rollout.sh status               # height, versions and peers on every VM
#
# Run it from the source directory on tessarq-v1 after `cargo build --release -p tessarq-node`.
# `gcloud` must be logged in as you (`gcloud auth login --no-launch-browser`), not the VM's
# service account. Override the VM names with VALIDATORS="…" and RPC_NODES="…".
set -euo pipefail

VALIDATORS=${VALIDATORS:-"tessarq-v1 tessarq-v2 tessarq-v3 tessarq-v4"}
RPC_NODES=${RPC_NODES:-"tessarq-rpc"}
ZONE=${ZONE:-$(curl -s -H 'Metadata-Flavor: Google' \
  http://metadata.google.internal/computeMetadata/v1/instance/zone | cut -d/ -f4)}
[[ -n "$ZONE" ]] || { echo "can't find the zone; set ZONE=us-central1-a" >&2; exit 1; }
SELF=$(hostname -s)
cd "$(dirname "$0")/.."
ROOT=$(pwd)

# Run a command on a VM (locally when it's this one).
on() {
  local host=$1; shift
  if [[ "$host" == "$SELF" ]]; then bash -c "$*"; else gcloud compute ssh "$host" --zone="$ZONE" --command "$*" --quiet; fi
}

height_on() { on "$1" "tessarq get status 2>/dev/null | grep -o '\"height\": *[0-9]*' | grep -o '[0-9]*$'" 2>/dev/null || true; }

# Wait until the node on $1 answers and its height passes $2.
wait_past() {
  local host=$1 min=$2 h
  for _ in $(seq 1 30); do
    h=$(height_on "$host")
    if [[ -n "$h" && "$h" -gt "$min" ]]; then echo "  $host at height $h"; return 0; fi
    sleep 4
  done
  echo "  $host did not come back past height $min within 2 minutes: check 'sudo journalctl -u tessarq -n 30' there" >&2
  return 1
}

install_on() {
  local host=$1 with_faucet=$2 before
  echo "== $host"
  before=$(height_on "$host"); before=${before:-0}
  if [[ "$host" != "$SELF" ]]; then
    on "$host" 'mkdir -p ~/tessarq/target/release'
    gcloud compute scp --zone="$ZONE" --recurse --quiet deploy "$host":~/tessarq/
    gcloud compute scp --zone="$ZONE" --quiet target/release/tessarq "$host":~/tessarq/target/release/
    [[ "$with_faucet" == yes ]] && gcloud compute scp --zone="$ZONE" --quiet target/release/tessarq-faucet "$host":~/tessarq/target/release/
    [[ -x target/release/tessarq-bridge ]] && gcloud compute scp --zone="$ZONE" --quiet target/release/tessarq-bridge "$host":~/tessarq/target/release/
  fi
  # Copies land in ~/tessarq on other VMs; on this one, use the build directory itself.
  local dir='~/tessarq'
  [[ "$host" == "$SELF" ]] && dir=$ROOT
  on "$host" "sudo $dir/deploy/install.sh $dir/target/release/tessarq && sudo systemctl restart tessarq"
  # A halted chain can't move until enough validators run the new build, so don't wait for it here.
  [[ "${HALTED:-}" == yes ]] || wait_past "$host" "$before"
  if [[ "$with_faucet" == yes ]] && on "$host" 'systemctl is-enabled --quiet tessarq-faucet'; then
    on "$host" "sudo $dir/deploy/faucet/install-faucet.sh $dir/target/release/tessarq-faucet && sudo systemctl restart tessarq-faucet"
  fi
  # The DEX web app, on RPC servers where it has been installed once (deploy/dex/README.md).
  if [[ "$with_faucet" == yes && -f web/dex/pkg/tessarq_wallet_bg.wasm ]] && on "$host" 'test -d /var/www/tessarq-dex'; then
    if [[ "$host" != "$SELF" ]]; then
      on "$host" 'mkdir -p ~/tessarq/web'
      gcloud compute scp --zone="$ZONE" --recurse --quiet web/dex "$host":~/tessarq/web/
    fi
    on "$host" "sudo $dir/deploy/dex/install-dex.sh $dir/web/dex"
  fi
  # Bridge relayers (committee members) run on any VM; upgrade the ones that are set up.
  if on "$host" 'systemctl is-enabled --quiet tessarq-bridge'; then
    on "$host" "sudo $dir/deploy/bridge/install-bridge.sh $dir/target/release/tessarq-bridge && sudo systemctl restart tessarq-bridge"
  fi
}

case "${1:-}" in
  install)
    [[ -x target/release/tessarq ]] || { echo "build first: cargo build --release -p tessarq-node" >&2; exit 1; }
    echo "installing $(target/release/tessarq --version) in zone $ZONE"
    # Validators one at a time, each back in consensus before the next restarts, so at least three
    # of four are always running and the chain never stops.
    for h in $VALIDATORS; do install_on "$h" no; done
    for h in $RPC_NODES; do install_on "$h" yes; done
    echo "done. Next: $0 status, then $0 signal <version> if this release adds a protocol version."
    ;;
  install-halted)
    # The chain has stopped (for example at an upgrade the old build can't run): install everywhere
    # without waiting for blocks in between, then wait for the chain to move again.
    [[ -x target/release/tessarq ]] || { echo "build first: cargo build --release -p tessarq-node" >&2; exit 1; }
    echo "installing $(target/release/tessarq --version) on a halted chain in zone $ZONE"
    export HALTED=yes
    for h in $VALIDATORS; do install_on "$h" no; done
    for h in $RPC_NODES; do install_on "$h" yes; done
    before=0
    for h in $VALIDATORS; do
      h1=$(height_on "$h")
      if [[ -n "$h1" && "$h1" -gt "$before" ]]; then before=$h1; fi
    done
    echo "all installed; waiting for the chain to pass height $before"
    for h in $VALIDATORS $RPC_NODES; do wait_past "$h" "$before"; done
    echo "done. Next: $0 status"
    ;;
  signal)
    version=${2:?usage: $0 signal <version>}
    # Every node must already run a build that implements the version, or it halts at the switch.
    for h in $VALIDATORS $RPC_NODES; do
      sup=$(on "$h" "tessarq get status 2>/dev/null | grep -o '\"supported_protocol_version\": *[0-9]*' | grep -o '[0-9]*$'" 2>/dev/null || true)
      if [[ -z "$sup" || "$sup" -lt "$version" ]]; then
        echo "$h supports protocol version ${sup:-?}, not $version: run $0 install first" >&2
        exit 1
      fi
    done
    # The chain upgrades one version at a time.
    current=$(tessarq get status | grep -o '"protocol_version": *[0-9]*' | grep -o '[0-9]*$' | head -1)
    if [[ "$version" -ne $(( current + 1 )) ]]; then
      echo "the chain runs protocol version $current; it upgrades one version at a time, so signal $(( current + 1 )) first" >&2
      echo "(wait for it to activate: $0 status shows protocol_version = $(( current + 1 )))" >&2
      exit 1
    fi
    now=$(height_on "$SELF")
    lead=$(tessarq get genesis | grep -o '"min_upgrade_lead_blocks": *[0-9]*' | grep -o '[0-9]*$' | head -1)
    at=$(( now + lead + 100 ))
    echo "scheduling protocol version $version at height $at (now $now, minimum lead $lead blocks)"
    for h in $VALIDATORS; do
      echo "== $h"
      # Once >2/3 of validator power has signalled, the chain schedules the upgrade and refuses
      # further signals: the remaining validators have nothing left to do.
      if ! out=$(on "$h" "sudo -u tessarq env TESSARQ_KEY_PASSWORD_FILE=/etc/tessarq/key.password \
        tessarq signal-upgrade --key /etc/tessarq/key.enc.json --version $version --height $at" 2>&1); then
        if [[ "$out" == *"already scheduled"* ]]; then
          echo "quorum already reached: the upgrade is scheduled"
          break
        fi
        echo "$out" >&2
        exit 1
      fi
      echo "$out"
    done
    secs=$(( (at - now) * 4 ))
    echo "signalled. The switch happens at height $at, roughly $(( secs / 60 )) minutes from now."
    echo "Check with: $0 status   (scheduled_upgrade, then protocol_version = $version)"
    ;;
  status)
    for h in $VALIDATORS $RPC_NODES; do
      printf '%-14s ' "$h"
      on "$h" "tessarq get status | grep -E '\"(height|protocol_version|supported_protocol_version|peers)\"' | tr -d ' \n'; echo; \
               tessarq get status | grep -A3 '\"scheduled_upgrade\"' | tr -d ' \n' | grep -v 'null' || true; echo" 2>/dev/null \
        || echo "unreachable"
    done
    ;;
  *)
    sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
    exit 1
    ;;
esac
