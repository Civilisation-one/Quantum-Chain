# Tessarq Architecture v0.1

## 1. What "quantum" means here, precisely

Tessarq is **quantum-resistant**. It does not run on quantum hardware, and it does not claim quantum computation.

| Layer | Primitive | Why |
|---|---|---|
| Signatures | ML-DSA-65 (FIPS 204), deterministic variant, RustCrypto `ml-dsa` | Lattice-based. It is not broken by Shor's algorithm, unlike Ed25519 or ECDSA. |
| Hashing | SHA3-256, domain-separated and length-prefixed | Grover's algorithm reduces it to about 128-bit security, which is still adequate. |
| Addresses | `SHA3("tessarq/address/v1" ‖ pk)` | No public-key recovery is needed. |

Cost: public keys are 1952 B and signatures are 3309 B, so a 4-validator commit certificate is about 13 KB.

The "AI" component is the deterministic port of the `MultiLayerRecogniser` rule layer (§6). The PyTorch encoder in that source was untrained and uses floating point, which isn't bit-reproducible across validators, so it is **not** part of consensus. Model inference can only enter consensus through validator attestations or a future verifiable-compute scheme.

The upstream ThinLine and HMCP repositories were not reachable when this was written (the access token lacked permissions). The ThinLine README and the recogniser source were supplied directly and are the references used here.

## 2. Mapping to Civilisation.One DePIN

