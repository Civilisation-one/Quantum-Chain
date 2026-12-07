#!/usr/bin/env bash
# A full launch, rehearsed on one machine.
#
#   deploy/rehearsal.sh [dir]        # default dir: ./rehearsal (deleted and recreated)
#
# It follows the multi-machine procedure of deploy/README.md step for step, with each "machine" a
# directory and each "operator" holding only its own files. In the order a real launch goes:
#
#   1. Each of four operators makes an encrypted validator key and exports its public half.
#   2. The coordinator builds the genesis from the public halves alone. Every operator checks
#      the genesis hash against the one the coordinator announced.
#   3. The validators start. The chain finalises, with every validator signing.
#   4. The validators schedule the protocol upgrades, one version at a time, up to the version
#      this build implements.
#   5. A device enrols through its operator without its key leaving it, heartbeats and
#      contributes. Three validators attest. The receipt and the node record are verified from the
#      genesis file alone, as a light client would.
#   6. The validators name a bridge committee and list a test asset. The committee confirms a
#      deposit. The validators seed a pool from the liquidity bucket. A user trades.
#   7. One validator is stopped: the chain goes on. It is started again and catches up.
#   8. If Foundry is installed, the contracts are deployed to a local EVM chain with the deploy
#      scripts, and read back.
#
# Exit status 0 means every step passed. Nothing is left running. On failure the last lines of
# every node's log are printed, and the directory is kept.
#
# Environment: CIV1 (the `civ1` binary; default target/release/civ1, else target/debug/civ1),
# BASE_P2P (default 27650), BASE_RPC (default 8850), CHAIN_ID (default civ1-rehearsal).
# Consensus timeouts are the short ones of `civ1 testnet`, so that the upgrades take minutes, not
# an hour; deploy/config.example.json has the ones for a real network.
set -euo pipefail

cd "$(dirname "$0")/.."
REPO=$PWD
Q=${CIV1:-}
if [[ -z "$Q" ]]; then
  for c in "${CARGO_TARGET_DIR:-target}/release/civ1" "${CARGO_TARGET_DIR:-target}/debug/civ1"; do
    [[ -x "$c" ]] && { Q=$c; break; }
  done
fi
[[ -n "$Q" && -x "$Q" ]] || { echo "no civ1 binary: build one (cargo build --release -p civ1-node --bins) or set CIV1" >&2; exit 1; }
Q=$(cd "$(dirname "$Q")" && pwd)/$(basename "$Q")
DIR=${1:-rehearsal}
BASE_P2P=${BASE_P2P:-27650}
BASE_RPC=${BASE_RPC:-8850}
CHAIN_ID=${CHAIN_ID:-civ1-rehearsal}
N=4
LEAD=20          # blocks between scheduling an upgrade and its activation (min_upgrade_lead_blocks)

rm -rf "$DIR"
mkdir -p "$DIR"
DIR=$(cd "$DIR" && pwd)
PIDS=()
STEP=0

rpc() { echo "http://127.0.0.1:$((BASE_RPC + $1))"; }
get() { "$Q" get --rpc "$(rpc "${NODE:-1}")" "$1" 2>/dev/null; }
# A number or a quoted string field from a JSON reply, without needing jq.
field() { get "$1" | grep -o "\"$2\": *\(\"[^\"]*\"\|[0-9]*\)" | head -1 | sed 's/^[^:]*: *//; s/"//g'; }
height() { NODE=$1 field status height; }
step() { STEP=$((STEP + 1)); echo; echo "== $STEP. $1"; }
ok() { echo "   ok  $1"; }

cleanup() {
  local status=$?
  for p in "${PIDS[@]:-}"; do if [[ -n "$p" ]]; then kill "$p" 2>/dev/null || true; fi; done
  wait 2>/dev/null || true
  if [[ $status -ne 0 ]]; then
    echo; echo "REHEARSAL FAILED at step $STEP. Last lines of each log:" >&2
    for f in "$DIR"/validator-*/node.log "$DIR"/anvil.log; do
      [[ -f "$f" ]] && { echo "--- $f" >&2; tail -4 "$f" | sed 's/\x1b\[[0-9;]*m//g' >&2; }
    done
    echo "kept: $DIR" >&2
  fi
  exit $status
}
trap cleanup EXIT

