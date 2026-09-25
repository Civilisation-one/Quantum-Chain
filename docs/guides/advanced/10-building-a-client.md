# 10. Building a client

**Level:** advanced · **Needs:** Rust, and a running network from [guide 2](../beginner/02-your-first-local-network.md)

The `tessarq` CLI is just one client. This guide shows how to build and sign transactions from your
own program, for example a device agent that sends heartbeats or a dashboard that submits
transfers.

## Option A: Rust, using `tessarq-core` (recommended)

`tessarq-core` holds every type, the encoding and the signing code, so a Rust client gets them exactly
right for free. The example below was compiled and run against a live 4-validator testnet.

`Cargo.toml`:

```toml
[package]
name = "tessarq-client"
version = "0.1.0"
edition = "2021"

[dependencies]
tessarq-core = { path = "../Quantum-Chain/crates/tessarq-core" }   # or a git dependency
serde_json = "1"
hex = "0.4"
```

`src/main.rs`: sign a transfer offline and print the JSON body for `POST /tx`:

```rust
//! Usage: tessarq-client <key.json> <chain_id> <nonce> <to_address> <amount>
use tessarq_core::crypto::{Hash32, Keypair};
use tessarq_core::types::{Transaction, TxPayload};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let key_file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&args[1]).unwrap()).unwrap();
    let seed: [u8; 32] = hex::decode(key_file["seed"].as_str().unwrap()).unwrap().try_into().unwrap();
    let key = Keypair::from_seed(seed);

    let tx = Transaction {
        chain_id: args[2].clone(),
        sender_public_key: key.public().clone(),
        nonce: args[3].parse().unwrap(),
        fee: 10,
        payload: TxPayload::Transfer { to: Hash32::from_hex(&args[4]).unwrap(), amount: args[5].parse().unwrap() },
    }
    .sign(&key);

    eprintln!("tx hash {}", tx.hash());
    println!("{}", serde_json::to_string(&tx).unwrap());
}
```

Use it:

```sh
FAUCET=$(python3 -c "import json;print(json.load(open('testnet/faucet.json'))['address'])")
NONCE=$(curl -s http://127.0.0.1:8650/account/$FAUCET | python3 -c "import json,sys;print(json.load(sys.stdin)['nonce'])")

cargo run -q -- testnet/faucet.json tessarq-local $NONCE <to-address> 25 > tx.json
curl -s -X POST -H 'content-type: application/json' --data @tx.json http://127.0.0.1:8650/tx
# {"hash":"3e88fca9..."}
```

Wait a block, then confirm with `GET /account/<to-address>` → `{"balance":25,...}`. Sending the
same `tx.json` again is refused with `{"error":"bad nonce: expected 1, got 0"}`: replay
protection at work.

### Other payloads

Swap the payload. Node-signed payloads need the **node** key for the inner signature and any
funded key for the outer transaction:

```rust
use tessarq_core::types::{HeartbeatPayload, NodeHealth};

let hb = HeartbeatPayload {
    chain_id: chain_id.clone(),
    node_id: node_key.address(),
    sequence: last_heartbeat_sequence + 1,     // from GET /node/{id} → heartbeat_sequence
    timestamp_ms: now_ms(),
    lease_duration_ms: 60_000,
    health: NodeHealth::Healthy,
};
let payload = TxPayload::Heartbeat { node_signature: hb.sign(&node_key), heartbeat: hb };
```

The same pattern works for `ContributionEvent::sign(chain_id, &node_key)` and
`EnrollmentPayload::sign_by_node(&node_key)`. `crates/tessarq-node/src/main.rs` shows each one in
context.

## Option B: another language

It's possible, but you must reproduce the encoding exactly. You need:

1. **An ML-DSA-65 library** with FIPS 204 **context-string** support, and **deterministic** signing, keygen from a 32-byte seed (the `seed` field of a key file). The keygen and context handling must match the RustCrypto `ml-dsa` crate.
2. **Borsh encoding** of `Transaction`, following the rules in [guide 9](09-protocol-internals.md#encoding-borsh-everywhere-that-matters). For a transfer:
   ```
   u32le(len chain_id) chain_id
   u32le(1952) sender_public_key
   u64le nonce
   u64le fee
   u8 0                       # TxPayload::Transfer
   [32 bytes] to
   u64le amount
   ```
3. **The signature:** sign those bytes with context `tessarq/tx/v1`.
4. **The JSON body:**
   ```json
   {"tx": {"chain_id": "tessarq-local", "sender_public_key": "<hex>", "nonce": 0, "fee": 10,
           "payload": {"type": "transfer", "to": "<hex>", "amount": 25}},
    "signature": "<hex>"}
   ```
5. **The address:** `SHA3-256(u64le(14) ‖ "tessarq/address/v1" ‖ u64le(1952) ‖ public_key)`.

**Test against the Rust implementation.** Generate a transaction with Option A from a fixed seed,
check that your implementation produces identical bytes and signature, and keep it as a regression
test.

## Reading state

All reads are plain `GET` requests (see [guide 5](../intermediate/05-cli-and-rpc-reference.md#rpc)).
Some tips:

- **Get the nonce right before signing.** Sending several transactions quickly from one account? Increment the nonce locally (n, n+1, …); they're admitted and included in order. Nonce gaps are refused.
- **Handle HTTP 400.** A transaction that would fail is refused immediately with the reason in `{"error": ...}`. Don't retry these unchanged.
- **Confirm important results by reading state.** A queued transaction can still fail at inclusion if time or state moves on first (rare, and it costs no fee).
- **Don't trust a single node for important decisions.** Either ask several nodes and compare, or use a receipt proof (`GET /receipt/{event_id}`) and verify it locally with `ReceiptProof::verify(&genesis)`. That needs only the genesis file.

## A device agent in outline

A minimal DePIN agent on the device:

```
load node key (never the operator key)
loop every lease/3:
    rec = GET /node/{id}
    if rec.status == revoked: stop
    send Heartbeat(sequence = rec.heartbeat_sequence + 1, lease = L, health = self_check())
on work finished:
    write evidence locally; send SubmitContribution(event with next sequence, evidence hash)
```

The relaying account (which pays fees) can be the operator's hot wallet or a shared relayer. The
node signature is what makes the message authentic, not who relays it.