| DePIN requirement (`ARCHITECTURE.md` / `NODE_MVP.md`) | Tessarq implementation |
|---|---|
| Role-separated identity; operator and node both sign enrollment | `EnrollNode` tx: the operator is the tx signer; `node_signature` is over `EnrollmentPayload` (including the node's class and `simulated` flag) in context `tessarq/depin/enroll/v2`; operator key ≠ node key. On devices the node signs a request (`enroll-request`) that the operator submits (`enroll-submit`). |
| Node agent | `tessarq-agent`: renews the lease with node-signed heartbeats, paying from the node's own account (no operator key on the device), with RPC failover, a pinned genesis hash, restart recovery from chain state, and a final exit on revocation |
| Public audit projection and node receipts | `GET /node/{id}` is a `NodeView` without operator data; `GET /node/{id}/proof` is a `NodeProof` of the full record (class, lease, last heartbeat receipt) that `NodeProof::verify` checks from genesis alone |
| Operator-signed revocation | `RevokeNode`: only the enrolling operator can revoke; revocation is final |
| Authenticated heartbeats, bounded leases, status transitions | `Heartbeat`: node-signed `HeartbeatPayload` in context `tessarq/depin/heartbeat/v1`, bound to the chain ID, sequence strictly +1, timestamp fresh and never backwards, lease within `min_lease_ms..=max_lease_ms`. Status is `pending` (no heartbeat) → `active` / `degraded` (reported health) → `offline` (lease expired) or `revoked` (final), evaluated at finalised block time. Each accepted heartbeat stores a receipt hash on the node record. |
| Signed event with sequence, time window, unit, evidence hash, policy version | `ContributionEvent` signed in context `tessarq/depin/event/v1` and bound to the chain ID |
| Freshness (≤ 5 min old, ≤ 30 s in the future) | Checked against the **block timestamp**, which is deterministic for every replica |
| Replay protection (sequence + unique ID), rejected events still consume their sequence | Per-node `last_sequence` is strictly increasing; `event_id = H(chain_id, event)` is unique |
| Resource-class authorization | Event resource must equal the enrolled resource |
| **Quarantined by default**; never trust the submitter's own `verified=true` | Every contribution enters `Quarantined`. Only validator `Attest` txs move it. |
| External evaluator decides accept or reject | The evaluator is the validator set: accepted at >2/3 power, rejected at >1/3 reject power (a 2/3 acceptance is then impossible) |
| Signed, tamper-evident receipt | `ContributionRecord` is a leaf of a state root that a >2/3 commit certificate finalises; `ReceiptProof::verify` needs only genesis |
| Economics separate from evidence | `reward_per_unit` is a genesis parameter (can be 0); paid from the rewards pool only after acceptance (never minted); capped per event |
| "Receipt ≠ proof of physical delivery" | Kept. A receipt proves that validators with more than 2/3 of voting power attested, and with which label. It doesn't prove the physical claim itself. |
| SQLite single-verifier replay state (MVP limitation 2) | Replaced by BFT-replicated state: every validator re-executes every block |
| No networking, TLS, rate limiting (MVP limitation 7) | Networking with authenticated peers and rate limits exists (§5). Transport encryption is still open (§8). |

## 3. Transactions

`Transaction { chain_id, sender_public_key, nonce, fee, payload }`, signed in context `tessarq/tx/v1`.

| Payload | Who | Effect |
|---|---|---|
| `Transfer` | any | Moves balance |
| `EnrollNode` | operator | Registers a node key, resource class and capability |
| `RevokeNode` | operator | Permanently disables the node |
| `Heartbeat` | any relayer | Renews a node-signed lease and reports health (`healthy` / `degraded`) |
| `SubmitContribution` | any relayer | Records a node-signed event as `Quarantined`, with an optional `FieldAssessment` |
| `Attest` | validators | Records a verdict and label; finalises the contribution at the quorum thresholds |
| `RecordExperiment` | any | Anchors ThinLine commitments; the claimed label must be `preliminary` or weaker |
| `SignalUpgrade` | validators | Supports scheduling a protocol upgrade `{version, activation_height}`, or cancelling the scheduled one; takes effect at >2/3 power (§4.1) |

Fees are collected during the block and split when it finishes (`State::finish_block`): 21% platform, 13% developers, and a variable 66% of which `66% × H²` is burned (30/13/57 before protocol 3) until the 850M floor, the rest going to the validators that signed the parent block's certificate (3% of it to the insurance fund). See [TOKENOMICS.md](TOKENOMICS.md). Execution is atomic per transaction: every handler validates everything before its first mutation, and a test asserts that a failed transaction leaves the state unchanged.

## 4. Consensus

### 4.1 Protocol versions and upgrades

Every block header carries `protocol_version`, and every replica checks that it equals the version
the chain requires at that height. Genesis starts at version 1; builds implement versions 1–5
(what each adds: [CHANGELOG.md](../CHANGELOG.md)).

- **Scheduling is on-chain and needs a validator quorum.** Validators send `SignalUpgrade { plan }`. When signals for the same `{version, activation_height}` reach >2/3 of voting power, it becomes `scheduled_upgrade` in state (committed by the state root). The version must be exactly the current one + 1, and the activation height at least `min_upgrade_lead_blocks` ahead (default 3,600). A >2/3 quorum signalling `None` cancels a scheduled upgrade before it activates.
- **Activation is deterministic.** `State::begin_block(h)` switches `protocol_version` at the first block with `h >= activation_height`, on every execution path (building, validating, admission dry-runs).
- **Old binaries halt instead of forking.** Each build declares the highest version it implements (`chain::PROTOCOL_VERSION`). When the next block needs a higher one, the node refuses to validate it, stamps any proposal with its own lower version (so upgraded validators reject it), and exits with a message naming the required version. If fewer than 2/3 of validators upgrade, the chain stops at the boundary: no fork either way.
- **New rules are version-gated.** Code for version N checks `state.protocol_version` (for example `state.require_protocol(N)?`), so one binary executes history under the old rules and new blocks under the new ones.

Tested at every layer: state-level scheduling and cancellation rules; header enforcement; a simulated network where three upgraded validators cross the boundary while an old one halts, and one where too few upgrade and the chain halts; and a 4-process drill where the old binary exits at the boundary and, restarted as the new release, rejoins with identical block hashes.

### 4.2 Consensus engine

The engine is `tessarq_core::consensus::Engine`, a pure state machine that follows Tendermint (Buchman, Kwon & Milosevic 2018, Algorithm 1):

- Rounds of propose → prevote → precommit, with lock and valid-value rules and `pol_round` re-proposals.
- A stake-weighted proposer, drawn independently for every (height, round) from `SHA3("tessarq/proposer/v1", height, round)`. A crashed validator therefore costs a round with probability equal to its power share. (The original schedule gave each validator a contiguous run of slots advanced by one per round, so a crashed validator stayed proposer for up to `power` consecutive rounds, and the wasted rounds grew by one every height. That was the long-standing "flaky" e2e crash test, and it's fixed with a regression test.)
- Re-proposing the earlier round's valid block keeps that block unchanged, so its header names the validator who built it. A fresh proposal must be built by the round's proposer; a re-proposal needs a validator-built block and a >2/3 polka at its `pol_round`. (Requiring the builder to be the current proposer dropped every such re-proposal and stalled heights under a Byzantine proposer; found by the randomized sweep once the proposer fix stopped masking it.)
- Commit when validators with more than 2/3 of voting power precommit the same known block. That `CommitCertificate` is stored with the block and embedded in the next block's `last_commit`.
- An equivocating validator's conflicting votes are **kept** (at most 4 per slot) and each counts toward its own value, as in the algorithm's message counting. Keeping only the first vote let honest nodes lock on values the others could never see justified. The randomized adversarial test caught this deadlock, and it is fixed. Conflicting votes are also reported as `Equivocation` evidence.
- Gossip retransmission (`rebroadcast`) of the current height's proposals and votes, plus certified catch-up sync. These give liveness after message loss, partitions and restarts.

Block validity is checked by every replica. The header must extend the parent, the timestamp must be monotonic and within the clock-drift limit, and the validator-set hash must match. `tx_root` must be correct, `last_commit` must be a valid quorum certificate for the parent, **full re-execution** must succeed, and the resulting `state_root` must match.

## 5. Node

- **P2P:** TCP with length-prefixed borsh frames. **Authenticated handshake:** both sides exchange a fresh random nonce and public key, check chain ID, genesis hash and P2P version, then each signs `(chain_id, genesis_hash, own nonce, peer nonce, own key)` under `tessarq/p2p/handshake/v1`. Signing the peer's fresh nonce proves live key possession, so recorded handshakes can't be replayed. The default `validators_only` policy admits only validators and configured `trusted_peers`; peers written `node_id@host:port` must prove that identity. Each connection is limited to 20,000 messages and 64 MiB per second, and must finish the handshake within 10 s. The node dials every configured peer and reconnects when a connection drops.
- **Compact proposals (P2P version 2):** a proposal travels as its header, parent commit, signature and the 32-byte hashes of its transactions, not the ~5.3 KB transactions themselves (a 500-transfer proposal shrinks from ~2.6 MB to ~2%). Before fetching anything, a peer checks the proposal signature (which covers the header) and that the hashes produce the header's `tx_root`, so it can only rebuild the exact block the proposer signed. It fills the block from its mempool and recently seen blocks, asks the sender for any missing transactions (`GetTxs`, at most 1,000 per request), and hands the rebuilt proposal to the engine, which validates it in full. Pending rebuilds and remembered blocks are bounded (32 and 64) and pruned at each finalised height. `status` → `propagation` reports the bytes sent and saved and how proposals were rebuilt. Peers on P2P version 1 are refused at the handshake, so all nodes must upgrade together.
- **Abuse limits:** the RPC rate-limits per client IP (HTTP 429); the mempool caps each sender at 64 pending transactions.
- **Sync:** `Status` heartbeats trigger batched `SyncRequest`s of up to 50 blocks and 8 MiB per reply (so a batch always fits in one frame); the node keeps requesting until a reply is empty. The engine verifies each block's certificate before applying it.
- **Persistence:** `blocks.log` is append-only and fsynced; a torn trailing record is truncated at start-up. Every `snapshot_interval_blocks` (default 1000) the node writes a checksummed state snapshot, `state.snap`, atomically (temporary file, fsync, rename) in the background. At start-up it resumes from the snapshot if it matches the log: the blocks link by hash from genesis, the snapshot's state root and validator set match the last header, and that header's certificate verifies. Only the blocks after the snapshot are re-executed. Without a usable snapshot, **every block is re-verified** (certificate plus re-execution). At 1M accounts a snapshot is ~49 MB and loads in ~2.8 s.
- **RPC:** JSON over HTTP (see README).

## 6. Deterministic recogniser

This ports `MultiLayerRecogniser._classify` to i128 fixed-point arithmetic at a scale of 10⁶, with the same thresholds: energy > 3 → high-energy transition; noise > 1.5 → noisy anomaly; symmetry error > 1 → symmetry breaking; symmetry error < 0.2 and energy < 2 → stable symmetric; otherwise unknown. `app/filters.py` was not available, so the filters are defined in `recogniser.rs`: a 3-point moving average, z-score normalisation, mirror symmetry error, gradient energy, and residual noise. **The assessment is advisory.** It is stored with the contribution, but acceptance always requires validator attestations.

## 7. Singularity MCP plugin: its actual role

The Singularity plugin is a **read-only client for existing public chains** (EVM, Solana, Bitcoin, Cosmos, including Sepolia and Base Sepolia). It holds no keys and can't sign or broadcast. It can't connect to Tessarq or validate it: Tessarq's validity comes only from its own validator certificates and the tests above.

Where it fits: once Tessarq periodically **anchors checkpoint hashes** (height, block hash, state root) to a public chain, Singularity's `transaction`, `read_contract` and `chain_liveness` tools can independently confirm that an anchor exists and is final on that chain. That anchoring is future work (§8). As the DePIN docs say, an on-chain digest can't validate a false claim.

## 8. Not yet done (honest scope)

- **Static validator set.** It comes from genesis; there is no staking, slashing or validator rotation yet. Equivocation evidence is detected but not yet punished.
- **P2P security.** Peers are authenticated and rate-limited, but the stream is not encrypted or integrity-protected after the handshake (hybrid post-quantum transport is track B). Consensus messages are individually signed, so this exposes privacy and availability, not safety. Run validators on a private network.
- **State and sync scale.** State is kept in memory (the state root is maintained incrementally in a sparse Merkle tree). Local restarts resume from an on-disk snapshot, but a new node still syncs and re-executes full history: there's no state sync from peers' snapshots yet. Only the last `blocks_in_memory` blocks are held in memory; the block log on disk grows without pruning.
- **Unaudited cryptography.** The `ml-dsa` crate is unaudited, per its own README. Key files can be encrypted at rest (Argon2id + XChaCha20-Poly1305), but the password lives on the same host; use an HSM or remote signer in production.
- **No physical-node pilot yet.** DePIN M1/M3 still require an independently operated physical node to complete the lifecycle. Class-specific evidence evaluators (compute, storage and network proofs) are still to be designed.
- **External anchoring** (§7). A minimal read-only explorer exists (`GET /explorer` on any node); a richer public audit explorer doesn't yet.