wait_for() { # what, seconds, command...
  local what=$1 secs=$2; shift 2
  for _ in $(seq 1 "$secs"); do
    if "$@" >/dev/null 2>&1; then ok "$what"; return 0; fi
    sleep 1
  done
  echo "   timed out after ${secs}s: $what" >&2
  return 1
}
# Run a civ1 command as validator $1, with that operator's own key and password.
as_validator() { local i=$1; shift; CIV1_KEY_PASSWORD_FILE="$DIR/validator-$i/key.password" "$Q" "$@" --rpc "$(rpc "$i")" --key "$DIR/validator-$i/key.enc.json"; }
start_node() { ( cd "$DIR/validator-$1" && exec "$Q" run --config config.json >>node.log 2>&1 ) & PIDS[$1]=$!; }

echo "launch rehearsal: $("$Q" --version), chain $CHAIN_ID, $N validators, in $DIR"

# ---------------------------------------------------------------------------------------------
step "Each operator makes an encrypted validator key and exports its public half"
ADDR=()
for i in $(seq 1 $N); do
  d="$DIR/validator-$i"; mkdir -p "$d"
  ( umask 077; head -c 32 /dev/urandom | base64 >"$d/key.password" )
  ADDR[i]=$(CIV1_KEY_PASSWORD_FILE="$d/key.password" "$Q" keygen --encrypt --out "$d/key.enc.json")
  "$Q" export-pubkey --key "$d/key.enc.json" --out "$d/validator-$i.pub.json" >/dev/null
  grep -q '"seed"' "$d/key.enc.json" "$d/validator-$i.pub.json" && { echo "a plaintext seed was written" >&2; exit 1; }
done
ok "$N keys, encrypted at rest; only the public halves leave each machine"

# ---------------------------------------------------------------------------------------------
step "The coordinator builds the genesis from the public halves"
C="$DIR/coordinator"; mkdir -p "$C"
FAUCET=$("$Q" keygen --out "$C/faucet.json")
args=(genesis --chain-id "$CHAIN_ID" --generate-recipients "$C/recipients" --faucet "$C/faucet.json" --min-upgrade-lead-blocks "$LEAD" --out "$C/genesis.json")
for i in $(seq 1 $N); do cp "$DIR/validator-$i/validator-$i.pub.json" "$C/"; args+=(--validator "validator-$i=$C/validator-$i.pub.json"); done
"$Q" "${args[@]}" >"$C/genesis.out"
GENESIS_HASH=$(grep -o 'genesis hash [0-9a-f]\{64\}' "$C/genesis.out" | awk '{print $3}')
[[ -n "$GENESIS_HASH" ]] || { cat "$C/genesis.out" >&2; exit 1; }
grep -q "faucet $FAUCET" "$C/genesis.out" || { echo "the faucet in the genesis is not the coordinator's faucet key" >&2; exit 1; }
ok "genesis hash $GENESIS_HASH"

# ---------------------------------------------------------------------------------------------
step "Each operator installs the genesis and its config, and starts its node"
for i in $(seq 1 $N); do
  d="$DIR/validator-$i"; cp "$C/genesis.json" "$d/genesis.json"
  peers=""
  for j in $(seq 1 $N); do [[ $j -ne $i ]] && peers+="\"${ADDR[$j]}@127.0.0.1:$((BASE_P2P + j))\","; done
  cat >"$d/config.json" <<EOF
{
  "name": "validator-$i",
  "key_file": "key.enc.json",
  "key_password_file": "key.password",
  "genesis_file": "genesis.json",
  "data_dir": "data",
  "p2p_listen": "127.0.0.1:$((BASE_P2P + i))",
  "rpc_listen": "127.0.0.1:$((BASE_RPC + i))",
  "peers": [${peers%,}],
  "peer_policy": "validators_only",
  "timeouts": { "propose_ms": 2000, "prevote_ms": 500, "precommit_ms": 500, "round_delta_ms": 500, "commit_ms": 500 }
}
EOF
  start_node "$i"
done
all_past() { for i in $(seq 1 $N); do [[ $(height "$i") -ge $1 ]] || return 1; done; }
wait_for "all $N validators past height 3" 90 all_past 3
for i in $(seq 1 $N); do
  [[ $(NODE=$i field status genesis_hash) == "$GENESIS_HASH" ]] || { echo "validator-$i is on another genesis" >&2; exit 1; }
  [[ $(NODE=$i field status validator) == "${ADDR[$i]}" ]] || { echo "validator-$i did not unlock its key" >&2; exit 1; }
