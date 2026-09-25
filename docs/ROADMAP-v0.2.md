# Tessarq v0.2.0 roadmap: public-testnet ready

**Goal:** people outside the core team can run validators and DePIN nodes safely, validator power comes from stake and misbehaviour is punished, and at least one resource class earns rewards from **objectively verifiable evidence** instead of trusted attestation alone.

**Baseline:** v0.1.0 (copied in as-is): post-quantum Tendermint-style BFT with a fixed validator set, the native DePIN lifecycle, and 26 tests.

**In scope:** F (upgrades and governance), A (staking, 7%/23-epoch drip slashing, delegator protection), B (post-quantum encrypted P2P), C (real DePIN evidence, burn-and-release; see `TOKENOMICS.md`), Q (quantum resource class on IBM Quantum + Q-CTRL Fire Opal).
**Deferred to v0.3:** persistent state and sparse Merkle tree, ThinLine quantum-state validation, external anchoring (Singularity), explorer and SDK.

## Build order

```
F1 versioned protocol ──> A staking/slashing ──> C storage evidence + burn-and-release ──> Q quantum jobs ──> testnet rehearsal ──> v0.2.0
             └──────────> B PQ transport ───────────────────────────────────────────────────────┘
```

F comes first because A and C change the block and state format, and every later change should go through the upgrade mechanism rather than a flag-day hard fork.

---

## F: protocol versioning, upgrades, governance

- `BlockHeader.protocol_version`. A node refuses to validate or propose for a version it doesn't implement, and at an upgrade height it **halts cleanly** with an actionable message instead of forking.
- Governance txs: `Propose { ParamChange | Upgrade { version, height } | Text }`, then `Vote { proposal_id, yes/no/abstain }`.
  - Only bonded validators vote, weighted by stake once A lands; until then by genesis power.
  - A proposal passes with >2/3 of total power voting yes within `voting_period_blocks`.
  - Parameter changes take effect at the start of the next block. Upgrades are scheduled at a future height with a minimum lead time.
- Parameter bounds are checked in code, so a quorum can't set, for example, `min_fee = 0` with an unbounded `max_txs_per_block`.
- **Tests:** a parameter change takes effect on every replica at the same height; a node with an old binary halts at the upgrade height (multi-process test); a proposal without quorum doesn't pass; out-of-bounds parameters are rejected.

## A: staking, dynamic validator set, slashing

- **Transactions:**
  - `CreateValidator { consensus_key, self_bond }`
  - `Delegate { validator, amount }` and `Undelegate { validator, amount }`, with an unbonding queue (`unbonding_blocks`)
  - `Unjail`
- **Epochs** (for example every 100 blocks): the active set is the top `max_validators` by bonded stake.
  - Headers commit to `validator_set_hash` and `next_validator_set_hash`.
  - Commit certificates are verified against the set active at that height.
- **Slashing:**
  - `SubmitEvidence { Equivocation }`. The chain verifies two conflicting signed votes from the same validator for the same height, round and kind. The penalty is `slash_fraction_double_sign` of the stake, a permanent tombstone, and a reward to the reporter. Evidence is accepted only within the unbonding window, so a validator can't exit before it is punished.
  - Downtime: a validator missing from more than X% of `last_commit`s in a sliding window is jailed, with a small slash.
  - Nodes feed engine-detected equivocations into `SubmitEvidence` automatically.
- **Light clients:** `ReceiptProof` carries the validator-set transition path from genesis (or from a trusted checkpoint) to the proof's height; the verifier checks each epoch handover with >2/3 of the outgoing set.
- **Tests:** a validator-set change mid-run in the consensus simulation (no fork across the boundary); the Byzantine equivocator is slashed and removed; unbonding stake stays slashable; a light client verifies a receipt across two epoch changes; an attempt to escape by unbonding after misbehaviour fails.

## B: post-quantum encrypted and authenticated P2P

- **Handshake (hybrid, following industry practice):**
  - Each side sends an ephemeral X25519 key, an ephemeral ML-KEM-768 encapsulation key, and its ML-DSA-65 node identity with a signature over the transcript.
  - Both the classical and post-quantum shared secrets are fed into HKDF-SHA3-256. That derives per-direction ChaCha20-Poly1305 keys with nonce counters.
  - This remains secure if either X25519 or ML-KEM holds.
- **Peer identity:** peers are addressed as `node_id@host:port`, and the handshake must authenticate the expected `node_id`. There is an optional validator-only mode.
- **Abuse limits:** per-peer token-bucket rate limits and misbehaviour scores with temporary bans; mempool bounds per sender and in total, with fee-priority eviction; frame and message size limits per message type.
- **Tests:** handshake known-answer and tamper tests; man-in-the-middle and wrong-identity rejection; nonce reuse impossible; a flood peer gets throttled and banned while the multi-process testnet keeps finalising.

## C: real DePIN evidence (storage first)

- **`tessarq-agent`:** an operator-side daemon that holds the node key and runs resource adapters.
  - It watches the chain over RPC and answers challenges automatically.
  - It reports health and uptime.
