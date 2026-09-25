# 9. Protocol internals

**Level:** advanced · For readers who want to know exactly what's signed, hashed and agreed.
The code is the final word; file references are given throughout.

## Encoding: borsh everywhere that matters

Everything that is **signed or hashed** is encoded with [borsh](https://borsh.io), which gives
exactly one byte string for each value. JSON is used only at the RPC edge.

| Type | Borsh encoding |
|---|---|
| `u8` / `u64` | 1 byte / 8 bytes little-endian |
| `String` | `u32` LE length, then UTF-8 bytes |
| `Hash32` / `Address` | 32 raw bytes (fixed size, no length prefix) |
| `PublicKey` / `Signature` / `Bytes` | `u32` LE length, then bytes (1952 B keys, 3309 B signatures) |
| `Option<T>` | `0` for none, or `1` followed by `T` |
| `Vec<T>` | `u32` LE count, then each item |
| `BTreeMap<K, V>` | `u32` LE count, then key/value pairs in sorted key order |
| `enum` | 1-byte **variant index** (declaration order), then that variant's fields |
| `struct` | Fields in declaration order, nothing in between |

**Consequence:** the **declaration order** of enum variants and struct fields is part of the
protocol. Reordering them, or inserting a variant in the middle, changes signatures and hashes for
existing data. See [guide 11](../expert/11-contributing-to-the-core.md#rule-2-append-never-reorder).

## Hashing

`crypto::hash_parts(domain, parts)` is SHA3-256 over length-prefixed input:

```
SHA3-256( u64le(len(domain)) ‖ domain ‖ for each part: u64le(len(part)) ‖ part )
```

Every hash has a **domain** string, so a hash computed for one purpose can never collide with one
computed for another:

| Value | Domain | Input |
|---|---|---|
| Address | `tessarq/address/v1` | public key bytes |
| Transaction hash | `tessarq/tx-hash/v1` | borsh(`SignedTx`) |
| Contribution `event_id` | `tessarq/depin/event-id/v1` | borsh(chain ID, event) |
| Evidence hash | `tessarq/depin/evidence/v1` | raw evidence file bytes |
| Heartbeat receipt | `tessarq/depin/heartbeat-receipt/v1` | borsh(`HeartbeatPayload`) |
| Experiment ID | `tessarq/thinline/experiment/v1` | borsh(chain ID, record) |

## Signing

ML-DSA-65 (FIPS 204), deterministic variant. Each signature includes a **FIPS 204 context
string**, so signatures for one message type can't be replayed as another (`crypto.rs::ctx`):

| Context | Signed by | Message |
|---|---|---|
| `tessarq/tx/v1` | tx sender | borsh(`Transaction`) |
| `tessarq/vote/v1` | validator | a prevote or precommit |
| `tessarq/proposal/v1` | proposer | a block proposal |
| `tessarq/depin/enroll/v1` | node key | borsh(`EnrollmentPayload { chain_id, operator, node_id, resource, capability }`) |
| `tessarq/depin/event/v1` | node key | borsh(chain ID, `ContributionEvent`) |
| `tessarq/depin/heartbeat/v1` | node key | borsh(`HeartbeatPayload`) |
| `tessarq/p2p/handshake/v1` | any node | borsh(chain ID, genesis hash, own nonce, peer's nonce, own public key) |

Every signed payload includes the **chain ID** (directly or through the transaction), so nothing
signed for `tessarq-local` is valid on any other chain.

## Transactions

```rust
Transaction { chain_id: String, sender_public_key: PublicKey, nonce: u64, fee: u64, payload: TxPayload }
SignedTx    { tx: Transaction, signature: Signature }
```

`TxPayload` variants and their **borsh tags**:

| Tag | Variant | Sender |
|---|---|---|
| 0 | `Transfer { to, amount }` | any |
| 1 | `EnrollNode { node_public_key, resource, capability, node_signature }` | operator |
| 2 | `RevokeNode { node_id }` | operator |
| 3 | `SubmitContribution { event, node_signature }` | relayer |
| 4 | `Attest { event_id, verdict, label }` | validator |
| 5 | `RecordExperiment { record }` | any |
| 6 | `Heartbeat { heartbeat, node_signature }` | relayer |
| 7 | `SignalUpgrade { plan: Option<UpgradePlan { version, activation_height }> }` | validator |

In JSON, the payload is internally tagged: `{"type": "transfer", "to": "…", "amount": 25}`.

### How a transaction is executed (`State::apply_tx`)

1. The chain ID matches, `fee ≥ min_fee`, `nonce == account.nonce`, `balance ≥ fee`, and the signature is valid.
2. Payload-specific validation, against `balance − fee`.
3. **Only if everything passed:** apply the payload, deduct the fee, `nonce += 1`, and burn the fee.

Every handler validates *everything* before its first write. A failed transaction therefore
leaves state **exactly** unchanged, and the test suite asserts this for every rejection path.

### Mempool vs block

The chain keeps a **pending state**: the current state plus every queued transaction, at height
`h+1`. `Chain::submit_tx` checks the chain ID and signature, then applies the transaction to the
pending state **in place**. That's safe because `apply_tx` is atomic: on error the state is
untouched, and the caller gets the `TxError`. Transactions arriving by P2P gossip get the same
check. After each block the pending state is rebuilt lazily (one copy per block): queued
transactions are replayed in admission order, and any that no longer apply are evicted.

When building a block, the proposer applies queued transactions **in admission order** to one
working copy of the state, again in place, and **includes only the ones that succeed**. That
covers anything that became invalid after admission, e.g. a heartbeat that went stale. Failed
transactions pay no fee.

Cost: one state copy per block for building and one for the pending state, instead of one per
transaction. The state root is maintained incrementally (next section), so nothing per block is
O(state) except that copy.

## State and the state root

```rust
State { chain_id, height, last_block_hash, last_time_ms, params, validators,
        accounts, nodes, contributions, experiments, total_supply, burned,
        protocol_version, scheduled_upgrade, upgrade_signals }
```

The state root combines a small **metadata leaf** with the root of a **sparse Merkle tree**
(`smt.rs`) holding every entry of the four maps:

```
state_root = SHA3("tessarq/state-root/v1", meta_leaf, tree_root)

meta_leaf  = leaf(tag 0, "meta", (chain_id, height, last_time_ms, params, validators,
                                   total_supply, burned, protocol_version,
                                   scheduled_upgrade, upgrade_signals))

tree entry for (tag, key, value), tag 1 account · 2 node · 3 contribution · 4 experiment:
   position = SHA3("tessarq/state-key/v1", tag, key)                  256-bit path
   value    = leaf(tag, key, value) = SHA3("tessarq/merkle/leaf", borsh((tag, key, value)))
   leaf node   = SHA3("tessarq/smt/leaf/v1", position, value)
   branch node = SHA3("tessarq/smt/node/v1", left, right)            empty subtree = 0x00…00
```

The tree is **canonical**: a subtree with one entry is that entry's leaf node (no chain of
single-child branches above it), so the root depends only on the contents, never on the order of
updates. The maps record which keys each transaction writes, and `apply_tx` rehashes just those
paths (~log2(n) hashes each), so `state_root()` costs O(1). Tree nodes are shared (`Arc`), so
copying the state doesn't copy the tree. A randomized test rebuilds the tree from scratch
throughout thousands of mixed transactions and requires identical roots.

`last_block_hash` isn't in the root, because a header can't commit to its own hash.

## Protocol upgrades

State holds `protocol_version`, an optional `scheduled_upgrade` and each validator's latest
`upgrade_signals` entry, all committed in the meta leaf of the state root. `SignalUpgrade` rules:

| Signal | Accepted only if |
|---|---|
| `Some({version, activation_height})` | sender is a validator; nothing is scheduled yet; `version == protocol_version + 1`; `activation_height >= height + min_upgrade_lead_blocks`; not identical to the sender's current signal |
| `None` (cancel) | sender is a validator; an upgrade is scheduled; not identical to the sender's current signal |

A validator's new signal replaces its previous one. When the power behind one target reaches
>2/3, that target is applied (scheduled, or cancelled) and all signals are cleared.

`State::begin_block(h)` runs first in every execution path and activates the scheduled upgrade
once `h >= activation_height`. `protocol_version_at(h)` gives the version a header at `h` must
carry. `Chain::upgrade_halt()` reports when the next height needs more than the binary's
`max_protocol_version`; the node then exits. See [ARCHITECTURE.md §4.1](../../ARCHITECTURE.md#41-protocol-versions-and-upgrades).

## Blocks and validity

A header holds `chain_id, height, time_ms, prev_hash, proposer, tx_root, state_root,
last_commit_hash, validator_set_hash, protocol_version`. Each block also carries the **commit
certificate of its parent** (`last_commit`).

Every replica checks a proposed block (`Chain::check_block`):

- It extends our tip: `height = ours + 1` and `prev_hash` is our last block.
- `protocol_version` equals the version required at this height, and this binary implements it.
- `time_ms` is strictly greater than the parent's, and at most `max_clock_drift_ms` ahead of our clock.
- The validator set hash matches and the proposer is a validator.
- It has at most `max_txs_per_block` transactions, and `tx_root` is correct.
- `last_commit` is a valid quorum certificate for exactly the parent block.
- **Every transaction re-executes successfully**, and the resulting `state_root` matches.

## Consensus

Tessarq uses Tendermint (Buchman, Kwon & Milosevic 2018, Algorithm 1), implemented as a pure state
machine in `consensus.rs`:

```
 height h, round r:
   PROPOSE    proposer (stake-weighted, hash-drawn per round) broadcasts a block
   PREVOTE    each validator prevotes the block if valid and compatible with its lock, else nil
   PRECOMMIT  on >2/3 prevotes for a block: lock it and precommit it
   COMMIT     on >2/3 precommits for a block: it's final → CommitCertificate
   (timeouts move to the next step or round; round r+1 has a new proposer)
```

- **Safety:** two conflicting blocks can't both reach >2/3 precommits unless more than 1/3 of the power signs twice.
- **Liveness:** once the network settles (messages delivered within the timeouts), an honest proposer's block commits. Gossip rebroadcasts the current height's messages, so dropped packets are recovered.
- **Equivocation:** conflicting votes from one validator are kept (up to 4 per slot), counted per value, and reported as evidence. Nothing punishes it yet, because slashing is v0.2 work.

`Timeouts::default()`: propose 3000, prevote 1000, precommit 1000, commit 1000 ms, plus 500 ms
per extra round.

## Receipt proofs

`ReceiptProof { header, cert, record, proof }` (`chain.rs`). `verify(genesis)` checks:

1. The header's chain ID and validator-set hash match the genesis.
2. `cert` certifies exactly this header (same height and hash).
3. `cert` holds valid precommit signatures from distinct genesis validators with more than 2/3 of the power.
4. `record` is included in `header.state_root`: starting from the record's leaf at position
   `SHA3("tessarq/state-key/v1", 3, event_id)`, fold `proof.siblings` bottom-up (bit *d* of the
   position says left or right at depth *d*) to get the tree root, then combine it with
   `proof.meta_leaf` to reproduce the state root.

The proof is built against the **latest** finalised block, so the record's state (for example
`accepted`) is the current one. Because the validator set is fixed, genesis alone is enough to
trust the certificate. Once validator rotation exists, light clients will need to follow set
changes.

## DePIN status is derived, not stored

`NodeRecord` stores facts: `revoked`, `lease_expires_at_ms` and `health`. `status_at(t)` works out
the status from them:

```
revoked                       → revoked
no heartbeat yet              → pending
t > lease_expires_at_ms       → offline
health == degraded            → degraded
otherwise                     → active
```

The RPC evaluates this at the last finalised block time, so the result is deterministic across
honest nodes. Going offline needs no transaction: it happens as block time passes the expiry.