done
ok "every operator sees the announced genesis hash and its own validator address"
if command -v curl >/dev/null; then
  # A block is final at three signatures of four, so one certificate need not hold all four:
  # what shows every validator is alive is that each has signed some recent block.
  all_signing() { [[ $(curl -fsS "$(rpc 1)/metrics" | grep -c '^civ1_validator_last_signed_height{.*} [1-9]') -eq $N ]]; }
  wait_for "all $N validators are signing (from /metrics)" 30 all_signing
fi

# ---------------------------------------------------------------------------------------------
step "The validators schedule the protocol upgrades, one version at a time"
SUPPORTED=$(field status supported_protocol_version)
at_version() { [[ $(field status protocol_version) == "$1" ]]; }
for v in $(seq 2 "$SUPPORTED"); do
  h=$(( $(height 1) + LEAD + 5 ))
  for i in 1 2 3; do as_validator "$i" signal-upgrade --version "$v" --height "$h" >/dev/null; done   # more than 2/3 of the power
  wait_for "protocol $v active (scheduled for height $h by three validators)" 120 at_version "$v"
done
[[ "$SUPPORTED" -ge 2 ]] || ok "this build implements protocol 1 only: nothing to schedule"

# ---------------------------------------------------------------------------------------------
step "A device enrols through its operator, heartbeats and contributes; validators attest"
U="$DIR/users"; mkdir -p "$U"
OPERATOR=$("$Q" keygen --out "$U/operator.json")
"$Q" transfer --rpc "$(rpc 1)" --key "$C/faucet.json" --to "$OPERATOR" --amount 100000000000 >/dev/null
funded() { [[ "$(field "account/$1" balance)" -gt 0 ]]; }
wait_for "the operator's account is funded from the faucet" 30 funded "$OPERATOR"
DEVICE=$("$Q" keygen --out "$U/device.json")          # on the device; this key never leaves it
"$Q" enroll-request --node-key "$U/device.json" --operator "$OPERATOR" --chain-id "$CHAIN_ID" \
  --resource sensor --capability field-array --class member --simulated --out "$U/enrol-request.json" >/dev/null
grep -q '"seed"' "$U/enrol-request.json" && { echo "the enrolment request carries the device's secret" >&2; exit 1; }
"$Q" enroll-submit --rpc "$(rpc 1)" --key "$U/operator.json" --request "$U/enrol-request.json" >/dev/null
node_status() { [[ "$(field "node/$DEVICE" status)" == "$1" ]]; }
wait_for "the node is enrolled: pending until it is heard from" 30 node_status pending
"$Q" heartbeat --rpc "$(rpc 1)" --key "$U/operator.json" --node-key "$U/device.json" --lease-ms 600000 >/dev/null
wait_for "a heartbeat makes it active" 30 node_status active
head -c 2048 /dev/urandom >"$U/evidence.bin"
EVENT=$("$Q" contribute --rpc "$(rpc 2)" --key "$U/operator.json" --node-key "$U/device.json" --quantity 4 --unit sample-batch --evidence-file "$U/evidence.bin" | grep -o 'event_id [0-9a-f]\{64\}' | awk '{print $2}')
contribution() { [[ "$(field "contribution/$EVENT" status)" == "$1" ]]; }
wait_for "the contribution is quarantined, not accepted, until validators attest" 30 contribution quarantined
for i in 1 2 3; do as_validator "$i" attest --event "$EVENT" --verdict accept --label reproduced_result >/dev/null; done
wait_for "three validators attested: accepted" 30 contribution accepted
"$Q" verify-receipt --rpc "$(rpc 4)" --genesis "$C/genesis.json" --event "$EVENT" | grep -q "receipt VALID" && ok "the receipt verifies from the genesis file alone"
"$Q" verify-node --rpc "$(rpc 4)" --genesis "$C/genesis.json" --node "$DEVICE" | grep -q "node record VALID" && ok "so does the node record"

# ---------------------------------------------------------------------------------------------
step "Bridge committee, a listed asset, a seeded pool and a trade"
if [[ "$SUPPORTED" -lt 5 ]]; then
  ok "skipped: needs protocol 5, this build implements $SUPPORTED"
