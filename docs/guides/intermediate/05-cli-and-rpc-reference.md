# 5. CLI and RPC reference

**Level:** intermediate · A lookup page. `$Q <command> --help` always shows the current flags.

## CLI

One binary, `civ1`, does everything. Commands that **send a transaction** share these flags:

| Flag | Default | Meaning |
|---|---|---|
| `--rpc` | `http://127.0.0.1:8650` | Node to talk to |
| `--key` | (required) | Key file of the **sender**, who signs the transaction and pays the fee |
| `--fee` | `10` | Fee in base units. It must be at least the chain's `min_fee`. |

The CLI looks up the chain ID and your current nonce from the node, so you never set them by hand.

### Setup and running

| Command | What it does |
|---|---|
| `civ1 keygen --out FILE [--encrypt]` | Creates a new ML-DSA-65 key file and prints its address. `--encrypt` stores it encrypted (password from `CIV1_KEY_PASSWORD_FILE` or `CIV1_KEY_PASSWORD`) |
| `civ1 key-encrypt --key PLAIN --out ENCRYPTED` | Encrypts an existing plaintext key file (then securely delete the original) |
| `civ1 export-pubkey --key FILE --out PUB` | Writes only the address and public key, for the genesis coordinator. The address is derived from the public key |
| `civ1 key-upgrade --key FILE` | Corrects a key file written before addresses changed (2026-11-29), so it names the address its key has now. The key is unchanged and no password is needed. Every other command refuses such a file until this is done |
| `civ1 genesis --chain-id ID --validator NAME=PUB... (--economics FILE \| --generate-recipients DIR) [--unverified-recipients] [--faucet PUB-OR-ADDR] [--min-upgrade-lead-blocks 3600] --out FILE` | Builds a multi-machine genesis (the canonical 1B CIV1 allocation) from validators' public keys; prints the genesis hash to verify |
| `civ1 testnet --dir DIR [--validators 4] [--chain-id civ1-local] [--base-p2p 26650] [--base-rpc 8650] [--min-upgrade-lead-blocks 20] [--economics FILE] [--unverified-recipients]` (fee recipients; omit to generate local keys) | Writes genesis, validator keys, configs and a faucet key for a local network |
| `civ1 run --config FILE` | Runs a node (see [guide 8](../advanced/08-running-a-validator-network.md)) |
| `civ1 get [--rpc URL] PATH` | Calls `GET` on any RPC path and pretty-prints the JSON, e.g. `civ1 get block/3` |

### Transactions

| Command | Sender | Extra flags |
|---|---|---|
| `transfer` | anyone | `--to ADDRESS --amount N` |
| `enroll` | the operator | `--node-key FILE --resource CLASS --capability TEXT --class centre\|country\|member\|observer [--simulated]`. Prints `node_id`. |
| `heartbeat` | anyone (relays) | `--node-key FILE [--lease-ms 60000] [--health healthy\|degraded]` |
| `contribute` | anyone (relays) | `--node-key FILE --quantity N --unit TEXT --evidence-file FILE [--observation-file JSON] [--duration-ms 1000]`. Prints `event_id`. |
| `attest` | a validator | `--event ID --verdict accept\|reject --label LABEL` |
| `enroll-submit` | the operator | `--request FILE`: submits a device's signed enrollment request (from `civ1 enroll-request --node-key FILE --operator ADDRESS --chain-id ID --resource CLASS --capability TEXT --class CLASS [--simulated] --out FILE`, run on the device) |
| `revoke` | the enrolling operator | `--node NODE_ID` |
| `signal-upgrade` | a validator | `--version N --height H` to support scheduling that upgrade, or `--cancel` to support cancelling the scheduled one. Takes effect at >2/3 of validator power. |
| `experiment` | anyone | `--record-file JSON` (a ThinLine `ExperimentRecord`) |

### Verification

| Command | What it does |
|---|---|
| `civ1 verify-receipt [--rpc URL] --genesis FILE --event ID` | Fetches a receipt proof and checks it against the local genesis file only |
| `civ1 verify-node [--rpc URL] --genesis FILE --node NODE_ID` | Fetches a node-record proof and checks it against the local genesis file only |

### Allowed values

| Kind | Values |
|---|---|
| Resource class | `compute`, `storage`, `network`, `sensor`, `research` |
| Health | `healthy`, `degraded` |
| Verdict | `accept`, `reject` |
| Evidence label, strongest → weakest | `empirically_supported`, `reproduced_result`, `verified_implementation`, `preliminary`, `hypothetical`, `speculative`, `symbolic`, `rejected` |

The `accept` verdict needs `preliminary` or stronger. `reject` must use `rejected`. A
self-submitted experiment record can claim `preliminary` at most.

### Example `experiment` record file

Each field is a 32-byte SHA3 hex commitment to one component of the ThinLine record
`E = (H, M, D, C, P, R, Σ, Π)`. Only the hashes go on-chain.

```json
{
  "hypothesis":  "<64 hex>", "model":       "<64 hex>", "data":        "<64 hex>",
  "constraints": "<64 hex>", "procedure":   "<64 hex>", "result":      "<64 hex>",
  "uncertainty": "<64 hex>", "provenance":  "<64 hex>",
  "source_commit": "7096c22",
  "claimed_label": "preliminary"
}
```

