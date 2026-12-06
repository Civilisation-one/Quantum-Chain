#!/usr/bin/env bash
# Start the 4-validator Phase 1 testnet generated in ./phase1-sn2 (loopback only).
set -euo pipefail
cd "$(dirname "$0")/phase1-sn2"
for i in 0 1 2 3; do
  (cd "node$i" && setsid nohup ../../target/release/civ1 run --config config.json > node.log 2>&1 < /dev/null &)
done