else
  vote() { # name, json: three validators vote for the same proposal
    printf '%s' "$2" >"$C/$1.json"
    for i in 1 2 3; do as_validator "$i" vote-bridge --proposal "$C/$1.json" >/dev/null; done
  }
  USER_ADDR=$("$Q" keygen --out "$U/user.json")
  members=""; signers=""; MEMBER=()
  for m in 1 2 3; do
    MEMBER[m]=$("$Q" keygen --out "$U/member-$m.json")
    members+="\"$(grep -o '"public_key": *"[0-9a-f]*"' "$U/member-$m.json" | grep -o '[0-9a-f]\{64,\}')\","
    signers+="\"0x$(printf "4$m%.0s" {1..20})\","
  done
  for who in "$USER_ADDR" "${MEMBER[1]}" "${MEMBER[2]}" "${MEMBER[3]}"; do
    "$Q" transfer --rpc "$(rpc 1)" --key "$C/faucet.json" --to "$who" --amount 1000000000000 >/dev/null
    wait_for "funded ${who:0:12}…" 30 funded "$who"
  done
  vote committee "{\"nonce\":0,\"action\":{\"type\":\"set_committee\",\"committee\":{\"members\":[${members%,}],\"eth_signers\":[${signers%,}],\"threshold\":2,\"eth_chain_id\":84532,\"vault\":\"0x$(printf 'aa%.0s' {1..20})\"}}}"
  has() { get "$1" | grep -q "$2"; }
  wait_for "the validators named a 2-of-3 bridge committee" 30 has bridge threshold
  vote usdc "{\"nonce\":0,\"action\":{\"type\":\"list_asset\",\"symbol\":\"USDC\",\"decimals\":6,\"origin_token\":\"0x036cbd53842c5426634e7929541ec2318f3dcf7e\",\"supply_cap\":1000000000000000,\"daily_limit\":1000000000000}}"
  wait_for "the validators listed a test USDC" 30 has assets USDC
  USDC=$(get assets | grep -o '"id": *"[0-9a-f]*"' | head -1 | grep -o '[0-9a-f]\{64\}')
  asset_balance() { [[ "$(field "asset/$USDC/balance/$1" amount)" == "$2" ]]; }
  "$Q" confirm-deposit --rpc "$(rpc 1)" --key "$U/member-1.json" --asset "$USDC" --deposit-id 0 --to "$USER_ADDR" --amount 200000000000 >/dev/null
  sleep 3
  asset_balance "$USER_ADDR" 200000000000 && { echo "one committee member alone minted a deposit" >&2; exit 1; }
  ok "one member's confirmation mints nothing"
  "$Q" confirm-deposit --rpc "$(rpc 1)" --key "$U/member-2.json" --asset "$USDC" --deposit-id 0 --to "$USER_ADDR" --amount 200000000000 >/dev/null
  wait_for "the second confirmation mints 200,000 test USDC to the user" 30 asset_balance "$USER_ADDR" 200000000000
  BUCKET=$(get status | grep -o '"liquidity_bucket": *"[0-9a-f]*"' | grep -o '[0-9a-f]\{64\}')
  "$Q" asset-transfer --rpc "$(rpc 1)" --key "$U/user.json" --asset "$USDC" --to "$BUCKET" --amount 100000000000 >/dev/null
  wait_for "100,000 USDC sent to the liquidity bucket" 30 asset_balance "$BUCKET" 100000000000
  vote seed "{\"nonce\":0,\"action\":{\"type\":\"seed_pool\",\"asset\":\"$USDC\",\"civ1\":1000000000000000,\"asset_amount\":100000000000,\"max_asset_reserve\":1000000000000}}"
  wait_for "the validators seeded the pool: 1,000,000 CIV1 to 100,000 USDC" 30 has "pool/$USDC" asset_reserve
  before=$(field "asset/$USDC/balance/$USER_ADDR" amount)
  "$Q" route-swap --rpc "$(rpc 3)" --key "$U/user.json" --input civ1 --output "$USDC" --amount-in 100000000000 >/dev/null
  bought() { [[ "$(field "asset/$USDC/balance/$USER_ADDR" amount)" -gt "$before" ]]; }
  wait_for "the user sold 100 CIV1 for USDC through the router" 30 bought
fi