## RPC

The RPC is plain JSON over HTTP, on each node's `rpc_listen` address. Hashes, addresses, keys and
signatures are lowercase hex strings.

| Method and path | Returns |
|---|---|
| `GET /status` | Chain ID, genesis hash, height, last block hash and time, state root, peers, mempool size, total supply, burned, supply floor, rewards-pool and insurance-fund balances, node and contribution counts, consensus round state, `protocol_version`, `supported_protocol_version` (this binary), `scheduled_upgrade`, `upgrade_signals`, `propagation` (compact-proposal counters) |
| `GET /metrics` | The node's health in the Prometheus text format: height, time of the last block, consensus round, peers, when each validator last signed, protocol and upgrade versions, DePIN node and contribution counts. For monitoring, not for clients ([deploy/monitoring](../../../deploy/monitoring/README.md)) |
| `GET /block/{height}` | The finalised block and its commit certificate |
| `GET /account/{address}` | `{balance, nonce}`. An unknown address returns zeros, not an error. |
| `GET /node/{id}` | The node's public audit view: class, simulated flag, resource, capability, `status` (evaluated at the last finalised block, `status_as_of_height` / `status_as_of_ms`), lease, heartbeat sequence and receipt. No operator account or public key. |
| `GET /node/{id}/proof` | A light-client `NodeProof`: header, certificate, the full node record and Merkle proof |
| `GET /contribution/{event_id}` | The contribution: event, status, assessment, attestations, final label, reward |
| `GET /receipt/{event_id}` | A light-client `ReceiptProof`: header, certificate, record and Merkle proof |
| `GET /experiment/{id}` | An anchored ThinLine experiment record |
| `GET /validators` | The current validator set and voting power |
| `GET /genesis` | The genesis document |
| `GET /blocks?limit=N` | Summaries of the latest N finalised blocks (default 20, max 100), newest first |
| `GET /explorer` | A read-only web explorer (HTML) built on the endpoints above |
| `POST /tx` | Submits a signed transaction (JSON `SignedTx`). Returns `{"hash": ...}` if it passed a test run and is queued, or HTTP 400 with the reason if it would fail. |

Errors come back as `{"error": "..."}` with HTTP 400 (bad input or a rejected transaction), 404
(not found), 429 (rate limit: per client IP, 20 submissions/s and 200 reads/s, with bursts) or 503
(node shutting down).

### What `POST /tx` checks

On submission, the node checks the chain ID and signature, then **test-runs the transaction** as
if it were in the next block: against the current state, after any of the sender's transactions
already queued. Anything that would fail (balance, fee, nonce, payload rules, node signatures,
freshness, authorisation) is refused with HTTP 400 and the reason, e.g.
`{"error":"insufficient balance"}`.

Things to know:

- **Nonces must be consecutive.** You can queue n, n+1, n+2 from one account, but a gap (n+2 with no n+1) is refused. A second transaction reusing a queued nonce is also refused; there's no replace-by-fee.
- **Dependencies on other queued transactions are fine** when they're queued on the same node: each transaction is checked against the state *plus* everything already queued. For example, a validator can attest a contribution that's still in that node's mempool. Blocks include transactions in the order they were admitted.
- **After each block, queued transactions that no longer apply are dropped** (for example a later nonce stranded behind one that became invalid). Re-send them if needed.
- **A queued transaction can still fail at inclusion** if the state or time changes first (e.g. a heartbeat going stale). This is rare, and such transactions are left out of the block and charge no fee. For anything important, confirm by reading state.

[Guide 10](../advanced/10-building-a-client.md) shows how to build `SignedTx` JSON yourself.

### curl examples

```sh
curl -s http://127.0.0.1:8650/status
curl -s http://127.0.0.1:8650/node/05290861e20975ea8488f29ffe52898fba2ab667c620bb0bd76e62668ad8016f
curl -s -X POST -H 'content-type: application/json' --data @tx.json http://127.0.0.1:8650/tx
```

## Default chain parameters

These are set in genesis by `civ1 testnet`, from `ChainParams::default()`:

| Parameter | Default | Meaning |
|---|---|---|
| `min_fee` | 10 | Smallest allowed fee |
| `max_txs_per_block` | 500 | Block size limit |
| `event_max_age_ms` / `event_max_future_ms` | 300,000 / 30,000 | Freshness window for contributions and heartbeats |
| `attestation_window_blocks` | 1,000 | How long validators have to attest |
| `reward_per_unit` | compute 100, storage 10, network 10, sensor 50, research 200 | Reward per unit of `quantity` |
| `max_reward_per_event` | 1,000,000 | Reward cap per contribution |
| `max_clock_drift_ms` | 10,000 | How far a block's timestamp may run ahead of a validator's clock |
| `min_lease_ms` / `max_lease_ms` | 1,000 / 86,400,000 | Allowed heartbeat lease lengths |
| `min_upgrade_lead_blocks` | 3,600 (`civ1 testnet` uses 20) | Minimum blocks between scheduling an upgrade and its activation |
