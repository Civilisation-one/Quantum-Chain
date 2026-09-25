# 4. The DePIN node lifecycle

**Level:** intermediate · **Time:** 20 minutes · **Needs:** the running network from [guide 2](../beginner/02-your-first-local-network.md)

In this guide, Alice (an operator) enrolls a sensor, keeps it alive with heartbeats, submits
some work, gets it accepted by the validators, verifies the receipt and finally retires the
sensor. This is the core of what Tessarq is for.

```
 enroll ──► pending ──heartbeat──► active ◄──heartbeat──┐
                                      │    (lease renewed)
                        lease expires │  health=degraded ──► degraded
                                      ▼
                                   offline         revoke (any state) ──► revoked (final)

 contribution:  submit ──► quarantined ──>2/3 accept──► accepted (reward paid)
                                       └─>1/3 reject──► rejected (nothing paid)
```

## Setup

You need the four validators from guide 2 running, and Alice funded:

```sh
$Q keygen --out alice.json                      # note the address it prints
$Q transfer --key testnet/faucet.json --to <alice-address> --amount 5000
```

## 1. Enroll the sensor

A DePIN node has **its own key, separate from the operator's**. Create one:

```sh
$Q keygen --out sensor.json
```

Enroll it. Alice sends the transaction and pays the fee; the sensor's key co-signs to prove Alice
really controls it:

```sh
$Q enroll --key alice.json --node-key sensor.json --resource sensor --capability field-array \
   --class member --simulated
```

- **`--class`** is the node's place in the network: `centre`, `country`, `member` or `observer`.
  (This taxonomy is proposed and awaiting confirmation.) It records what the operator declares
  and grants no permissions by itself.
- **`--simulated`** marks a test or simulated node, so public views never present it as deployed
  capacity. Leave it off for a real device.

The node key signs the class and the simulated flag along with everything else, so the operator
can't change them later.

```
{"hash":"87a2a4ad..."}
node_id 05290861e20975ea8488f29ffe52898fba2ab667c620bb0bd76e62668ad8016f
```

After a block or two, look it up:

```sh
$Q get node/<node_id>
```

```json
{
  "node_id": "05290861...",
  "node_class": "member",
  "simulated": true,
  "resource": "sensor",
  "capability": "field-array",
  "status": "pending",
  "status_as_of_height": 48,
  "status_as_of_ms": 1790325847807,
  "enrolled_height": 47,
  "lease_expires_at_ms": null,
  "last_heartbeat_ms": null,
  "heartbeat_sequence": 0,
  "last_sequence": 0,
  "last_heartbeat_receipt": null
}
```

`pending` means the node is registered but hasn't proved it's alive yet.

This is the node's **public audit view**: it leaves out the operator's account and the node's
public key. That limits what public pages display; it isn't secrecy, because anyone running a
full node can read the whole chain. The full record, with a proof, is at `node/<node_id>/proof`
(see "Proving a node's record" below).

**Rules enforced at enrollment:**
- The operator key and the node key must be different.
- A node key can be enrolled only once, on one chain.
- `--resource` must be one of `compute`, `storage`, `network`, `sensor`, `research`. The node can only ever submit work of this class.

## 2. Send heartbeats

A heartbeat is signed by the **node** key and renews the node's **lease**:

```sh
$Q heartbeat --key alice.json --node-key sensor.json --lease-ms 120000
```

```sh
$Q get node/<node_id>
```

```json
  "health": "healthy",
  "heartbeat_sequence": 1,
  "last_heartbeat_ms": 1790325847917,
  "lease_expires_at_ms": 1790325967917,
  "last_heartbeat_receipt": "3506e12e9aa7...",
  "status": "active",
```

- **`--lease-ms`**: how long the node stays `active` without another heartbeat. Allowed range is 1 second to 24 hours (chain parameters `min_lease_ms` / `max_lease_ms`). Default 60,000.
- **`--health degraded`**: the node is alive but reporting a problem. Status becomes `degraded`, not `active`.
- **When the lease runs out**, status becomes `offline`. Nothing has to be sent for that to happen.
- **`last_heartbeat_receipt`** is a hash that commits to that exact heartbeat, for audits.

### Proving a node's record

Anyone holding only `genesis.json` can check a node's record, including its class, lease and
last heartbeat receipt, without trusting the RPC server:

```sh
$Q verify-node --genesis testnet/genesis.json --node <node_id>
```

```
node record VALID at height 52 (3 of 4 validator signatures)
class Member (simulated), status Active at block time 1790325851917, heartbeat 1 (receipt 3506e12e...), enrolled at height 47
```

It fetches `GET /node/<node_id>/proof`, checks that more than 2/3 of the genesis validators
finalised the block, and checks that the record is in that block's state root.

In production, **`tessarq-agent`** runs on the device and sends heartbeats well inside the lease
(by default a 10-minute lease renewed every 3 minutes), so one lost message doesn't take the node
offline. It pays fees from the node's own account, so the operator key stays off the device, and
it resumes after any restart because it reads the next sequence from the chain. On a real device,
create the node key on the device and enrol it in two steps (`enroll-request` on the device,
`enroll-submit` by the operator), so neither key leaves its machine. See
[deploy/agent/README.md](../../../deploy/agent/README.md).

**Status is evaluated at the last finalised block's time**, not your computer's clock. Every
honest validator therefore reports the same status for the same height. `status_as_of` tells you
which height that was.

