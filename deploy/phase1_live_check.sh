#!/usr/bin/env bash
# Phase 1 live verification on a fresh local 4-validator testnet (loopback only).
# Stage 1A (SN2, Linux hwmon) always runs; Stage 1B (SN0 Termux over SSH) runs only if SN0 answers.
# Usage: deploy/phase1_live_check.sh [sn0-ssh-alias]   (default alias: sn0-wifi)
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SN0="${1:-sn0-wifi}"
B="$ROOT/target/release/civ1"
D="$ROOT/phase1-sn2"
RPC=http://127.0.0.1:8650
pass=0; fail=0
ok()   { echo "[OK]   $1"; pass=$((pass+1)); }
bad()  { echo "[FAIL] $1"; fail=$((fail+1)); }
check(){ if eval "$2" >/dev/null 2>&1; then ok "$1"; else bad "$1"; fi; }

pgrep -x civ1 | xargs -r kill; sleep 2
rm -rf "$D"
"$B" testnet --validators 4 --dir "$D" --chain-id civ1-phase1-sn2 --base-p2p 26650 --base-rpc 8650 >/dev/null
"$ROOT/phase1-start.sh"; sleep 10
cd "$D" || exit 1
B=../target/release/civ1; K=faucet.json

h0=$(curl -s $RPC/status | python3 -c "import sys,json;print(json.load(sys.stdin)['height'])")
sleep 4
h1=$(curl -s $RPC/status | python3 -c "import sys,json;print(json.load(sys.stdin)['height'])")
check "BFT finality advancing ($h0 -> $h1)" "[ $h1 -gt $h0 ]"
check "/explorer serves" "curl -sf $RPC/explorer"
check "/immune/status version 8.0.3-sovereign" "curl -s $RPC/immune/status | grep -q 8.0.3-sovereign"

tx() { "$@" 2>&1; sleep 3; }
$B keygen --out sn2-node.key.json >/dev/null
tx $B register-entity --key $K --kind human >/dev/null
N2=$($B enroll --key $K --node-key sn2-node.key.json --resource sensor --capability linux-hwmon --class member --simulated 2>&1 | awk '/node_id/{print $2}'); sleep 3
R2=$($B approve-sensor --key $K --node-id "$N2" --device-id bis3946-pc --device-platform linux-hwmon --sensors Thermal 2>&1 | awk '/gate_receipt/{print $2}'); sleep 3
check "SN2 node enrolled + sensor approved via ConsentGate" "[ -n '$N2' ] && [ -n '$R2' ]"

python3 ../deploy/ligi_device_bridge.py --device-id bis3946-pc --gate-receipt "$R2" --out ligi_sn2.json
check "SN2 LIGI telemetry from device bridge" "[ -s ligi_sn2.json ]"
tx $B submit-ligi --key $K --node-key sn2-node.key.json --telemetry-file ligi_sn2.json --gate-receipt "$R2" >/dev/null
LID=$(curl -s $RPC/ligi | python3 -c "import sys,json;r=json.load(sys.stdin);print(r[-1]['id'] if r and r[-1]['physics_valid'] else '')")
check "SN2 LIGI record on chain, physics_valid" "[ -n '$LID' ]"

python3 ../deploy/bigi_device_bridge.py --gate-receipt "$R2" --device-id bis3946-pc --out bigi_sn2.json
tx $B submit-bigi --key $K --node-key sn2-node.key.json --telemetry-file bigi_sn2.json --gate-receipt "$R2" --ligi-record "$LID" >/dev/null
check "BiGi record + M13 hybrid on chain" "curl -s $RPC/immune/status | python3 -c \"import sys,json;d=json.load(sys.stdin);sys.exit(0 if d['bigi_records']>=1 and d['m13_hybrids']>=1 else 1)\""

printf 'Phase 1 Stage 1A genesis anchor: Civilisation One Quantum-Chain live on SN2 (4 validators, ML-DSA-65 BFT).\n' > knowledge1.md
KID=$($B record-knowledge --key $K --domain infrastructure --title "Phase 1 Stage 1A genesis anchor" --content-file knowledge1.md --gate-receipt "$R2" 2>&1 | awk '/record_id/{print $2}'); sleep 3
check "Knowledge Ledger record anchored" "curl -sf $RPC/knowledge/$KID"

$B kem-keygen --out kem.json >/dev/null
$B seal-evidence --recipient kem.json --aad civ1/bigi/sn2 --in bigi_sn2.json --out sealed.json >/dev/null
$B open-evidence --kem-key kem.json --aad civ1/bigi/sn2 --in sealed.json --out opened.json >/dev/null
check "ML-KEM-768 vault round-trip byte-exact" "cmp bigi_sn2.json opened.json"
check "Vault rejects wrong AAD" "! $B open-evidence --kem-key kem.json --aad wrong --in sealed.json --out /dev/null"
check "verify-node light-client proof" "$B verify-node --genesis genesis.json --node $N2 | grep -q VALID"
check "HSM SignedTimeline (hsm-test)" "$B hsm-test | grep -q timeline_len"

if ssh -o BatchMode=yes -o ConnectTimeout=5 "$SN0" true 2>/dev/null; then
  $B keygen --out sn0-node.key.json >/dev/null
  N0=$($B enroll --key $K --node-key sn0-node.key.json --resource sensor --capability termux-sensor --class member --simulated 2>&1 | awk '/node_id/{print $2}'); sleep 3
  R0=$($B approve-sensor --key $K --node-id "$N0" --device-id sn0-s25-ultra --device-platform android-termux 2>&1 | awk '/gate_receipt/{print $2}'); sleep 3
  if ssh "$SN0" "python3 ~/nun_mesh/ligi_device_bridge.py --device-id sn0-s25-ultra --gate-receipt $R0" > ligi_sn0.json 2>sn0.err; then
    tx $B submit-ligi --key $K --node-key sn0-node.key.json --telemetry-file ligi_sn0.json --gate-receipt "$R0" >/dev/null
    ok "SN0 real Termux sensor LIGI submitted"
  else
    bad "SN0 sensor read rejected: $(head -c 120 sn0.err)"
  fi
else
  echo "[SKIP] SN0 unreachable over SSH (Stage 1B not run)"
fi
echo "passed=$pass failed=$fail"
[ "$fail" -eq 0 ]