- **Storage proof of retrievability:**
  - At enrollment the node commits a dataset root (Merkle root over fixed-size chunks) and its size.
  - Every challenge interval, the challenge seed `H(block_hash, node_id, epoch)` selects k chunk indices. The agent must submit a `StorageProof { chunks, merkle_proofs }` within a window.
  - The chain verifies the proof **deterministically**. A valid proof is accepted automatically as `verified_implementation`, so no subjective vote is needed. A missed or invalid proof counts against the node, and repeated failures lead to penalties.
- Subjective classes (sensor, research) keep the v0.1 quarantine → attestation path. The design is **objective where possible, attested where not**.
- **Known limit, documented:** a retrievability proof shows possession, not unique replication. One copy of the data could answer for several node identities. Per-node sealing (node-keyed encoding) is planned for v0.3.
- Compute (spot-check re-execution of deterministic workloads) follows in v0.3.
- **Tests:** a correct agent passes every challenge on a live testnet; an agent missing chunks fails at the expected rate; replayed proofs from earlier challenges are rejected; the challenge seed can't be predicted before its block is finalised.

## Q: quantum resource class on real hardware (IBM Quantum + Q-CTRL Fire Opal)

The team has access to IBM quantum hardware; Q-CTRL (q-ctrl.com) is the reference for performance management. This track makes quantum execution a first-class DePIN resource that can be tested end to end on real QPUs.

**What can honestly be proven.** On today's noisy hardware nobody can cheaply and trustlessly prove *that* a quantum device produced a result: classically verifiable circuits (Clifford, mirror, small) can also be classically simulated, and circuits that are hard to simulate can't be checked classically at scale. So Tessarq separates two claims and labels each with ThinLine discipline:

| Claim | How Tessarq checks it | Label ceiling |
|---|---|---|
| **The result is correct** | Deterministic on-chain verification for verifiable circuit classes (below) | `verified_implementation` |
| **It ran on the claimed QPU** | Provider provenance: IBM job ID, backend and calibration snapshot, attested by validators with API access; stake-backed and slashable | `preliminary` until trustless proofs mature |
| **The hardware is quantum** (trustless) | Proof-of-quantumness protocols (computational Bell test / trapdoor claw-free), run as research experiments | `hypothetical` → `empirically_supported` as hardware allows |

**Components:**
- **Q1 On-chain protocol.** `QuantumJob { circuit commitment (OpenQASM 3 hash), class, qubits, shots, backend constraint, payment }`. The payment is burned under burn-and-release. `QuantumResult { counts, provider job id, backend, calibration hash, execution metadata }` is submitted by the executing operator, who must meet the stake tier `quantum_tier_min_bond`.
- **Q2 Deterministic verifiers (Rust, on-chain):**
  - *Mirror/benchmark circuits:* the ideal output bitstring is known, so success probability is computed from the counts. This verifies execution quality at any width.
  - *Clifford circuits:* a stabilizer-tableau simulator (Aaronson–Gottesman, integer arithmetic) checks the support and expectation values of 100+ qubit results in polynomial time.
  - *Small general circuits (about ≤ 12 qubits):* fixed-point state-vector simulation and a Hellinger-fidelity threshold.
  - Anything else goes through the attested path.
- **Q3 `tessarq-agent` quantum adapter (Python sidecar).**
  - Executes jobs on IBM Quantum through Qiskit Runtime, with optional **Q-CTRL Fire Opal** error suppression. That gives measurably higher fidelity, so higher verified success rates, so more rewards.
  - Credentials come only from the operator's environment (IBM token, Q-CTRL key) and never go on-chain or in config files.
  - A local simulator backend (Aer) gives identical CI coverage without hardware.
- **Q4 Proof-of-quantumness research experiment.** A small-scale computational-Bell-test protocol run on IBM hardware, with results anchored as ThinLine experiment records. This is where the "the hardware is quantum" claim can grow as QPUs improve.
- **Tests:**
  - CI: the full job lifecycle on the Aer simulator.
  - **Opt-in hardware test** (`TESSARQ_QUANTUM_HARDWARE=1`): a mirror-circuit batch runs on a real IBM backend, with and without Fire Opal, is verified on-chain and releases rewards on a local testnet.
  - Fake-result and replayed-job-ID rejection.

## v0.2.0 release gates

1. All v0.1 tests plus the new per-theme adversarial suites pass; clippy runs with `-D warnings`; CI passes on Linux and Windows.
2. A 7-validator multi-process soak test runs for 24 h with random node kills, a governance parameter change, an upgrade-halt drill, a validator joining and leaving, and a slashed equivocator, with no fork and no stuck height.
3. At least one testnet validator and one `tessarq-agent` storage node run on a machine outside the development box. This is DePIN milestone M3 in miniature.
4. Docs updated: operator guide, validator guide, threat model, and the honest "not yet done" list.

## Open inputs

- **Access to `HMCP`, `ThinLine-3D` and `Civilisation-One-Data`.** These may shape the agent's resource adapters and the v0.3 ThinLine work. The fine-grained token needs Contents: Read on them.
- **Token economics.** Initial supply, inflation, fee split versus burn, and slashing fractions are placeholders until they are decided. They will ship as governance-controlled parameters.