**A heartbeat is rejected if:**
- its sequence isn't exactly the last one + 1 (replayed or skipped)
- it's signed by any key other than the node's
- it's for a different chain ID
- its timestamp is more than 5 minutes old, more than 30 seconds in the future, or earlier than the previous heartbeat
- the lease is outside the allowed range
- the node is unknown or revoked

## 3. Submit a contribution

The sensor recorded some raw data. Only its **hash** goes on-chain; the file stays with you.

```sh
printf 'raw sensor frame' > raw.bin
python3 -c "import json;print(json.dumps([1-((i-16)/16)**2 for i in range(33)]))" > field.json

$Q contribute --key alice.json --node-key sensor.json \
   --quantity 4 --unit sample-batch --evidence-file raw.bin --observation-file field.json
```

```
{"hash":"d5c5ccfa..."}
event_id 2b1ccb56b2e40ee4d29536a200b58b6145bb3c309fc788ef51f642f967f5bfa8
```

- `--quantity` and `--unit` say how much work: here, 4 sample batches.
- `--observation-file` is optional: a JSON array of numbers for sensor readings. If you include it, every validator runs the same deterministic **recogniser** on it and stores an assessment.

```sh
$Q get contribution/<event_id>
```

```json
{
  "status": "quarantined",
  "assessment": { "label": "stable_symmetric", "confidence_ppm": 880000, ... },
  "attestations": [],
  "reward": 0,
  ...
}
```

It's **quarantined**: recorded, but not trusted and not paid. The recogniser's `stable_symmetric`
label is only advice; it can't accept anything by itself.

**A contribution is rejected before quarantine if:** its sequence isn't the next one, it's signed
by the wrong key, its time window ended more than 5 minutes ago or ends more than 30 seconds in
the future, its resource class differs from the enrolled one, its quantity is zero, or the node
is revoked.

## 4. Validators attest

Validators review the evidence off-chain (in a real deployment, by inspecting the raw data or
re-running the job) and then vote. On the local testnet you hold every validator's key, so play
three of them:

```sh
for i in 0 1 2; do
  $Q attest --rpc http://127.0.0.1:865$i --key testnet/node$i/key.json \
     --event <event_id> --verdict accept --label reproduced_result
done
```

```sh
$Q get contribution/<event_id>
```

```json
  "status": "accepted",
  "final_label": "reproduced_result",
  "reward": 200,
```

- **Accepted** once `accept` votes hold **more than 2/3** of validator power. With 4 equal validators, that's 3.
- **Rejected** once `reject` votes hold **more than 1/3**, because after that, 2/3 acceptance is impossible.
- The final label is the **most conservative** one among the accepting votes, so one optimistic validator can't inflate it.
- The reward is `quantity × reward_per_unit[resource]`: 4 × 50 for sensors = **200**, capped at `max_reward_per_event`. It goes to the **operator**.

Alice's balance is now 5000 − 3 fees × 10 + 200 = **5170**.

Attestation rules: only validators may attest, once each per contribution, within 1,000 blocks of
submission. An `accept` needs a label of `preliminary` strength or better, and a `reject` must use
the `rejected` label.

> The reward is paid **out of the genesis rewards pool** (400M TSRQ), not minted, so total supply
> never rises. If the pool runs dry, it pays what's left. See [guide 6](06-token-economics.md).

## 5. Verify the receipt, trusting nobody

Anyone holding `genesis.json` can check the result without trusting the node they ask:

```sh
$Q verify-receipt --rpc http://127.0.0.1:8652 --genesis testnet/genesis.json --event <event_id>
```

```
receipt VALID: finalised at height 109 by 3 of 4 validator signatures
status Accepted, label Some(ReproducedResult), reward 200, attestations 3
```

This checks that more than 2/3 of the *genesis* validators signed the block, and that the
contribution record is included in that block's state root (a sparse-Merkle inclusion proof). Change one byte of
the record and verification fails.

Remember what it proves: that the validators **reviewed and accepted** the claim, not that the
physical work definitely happened.

## 6. Revoke the node

When the sensor is retired or its key is compromised, the operator revokes it:

```sh
$Q revoke --key alice.json --node <node_id>
```

Status becomes `revoked` straight away, even if a lease was still running. **It's permanent**: a
revoked node can never heartbeat or contribute again. To bring the hardware back, create a new key
and enroll it as a new node. Only the operator who enrolled a node can revoke it.

## Troubleshooting

| What you see | What's going on |
|---|---|
| `error: {"error":"…"}` when sending | The node test-ran the transaction and it would fail. The message says why, e.g. `attester is not a validator`, `node revoked`, `replayed or out-of-order heartbeat`, `unknown contribution` (attesting before the contribution is on-chain). Check the rules for that step. |
| The command printed a hash, but the change hasn't appeared | It's queued. Wait a block or two. If it still doesn't appear, it failed in the moment between queueing and inclusion (usually a timestamp that went stale), so send it again. |
| `error: http://…/node/<id>: {"error":"not found"}` | The enrollment isn't finalised yet, or the ID is wrong. Wait a block and check the `node_id` the enroll command printed. |
| The node shows `offline` right after a heartbeat | The lease was shorter than the time between blocks, or the heartbeat was dropped. Use a lease of at least a few seconds. |
| `invalid label` / `invalid verdict` | Check the spelling: labels are snake_case (`reproduced_result`), verdicts are `accept` / `reject`. |
| The contribution stays `quarantined` | Not enough validator power has attested yet. With 4 validators, 3 must accept. |

## Next

- [Guide 5](05-cli-and-rpc-reference.md): every command and endpoint.
- [Guide 8](../advanced/08-running-a-validator-network.md): running validators seriously.