# ---------------------------------------------------------------------------------------------
step "One validator stops: the chain goes on. It starts again and catches up"
kill "${PIDS[4]}"; wait "${PIDS[4]}" 2>/dev/null || true; PIDS[4]=""
h=$(height 1)
advanced() { [[ $(height 1) -ge $((h + 5)) ]]; }
wait_for "three of four validators keep finalising" 60 advanced
start_node 4
caught_up() { local a b; a=$(height 4); b=$(height 1); [[ $a -gt $h && $((b - a)) -le 2 ]]; }
wait_for "validator-4 verified its log, synced and is level with the others" 90 caught_up
H=$(( $(height 1) - 2 ))
ref=$(NODE=1 get "block/$H" | grep -o '"block_hash": *"[0-9a-f]*"' | head -1)
for i in 2 3 4; do
  [[ "$(NODE=$i get "block/$H" | grep -o '"block_hash": *"[0-9a-f]*"' | head -1)" == "$ref" && -n "$ref" ]] || { echo "validator-$i disagrees at height $H" >&2; exit 1; }
done
ok "all four hold the same block at height $H"

# ---------------------------------------------------------------------------------------------
step "The contracts, deployed with the deploy scripts to a local EVM chain"
if command -v anvil >/dev/null && command -v forge >/dev/null && command -v cast >/dev/null && [[ -d "$REPO/contracts/lib/forge-std/src" ]]; then
  EPORT=$((BASE_RPC + 40)); ERPC="http://127.0.0.1:$EPORT"
  anvil --port "$EPORT" --silent >"$DIR/anvil.log" 2>&1 & PIDS[9]=$!
  wait_for "a local EVM chain is up" 30 cast block-number --rpc-url "$ERPC"
  # The local chain's own unlocked test accounts: no key is written here or needed.
  read -r -a ACC <<<"$(cast rpc eth_accounts --rpc-url "$ERPC" | tr -d '[]"' | tr ',' ' ')"
  deploy() { ( cd "$REPO/contracts" && forge script "script/$1" --rpc-url "$ERPC" --broadcast --unlocked --sender "${ACC[0]}" 2>&1 ); }
  logged() { grep -o "$1 0x[0-9a-fA-F]\{40\}" <<<"$2" | tail -1 | awk '{print $NF}'; }
  reads() { [[ "$(cast call "$1" "$2" --rpc-url "$ERPC" | tr -d '"' | awk '{print $1}')" == "$3" ]] || { echo "$2 on $1 is not $3" >&2; exit 1; }; }

  out=$(ADMIN=${ACC[0]} REWARDS_POOL=${ACC[1]} deploy Deploy.s.sol) || { echo "$out" >&2; exit 1; }
  D10=$(logged "MessageCommitmentRegistry" "$out"); WCIV1=$(logged "wCIV1" "$out"); STAKE=$(logged "QuantumJobStake" "$out")
  [[ -n "$D10" && -n "$WCIV1" && -n "$STAKE" ]] || { echo "$out" >&2; exit 1; }
  reads "$WCIV1" "symbol()(string)" wCIV1
  reads "$WCIV1" "totalSupply()(uint256)" 0
  reads "$STAKE" "minStake()(uint256)" 900000
  ok "Deploy.s.sol: D10 registry, wCIV1 and QuantumJobStake deployed and read back"

  # The vault holds a real token on a real network (USDC on Base); here wCIV1 stands in for it.
  out=$(USDC=$WCIV1 SIGNERS="${ACC[1]},${ACC[2]},${ACC[3]}" THRESHOLD=2 deploy DeployVault.s.sol) || { echo "$out" >&2; exit 1; }
  VAULT=$(logged "Civ1Vault" "$out")
  [[ -n "$VAULT" ]] || { echo "$out" >&2; exit 1; }
  reads "$VAULT" "threshold()(uint256)" 2
  reads "$VAULT" "paused()(bool)" false
  ok "DeployVault.s.sol: Civ1Vault deployed with a 2-of-3 signer set and read back"
  kill "${PIDS[9]}" 2>/dev/null || true; PIDS[9]=""
else
  ok "skipped: needs anvil, forge and cast on PATH, and the contracts' submodules"
fi

echo
echo "REHEARSAL PASSED: $STEP steps, chain $CHAIN_ID at height $(height 1), protocol $(field status protocol_version)."
echo "Everything it made is in $DIR."
