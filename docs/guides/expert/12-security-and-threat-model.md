# 12. Security and threat model

**Level:** expert · For auditors, reviewers and anyone deciding whether to trust Tessarq with something.
Related: [ARCHITECTURE.md §8](../../ARCHITECTURE.md#8-not-yet-done-honest-scope) and the
[contract audit](../../audits/2026-09-24-c1-contracts.md).

## What Tessarq guarantees, and under which assumptions

| Guarantee | Holds if | Enforced by |
|---|---|---|
| **Safety:** no two conflicting blocks are ever final | Less than 1/3 of voting power is Byzantine | Tendermint locking; >2/3 commit certificates; tested with partitions and an equivocator |
| **Liveness:** blocks keep being produced | More than 2/3 of the power is online, connected, and has clocks within `max_clock_drift_ms` | Timeouts, round changes, gossip rebroadcast, certified sync |
| **Authenticity:** only a key holder can act as that account or node | ML-DSA-65 is unbroken and keys aren't leaked | Per-message context strings; chain ID in every signed payload |
| **Replay resistance** | as above | Account nonces; node sequences (contributions and heartbeats); unique event IDs; heartbeat timestamps can't go backwards |
| **Integrity of history** | as above | Hash-linked headers; state root in every header; full re-verification of `blocks.log` on start-up |
| **Receipt verifiability** | The genesis file is authentic | `ReceiptProof::verify`: certificate plus Merkle inclusion |

## What Tessarq explicitly does **not** guarantee

- **Physical truth.** A receipt means ">2/3 of validator power reviewed this claim and gave it label X." A convincing forgery can fool validators. What limits the damage is that operators are identifiable, all evidence hashes are public, and (planned) stake can be slashed.
- **That off-chain evidence still exists.** Only hashes are on-chain. If the operator deletes the raw file, the hash can no longer be checked against anything.
- **Validator honesty on attestations.** The attestation quorum is the same trust assumption as consensus: >2/3 honest. Validators who collude can accept fake work. There's no penalty yet.

## Trust boundaries

```
 ┌── untrusted ──────────────┐   ┌── trusted at >2/3 power ─┐   ┌── trusted separately ─────────┐
 │ devices, operators,       │   │ validator set            │   │ EVM bridge committee (ECDSA)  │
 │ relayers, RPC clients,    │──►│ (consensus + attestation)│──►│ D10 anchor relayer            │
 │ P2P peers, the network    │   │                          │   │ contract admins (deployer)    │
 └───────────────────────────┘   └──────────────────────────┘   └───────────────────────────────┘
```

- **Everything on the left is adversarial.** Every signature, sequence, freshness window and payload bound is checked on-chain, and nothing is taken on trust from a submitter.
- **The EVM side has weaker cryptographic assumptions.** It uses classical ECDSA, isn't post-quantum, and has centralised admin keys for now. A quantum attacker or a compromised committee affects wTSRQ and D10 anchors, but **not** native TSRQ state.

## Known gaps (as of `0.2.0-dev`)

| Area | Gap | Impact | Mitigation now | Plan |
|---|---|---|---|---|
| P2P transport | Peers authenticate (ML-DSA handshake over fresh nonces; validators admit only validators and trusted peers; identity pinning), but the stream isn't encrypted or integrity-protected after the handshake | An on-path attacker can eavesdrop or inject non-consensus traffic (consensus messages are signed, so safety holds) | Private network or VPN only | Track B: hybrid post-quantum encrypted transport |
| DoS | Rate limits exist but are coarse: per-connection message/byte budgets (disconnect on excess), a 10 s handshake deadline, per-IP RPC token buckets, and 64 pending transactions per sender; no misbehaviour scoring or bans yet | Resource pressure from authenticated but misbehaving peers | Validators-only policy; RPC behind a proxy | Misbehaviour scores and temporary bans; fee-priority eviction |
| Mempool spam | Transactions are dry-run on admission, so failing ones are refused. But valid, fee-paying transactions from many accounts can still fill the 10,000-slot mempool, and the pending state is copied once per block (O(state)). | Memory pressure under load | Mempool cap; RPC on localhost | Per-sender limits, fee-priority eviction |
| Validator set | Fixed in genesis; no staking, slashing or rotation | Detected equivocation isn't punished; a compromised validator key means a new genesis | Pick validators carefully | v0.2 track A |
| Keys | Validator keys can be encrypted at rest (Argon2id + XChaCha20-Poly1305), but the password file sits on the same host; local testnets still write plaintext keys; the `ml-dsa` crate is unaudited | Key theft if a running host is compromised; implementation bugs | Encrypted keys; hardened systemd unit; separate hosts | HSM or remote signer; audited ML-DSA |
| State scale | State in memory (the state root is incremental, a sparse Merkle tree); only recent blocks in memory, older ones read from the log on disk, which isn't pruned yet. Restarts resume from an on-disk snapshot, but a new node re-executes full history | Sync time for new nodes grows with history | Seed new nodes from a trusted `blocks.log` | State sync from peers' snapshots; block-log pruning |
| Snapshot trust | A snapshot restore checks hash links back to genesis, the last header's state root and validator set, and the last certificate, but not every certificate | Someone who can write the node's data directory could forge a whole history plus a matching snapshot (they could equally replace the binary) | File permissions on `data_dir`; delete `state.snap` to force full re-verification | Check snapshots against anchored checkpoints (T8) |
| Upgrades | Versioned, height-scheduled upgrades by validator quorum exist, with a clean halt for old binaries. There's no on-chain governance for *parameter* changes yet, and state-layout changes still need a new genesis or a hand-written migration. | Parameter changes need a release and an upgrade | Upgrade drill tested across 4 processes | F2 governance; state migrations |
| Heartbeat receipts | Stored on-chain, but there's no light-client proof endpoint for them | They can't be verified independently the way contribution receipts can | Query several nodes | A proof endpoint, plus independent verification by Dev 12 |
| Liveness | Fixed 2026-09-25: two consensus bugs (proposer schedule; valid-block re-proposal check) caused stalls under a crashed or Byzantine proposer. Proposer selection is now predictable per (height, round), so an attacker can target the upcoming proposer | Targeted DoS of the next proposer costs one round each | Private validator network | Consider an unpredictable proposer draw (e.g. seeded by the previous block hash) once P2P is hardened |
| EVM bridge | The committee uses ECDSA; the deployer holds admin roles | Custody risk for wTSRQ | Daily mint cap, pause, one-time lock IDs; testnet only | Multisig; a ZK proof of ML-DSA certificates |

## Attack walkthroughs

| Attack | Why it fails |
|---|---|
| Replay a transfer | The nonce was already used, so it's rejected (`bad nonce`) |
| Replay a transaction from another Tessarq network | The chain ID is inside the signed bytes |
| Take a signature from one message type and reuse it on another | Different FIPS 204 context strings, so verification fails |
| Enroll someone else's device | Needs a signature from the node key over the payload, including the operator's address |
| Submit fake work for another operator's node | Needs the node key's signature |
| Replay or reorder heartbeats to fake liveness | The sequence must be exactly +1, the timestamp must be fresh and not earlier than the last |
| Fake a receipt | Needs >2/3 genesis validator signatures over a header whose state root includes the altered record |
| One lying validator accepts garbage | It's one vote. Acceptance needs >2/3 of the power, and the final label is the most conservative among the accepting votes. |
| Double-sign to fork the chain | Needs >1/3 of the power double-signing. A lone equivocator is detected and can't fork (tested). |
| Tamper with a validator's `blocks.log` | Hash links break (snapshot restore) or re-verification fails (full replay), and the node refuses to start |
| Corrupt or swap a validator's `state.snap` | Its checksum, or its match against the certified state root, fails; the node ignores it and re-verifies the whole log |
| Send a compact proposal whose transaction hashes don't match its header, to make peers fetch or build the wrong block | The hashes must produce the header's `tx_root`, and the scheduled proposer's signature covers the header; peers check both before fetching anything, and the engine re-validates the rebuilt block |
| Flood a node with compact proposals to exhaust memory | Only the current height and the next two are considered, invalid ones are dropped before any state is kept, and at most 32 are rebuilt at once |
| Tamper with an anchored document | `verifyPayload` on D10 returns false |

## Reviewing a change for security

Ask of every change:

1. **Determinism:** could two honest replicas compute different results? (floats, map order, clock, env)
2. **Encoding:** does it reorder anything signed or hashed? Are new enum variants appended?
3. **Atomicity:** can an `Err` path leave partial writes?
4. **Authorisation:** who can send it, and is that checked *on-chain*, not only in the CLI?
5. **Replay:** can the same message be applied twice, on another chain, or out of order?
6. **Bounds:** are sizes, durations and amounts bounded by `ChainParams`? Can arithmetic overflow?
7. **Tests:** is there a test for every rejection rule, and one proving state is unchanged on rejection?

## Reporting a vulnerability

Report privately to the project maintainers, not in a public issue. Include the affected commit,
a reproduction (a failing test is ideal) and the impact on the guarantees table above.
