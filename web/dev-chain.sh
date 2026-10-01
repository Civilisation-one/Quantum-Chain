#!/usr/bin/env bash
# A local one-validator chain for developing the DEX: upgraded to protocol 5, a one-member bridge
# committee, a test USDC listed and minted, and a TSRQ/USDC pool seeded from the liquidity bucket.
#
#   web/dev-chain.sh [dir]          # default dir: ./devchain; leaves the node running
#
# Then serve web/dex (e.g. `python -m http.server -d web/dex 8000`) and open
# http://127.0.0.1:8000/?rpc=http://127.0.0.1:8650. Import <dir>/user.json (plaintext) to trade.
# Stop the node with `kill $(cat <dir>/node.pid)`.
set -euo pipefail

cd "$(dirname "$0")/.."
Q=${TESSARQ:-target/debug/tessarq}
DIR=${1:-devchain}
RPC=http://127.0.0.1:8650
[[ -x "$Q" || -x "$Q.exe" ]] || { echo "build first: cargo build -p tessarq-node" >&2; exit 1; }

rm -rf "$DIR"
"$Q" testnet --validators 1 --dir "$DIR" >/dev/null
"$Q" run --config "$DIR/node0/config.json" >"$DIR/node.log" 2>&1 &
echo $! >"$DIR/node.pid"

get() { "$Q" get --rpc "$RPC" "$1" 2>/dev/null; }
field() { get "$1" | grep -o "\"$2\": *[0-9]*" | head -1 | grep -o '[0-9]*$'; }
wait_for() { # what, command...
  local what=$1; shift
  for _ in $(seq 1 240); do "$@" >/dev/null 2>&1 && { echo "  $what"; return 0; }; sleep 1; done
  echo "timed out: $what (see $DIR/node.log)" >&2; exit 1
}
at_version() { [[ "$(field status protocol_version)" == "$1" ]]; }
V="$DIR/node0/key.json"

wait_for "node up" get status
for v in 2 3 4 5; do
  h=$(( $(field status height) + 25 ))
  "$Q" signal-upgrade --rpc "$RPC" --key "$V" --version "$v" --height "$h" >/dev/null
  wait_for "protocol $v active" at_version "$v"
done

member=$("$Q" keygen --out "$DIR/member.json")
user=$("$Q" keygen --out "$DIR/user.json")
for who in "$member" "$user"; do
  "$Q" transfer --rpc "$RPC" --key "$DIR/faucet.json" --to "$who" --amount 1000000000000 >/dev/null
  wait_for "funded $who" bash -c "'$Q' get --rpc $RPC account/$who | grep -q '\"balance\": *[1-9]'"
done

vote() { # name json
  printf '%s' "$2" >"$DIR/$1.json"
  "$Q" vote-bridge --rpc "$RPC" --key "$V" --proposal "$DIR/$1.json" >/dev/null
}
pk=$(grep -o '"public_key": *"[0-9a-f]*"' "$DIR/member.json" | grep -o '[0-9a-f]\{64,\}')
vote committee "{\"nonce\":0,\"action\":{\"type\":\"set_committee\",\"committee\":{\"members\":[\"$pk\"],\"eth_signers\":[\"0x$(printf '41%.0s' {1..20})\"],\"threshold\":1,\"eth_chain_id\":84532,\"vault\":\"0x$(printf 'aa%.0s' {1..20})\"}}}"
wait_for "committee named" bash -c "'$Q' get --rpc $RPC bridge | grep -q threshold"
vote usdc "{\"nonce\":0,\"action\":{\"type\":\"list_asset\",\"symbol\":\"USDC\",\"decimals\":6,\"origin_token\":\"0x036cbd53842c5426634e7929541ec2318f3dcf7e\",\"supply_cap\":1000000000000000,\"daily_limit\":1000000000000}}"
wait_for "USDC listed" bash -c "'$Q' get --rpc $RPC assets | grep -q USDC"
usdc=$(get assets | grep -o '"id": *"[0-9a-f]*"' | head -1 | grep -o '[0-9a-f]\{64\}')

"$Q" confirm-deposit --rpc "$RPC" --key "$DIR/member.json" --asset "$usdc" --deposit-id 0 --to "$user" --amount 200000000000 >/dev/null
wait_for "200,000 test USDC minted to the user" bash -c "'$Q' get --rpc $RPC asset/$usdc/balance/$user | grep -q '\"amount\": *200000000000'"
BUCKET_ADDRESS=$(get status | grep -o '"liquidity_bucket": *"[0-9a-f]*"' | grep -o '[0-9a-f]\{64\}')
"$Q" asset-transfer --rpc "$RPC" --key "$DIR/user.json" --asset "$usdc" --to "$BUCKET_ADDRESS" --amount 100000000000 >/dev/null
wait_for "100,000 USDC in the liquidity bucket" bash -c "'$Q' get --rpc $RPC asset/$usdc/balance/$BUCKET_ADDRESS | grep -q '\"amount\": *100000000000'"
vote seed "{\"nonce\":0,\"action\":{\"type\":\"seed_pool\",\"asset\":\"$usdc\",\"tsrq\":1000000000000000,\"asset_amount\":100000000000,\"max_asset_reserve\":1000000000000}}"
wait_for "pool seeded: 1,000,000 TSRQ : 100,000 USDC" bash -c "'$Q' get --rpc $RPC pool/$usdc | grep -q asset_reserve"

echo
echo "ready: $RPC, protocol 5, USDC $usdc"
echo "user key (plaintext, import it in the DEX): $DIR/user.json"
