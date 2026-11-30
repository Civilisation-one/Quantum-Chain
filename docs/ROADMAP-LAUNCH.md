# CIV1 launch roadmap (crunch plan) and L1 evaluation

**Status:** proposal, 2026-09-25. **Team:** two developers, the project owner and Claude. There are no
other internal teams; see [Two-person team](#two-person-team-who-does-what). Week numbers start Monday 2026-09-28. Dates
are estimates; external audit availability is the main factor that can move them.

**Goal:** get CIV1 to a live, public mainnet as fast as is responsibly possible, without
shipping anything that's permanent and wrong (supply, genesis, key custody) or unrecoverable
(no upgrade path).

**Summary:**
- CIV1 is **already an L1** in the technical sense. The question is how to launch it as a *public, production* L1. Recommendation: **yes, stay a sovereign L1**. Launch in two steps: a **permissioned Mainnet Beta around week 12** (known validators, proof-of-authority), then **permissionless proof-of-stake around week 26**.
- Everything that can be cut from launch is cut and scheduled after it. What can't be cut: the audit, the tokenomics fixed at genesis, the upgrade mechanism, the state-performance fix, the liveness fix and key custody.

---

## Part 1: L1 evaluation

### Is CIV1 an L1?

Yes, technically. It has its own validators, its own BFT consensus with instant finality, its own
state and its own native token. It doesn't settle to, or borrow security from, any other chain.
The EVM contracts on Sepolia are an **anchoring and bridge layer**, not a settlement layer.

What it lacks is what makes an L1 **public and production-grade**: open validator entry
(staking), an upgrade path, network hardening, scale headroom, audits, and ecosystem tooling
(explorer, wallets, exchange integration).

### The alternatives

| Option | Post-quantum end to end? | DePIN-native transactions | Time to launch | Security bootstrap | Ecosystem and tooling |
|---|---|---|---|---|---|
| **A. Sovereign L1 (current path)** | **Yes.** ML-DSA-65 on every transaction, vote and node message | **Yes**, already built and tested | **Fastest.** The code exists | Must bootstrap its own validator set (PoA first, then PoS) | Must build its own (explorer, wallets) |
| B. Ethereum L2 / rollup | **No.** Settlement and bridges rely on ECDSA, and ML-DSA verification in the EVM is prohibitively expensive (see CONTRACTS.md) | Rewritten as Solidity contracts | Months (rewrite) | Inherits Ethereum's | Excellent |
| C. Cosmos SDK / CometBFT appchain | Only with custom key types; standard wallets and IBC tooling don't support ML-DSA | Rewritten as Go modules | Months (Go rewrite) | Own validators, as in A | Good, but mostly lost once keys are non-standard |
| D. Substrate / Polkadot parachain | **No** under shared security (relay-chain validators use sr25519) | Rewritten as FRAME pallets | Months | Shared (not post-quantum) | Good |
| E. Contracts on an existing L1 only | **No** | Contracts only; no native node lifecycle | Weeks | Inherited | Excellent |

**Recommendation: A.** CIV1's defining property is post-quantum security from the device
signature to the finalised receipt. Today that's only achievable on a chain that controls its
own signature scheme end to end. Every alternative either gives that up or costs months of
rewriting to end up in roughly the same position. CIV1 keeps the good parts of B and E anyway,
through **D10 checkpoint anchoring** and the **wTSRQ bridge**: Ethereum is used for public
auditability and liquidity, not for security.

### Measured feasibility (release build, this machine, 2026-09-25)

| Measurement | Result | What it means |
|---|---|---|
| ML-DSA-65 sign / verify | 0.14 ms / 0.19–0.24 ms | Signature CPU cost isn't a bottleneck |
| Transfer transaction size | **5,339 bytes** (ECDSA chains: ~110–250 B) | **Bandwidth is the binding constraint**, not CPU |
| Full block (500 transfers) | 2.6 MB | At ~1 block/s with naive full-mesh gossip, the proposer uploads 2.6 MB × peers per second: infeasible beyond a few validators |
| Validate a 500-tx block | 105–230 ms | Fine |
| Build a 500-tx block, 1k / 10k / 100k accounts | 110 ms / 186 ms / **2.7 s** | **Launch blocker**: the state is cloned for every trial transaction, so block build time grows with total state |
| Mempool admission per tx, 1k / 100k accounts | 0.42 ms / 9 ms | Same root cause (the per-trial clone) |

**Capacity for launch:** with `max_txs_per_block = 100` (~530 KB blocks) and ~1 s blocks, CIV1
handles **~100 tx/s (~8.6M tx/day)**. That's far more than the planned DePIN workload (13
builders plus an initial 300-member service), and not intended for DeFi-scale throughput. It
matches the chain's purpose.

**Update, 2026-11-30.** Measured again with `cargo run --release -p civ1-core --example bench`
(4 cores, rustc 1.100.1), before and after three changes: signatures that verified are remembered
instead of checked again at every step, a block validated as a proposal isn't executed a second
time when it is certified, and the state tree is updated once per block instead of once per
transaction. One block of 500 transfers, each from a different sender:

| Step | 1k accounts | 100k accounts | 1M accounts |
|---|---|---|---|
| Admit one transaction | 0.44 → 0.26 ms | 0.45 → 0.26 ms | 0.62 → 0.34 ms |
| Build the block (proposer) | 115 → 28 ms | 129 → 39 ms | 248 → 97 ms |
| Validate the proposal | 109 → 37 ms | 126 → 44 ms | 180 → 91 ms |
| Apply it once certified | 120 → 10 ms | 135 → 16 ms | 224 → 62 ms |
| Apply it on a node catching up | 118 → 70 ms | 133 → 100 ms | 234 → 190 ms |
| **A validator's work per block** (validate + apply) | 229 → 47 ms | 261 → 60 ms | 404 → 153 ms |
| **The proposer's work per block** (build + validate + apply) | 344 → 75 ms | 390 → 99 ms | 652 → 250 ms |

Before, each transaction's signature was verified four or five times on every node (twice at
admission, then at build, validation and commit); now once. Signing (0.65 ms), verifying
(0.18 ms) and the transfer size (5,340 bytes) are unchanged: they are properties of ML-DSA-65.
Fat LTO and one codegen unit were tried and made no measurable difference, so the release profile
is unchanged. What remains at large state is copying the state once per block (the maps are not
persistent) and hashing each ~5 KB transaction several times; both have known fixes and neither
limits the launch configuration of 100 transactions per block. **Bandwidth is still the binding
constraint.**

**Design consequence for DePIN:** an on-chain heartbeat costs ~5.4 KB. 1,000 nodes beating every
20 s would be 50 tx/s, half of launch capacity. So heartbeats should use **minute-scale leases**
(e.g. a 10-minute lease renewed every 3 minutes). Anything finer-grained should be aggregated
off-chain and checkpointed. This is recorded in the Developer 8 plan (task 8.27).

### Honest caveats

- **Economic security of proof-of-stake is bounded by the value staked.** A new token with a small market cap is cheap to attack under pure PoS. That's why the plan launches as **PoA with reputable, identified validators** and moves to PoS only once staked value is meaningful.
- **Only one client implementation exists.** A bug in `civ1-core` is a bug in the whole network. Mitigations: an external audit, the adversarial simulation suites, and a tested upgrade path.
- **The `ml-dsa` crate is unaudited** (its own README says so). Before mainnet, either get it audited or switch to an audited ML-DSA implementation behind the existing `crypto.rs` interface (for example, evaluate `aws-lc-rs`).
- **"Quantum" means quantum-resistant.** CIV1 doesn't run on quantum hardware. Quantum computers enter as a **DePIN resource class** (the Q track: IBM Quantum + Q-CTRL). Marketing must not claim more.
- **"AI" means deterministic, auditable assessment.** The on-chain recogniser is a deterministic rule engine. Non-deterministic ML inference can't be part of consensus. AI and ML workloads enter as **verifiable compute contributions** labelled with ThinLine evidence levels.
- **Token issuance has legal and regulatory implications.** Get legal review before mainnet genesis; this document is not legal advice.

---

## Part 2: The crunch roadmap

### Two-person team: who does what

We build everything the chain needs ourselves. The split follows what each of us can actually do:

| Claude builds (code, tests, docs, infrastructure-as-code) | The owner does (needs a human, credentials, money or outside parties) |
|---|---|
| All protocol, node, agent, contract, explorer and tooling code, each change with adversarial tests | Review and approve each protocol change; make the product and economic decisions |
| Deployment scripts, configs, monitoring dashboards, runbooks | Provision servers and cloud accounts; hold credentials; run long soak tests |
| Genesis tooling and the ceremony procedure | Run the ceremony; generate and hold keys on your own machines |
| Audit preparation: scope document, threat model, test evidence | Commission and pay for the external audit |
| Validator onboarding kit (guide, configs, checklist) | Recruit the independent validator operators |
| Legal-question list and technical facts for counsel | Legal review of the token |
| `civ1-agent` software and a hardware bring-up guide | Deploy at least one physical DePIN device |

**Outreach materials (ready to send):** [audit package](launch/audit-package.md) · [validator onboarding](launch/validator-onboarding.md) · [questions for legal counsel](launch/legal-questions.md).

**What two people can't do alone, whatever the effort:**
- **An audit of our own code is not an external audit.** My reviews and the test suites are strong internal controls, but mainnet trust needs an independent auditor.
- **A network run only by us is centralised.** The testnet can run on our own servers in several regions. The Mainnet Beta needs independent validator operators.
- **Keys and legal sign-off must be human-held.**

**Effect on the schedule:** with one builder, the Sprint 1 tracks run **in sequence, not in
parallel**, so engineering takes about 6 weeks instead of 4. The outside dependencies (audit
slot, validator recruitment, legal review) run alongside and are usually the real critical path.
The revised targets are **Mainnet Beta around week 12 (2026-12-21)** and **permissionless L1
around week 26 (2027-03-29)**.

### Launch scope: what's in, what's cut

| In the Mainnet Beta (must have) | Cut from launch, scheduled after |
|---|---|
| Protocol versioning and height-scheduled upgrades, scheduled by validator-quorum signals (F1) ✅ | On-chain governance for parameter changes and text proposals (F2) |
| Tokenomics in code: 1B fixed supply, allocations, vesting locks, fee split, quadratic burn to the 850M floor, rewards pool (no minting) | Staking, delegation, slashing (A): Beta is PoA |
| State performance: no full state clone per trial transaction; persistent state snapshots ✅ | State sync from peers' snapshots; block-log pruning |
| Liveness fix for the crash-and-restart stall ✅ | Hybrid post-quantum encrypted P2P (B); Beta uses an authenticated validator mesh over WireGuard |
| Authenticated validator P2P identity; RPC rate limits; public RPC on separate full nodes | Storage proofs (C), quantum jobs (Q) |
| Bandwidth: compact block propagation ✅, or a launch cap of 100 tx/block | A rich explorer and SDKs (launch with a minimal read-only explorer) |
| DePIN first slice 8.01–8.10 (Developer 8) | DePIN P1/P2 (topology, bounded jobs) |
| Validator key custody (encrypted keystore or remote signer) | HSM integration for every validator |
| D10 checkpoint anchoring of CIV1 headers to Ethereum | Trust-minimised (ZK) bridge |
| External audit of `civ1-core` + contracts, with findings fixed | wTSRQ on Ethereum mainnet (after the bridge committee and audit) |

### Timeline

```
Week   0    1    2    3    4    5    6    7    8    9   10   11   12  ...  26
       ├─S0─┤
       ├──────── S1: launch-blocking engineering (in sequence) ─┤
       ├─ audit booked ──────────── audit in progress ───────────────┤
                                     ├──── S2: public testnet ──────────┤
                                                        ├─ rehearsals ─┤
                                                                       ◆ Mainnet Beta (PoA)
                                                                        ├── S4 ──◆ v1.0 (PoS)
```

#### Sprint 0: freeze and de-risk (week 0, 2026-09-28)

- [ ] **Book the external audit this week.** It's the critical path, with a typical 4–8-week lead time. Scope: `civ1-core` (consensus, state machine, crypto usage), `civ1-node` P2P, and the three contracts. **Ready to send:** shortlist, request text and quote checklist in [launch/audit-outreach.md](launch/audit-outreach.md); owner sends.
- [x] Root-cause the e2e crash-and-restart liveness stall; add a `Sim` regression seed. **Done 2026-09-25**: two consensus bugs (proposer schedule and valid-block re-proposal check), both fixed with regression tests; the Byzantine sweep passes 64 seeds.
- [ ] Decide the open tokenomics items: the developer and platform account addresses, key-rotation policy, and a **size-based fee** (every transaction is ≥ 5 KB).
- [ ] Write the genesis ceremony plan: who generates which keys where, and how the genesis hash is verified independently.
- [x] **Decide the final name** (see [Naming](#naming)). A rename changes signing contexts and hash domains (`civ1/tx/v1` …), crate and binary names, and the Sepolia wTSRQ token name. It must land **before** any of the protocol work below, and long before genesis. **Done:** CIV1, commit `9a94a70`; trademark, domain and ticker checks are still open.
- [ ] Owner: start recruiting **7–10 Beta validator operators** (independent organisations on separate infrastructure). Claude: validator onboarding kit.
- [ ] Start legal review of token issuance.

#### Sprint 1: launch-blocking engineering (weeks 1–6)

Built by Claude, **in this order** (each depends on or de-risks the next), reviewed by the owner.

| Order | Track | Deliverable | Owner's part | Done when |
|---|---|---|---|---|
| 1 | **T1 Upgrades** ✅ done (see below) | `protocol_version` in the header; height-scheduled activation; clean halt on an unknown version | Review; run the upgrade drill on two machines | Multi-process drill: an old binary halts at the upgrade height; the new one continues |
| 2 | **T3 State performance** ✅ (phases A, B and snapshots) | Journaled or overlay state for trial execution (no full clone); cached leaf hashes; state snapshot on disk | Review the differential-test results | 500-tx block builds in < 200 ms at 1M accounts; restart without full replay |
| 3 | **T2 Tokenomics** ✅ (placeholder recipients) | Genesis allocations and vesting locks; fee split 30/13/57 with quadratic burn; 850M floor; DePIN rewards paid from the pool; `Σ balances + pools = supply` invariant | Final allocation addresses; confirm the fee table | Invariant tests on every block of a randomised sweep; the fee table from TOKENOMICS.md reproduced exactly |
| 4 | **T4 Network hardening** (first slice ✅) | ML-DSA-authenticated validator handshake (`node_id@host:port`); per-message size limits; RPC rate limiting; per-sender mempool caps | Review the handshake design | A flood peer is throttled; a wrong identity is rejected; the testnet keeps finalising |
| 5 | **T5 Bandwidth** ✅ | Compact block propagation (proposals carry tx hashes; peers fill them from their mempools), or ship with 100 tx/block | — | Proposer upload per block below 10% of its full size on a warm mempool |
| 6 | **T6 DePIN first slice** (software ✅; physical node open) | Developer 8's 8.01–8.10: node classes, public audit projection, heartbeat receipt proofs, `civ1-agent` heartbeat loop with restart recovery | Confirm the node classes (centre / country / member / observer); run one physical node | See [team/developer-8.md](team/developer-8.md) |
| 7 | **T7 Key custody** (encrypted keystore ✅) | Encrypted validator keystore or remote-signer protocol; operator key kept off the device | Choose keystore vs remote signer; hold the keys | No plaintext seeds on validator hosts |
| 8 | **T8 Anchoring** | Relayer that anchors `(height, block hash, state root)` into D10 every N blocks | Fund the anchor relayer's Sepolia account | Any Beta block can be checked against an Ethereum anchor |
| 9 | **T9 Contracts ops** | Admin roles to a multisig; bridge committee; Etherscan verification (the DEPLOYMENTS.md pending list) | Create the multisig; hold its keys | All pending items in DEPLOYMENTS.md closed |
| 10 | **T10 Public surface** (minimal explorer ✅) | Minimal read-only explorer (blocks, accounts, nodes, receipts); public RPC full nodes | Provision public RPC hosts and a domain | Explorer shows live testnet data |

**T1 status (2026-09-25): done.** Headers carry `protocol_version`. Upgrades are scheduled on-chain
when >2/3 of validator power signals the same `{version, activation_height}` (or cancelled the
same way), activate at exactly that height on every replica, and old binaries halt cleanly
instead of forking. Covered by `tests/upgrades.rs` (5 tests) and a 4-process drill in
`e2e_testnet`. The drill still needs rerunning on two separate machines (owner's part).

**T3 status (2026-09-25): phase A done.** Block building and admission apply transactions in place
(atomicity enforced by a randomized property test) instead of copying the state per trial:
500-tx block build 2.2 s → 208 ms at 100k accounts, 22.5 s → 1.2 s at 1M.
**Phase B done:** the state root is now a canonical sparse Merkle tree updated per written key
(state root 1.1 s → 37 µs at 1M accounts), and receipt proofs are sparse-Merkle paths. At 1M
accounts a 500-tx block builds in 211 ms and validates in 203 ms, essentially the < 200 ms target.
What's left is ~95 ms of post-quantum signature checks and ~68 ms for one state copy; both have
known fixes (parallel signature verification; persistent maps). **Snapshots done:** a checksummed
state snapshot is written atomically every 1,000 blocks (configurable), off the event loop. At
start-up the node resumes from it after checking it against the block log (hash links back to
genesis; the certified state root, validator set and last certificate) and re-executes only the
blocks after it; a bad snapshot falls back to full replay. At 1M accounts: 49 MB, ~2.8 s to load,
~46 ms of chain-lock time to take. Tested by `tests/snapshots.rs` (round trip, resume equals full
replay, corrupt and mismatched snapshots refused) and in `e2e_testnet` (restart from a snapshot
with a valid receipt proof afterwards; a corrupt snapshot falls back to full replay). Deferred:
state sync from peers' snapshots and block-log pruning. **Memory fix (2026-09-25):** nodes now keep only recent blocks in memory (`blocks_in_memory`, default 1,000) and stream the log from disk at start-up, serving older blocks to RPC and syncing peers from the log. Before this, every block stayed in memory, so an idle node grew by gigabytes a day.

**T2 status (2026-09-25): done, with placeholder recipients.** 1B CIV1 fixed supply (9 decimals)
and genesis allocation enforced; developer and platform vesting; keyless protocol accounts for
pools and reserves; fees split per block (30/13/57, quadratic burn to the 850M floor, insurance
3%); DePIN rewards from the pool. Tested by a reproduction of the TOKENOMICS.md table and
randomized supply-conservation checks, and verified live. Still open: final recipient addresses,
validator emissions, burn-and-release, fee market.

**T4 status (2026-09-25): first slice done.** Authenticated handshake (ML-DSA over fresh
nonces, context `civ1/p2p/handshake/v1`), `validators_only` peer policy with `trusted_peers`,
`node_id@host:port` identity pinning, handshake deadline, per-connection rate budget, per-IP RPC
rate limits, a 64-per-sender mempool cap, and byte-bounded sync replies (fixes batches that could
exceed the frame limit). Tested by unit tests and a 6-process admission test. Remaining: misbehaviour
scoring and bans, fee-priority eviction; transport encryption is track B.

**T5 status (2026-09-25): done.** Proposals travel compact: header, parent commit, signature
and transaction hashes. Peers verify the signature and that the hashes match the header's
`tx_root` before fetching anything, rebuild the block from their mempools and recently seen
blocks, and fetch only what's missing (`GetTxs`/`Txs`). The engine is unchanged and still
validates every rebuilt block in full. P2P version 2. A 500-transfer proposal is ~2% of its full
~2.6 MB; this also shrinks the once-a-second proposal regossip. Tested by unit tests (size,
verification before fetch, local rebuild, partial and wrong fetch answers, re-proposals of known
blocks, bounds) and in `e2e_testnet` (every node rebuilds proposals from its mempool; three
transfer bursts save more than their size per peer). Transactions themselves are still gossiped
once per peer (~5.3 KB each), and the parent commit is still sent in full with every proposal.

**T6 status (2026-09-25): software done; the physical node is open.** On-chain `node_class`
(centre / country / member / observer, a proposed taxonomy awaiting the owner's confirmation)
and a `simulated` flag, both signed by the node key; the public node view without operator data
(`GET /node/{id}`); light-client node-record proofs with the last heartbeat receipt
(`GET /node/{id}/proof`, `civ1 verify-node`); a two-step device enrolment
(`enroll-request` on the device, `enroll-submit` by the operator); and `civ1-agent`, which
keeps the lease alive paying from the node's own account (no operator key on the device), with
RPC failover, a pinned genesis, restart recovery and a final exit on revocation. Systemd unit and
device bring-up guide in `deploy/agent/`. Tested by a centre/country/member slice in
`depin_lifecycle` and the agent in `e2e_testnet`. **Owner's part:** confirm the node classes,
sign off the public field list, and run one physical node with `deploy/agent/README.md`.

**Item 3 status (2026-09-25): Testnet-0 tooling done.** Encrypted validator keys (Argon2id +
XChaCha20-Poly1305, `keygen --encrypt`, `key-encrypt`, `key_password_file`); `civ1 genesis`
builds a multi-machine genesis from exported public keys (`export-pubkey`); a minimal read-only
explorer at `GET /explorer` with `GET /blocks`; a deploy kit (`deploy/`: runbook, install script,
hardened systemd unit that won't restart after an upgrade halt, exit status 3, WireGuard template);
CI publishes a Linux binary. **Waiting on the owner:** 4 Linux servers to run the runbook.

#### Sprint 2: public testnet (weeks 6–10)

- [ ] Testnet-1 with **≥ 7 validators**: our own servers in several regions first, then the recruited operators as they join. It runs the Beta genesis configuration.
- [ ] The v0.2 release gate adapted: a 24-hour soak with random node kills, an upgrade-halt drill and a full DePIN lifecycle, with no fork and no stuck height.
- [ ] At least one physical DePIN node (not simulated) running `civ1-agent` outside the dev environment.
- [ ] A public bug bounty for testnet (a scope and payout table).
- [ ] Fix all audit findings as they arrive; re-audit the fixes.
- [ ] Incident runbook, monitoring and alerting (Claude writes; owner is on call).

#### Sprint 3: genesis rehearsals (weeks 10–12)

- [ ] Two full genesis rehearsals with the real Beta validators: key generation on their own machines, independent genesis-hash verification, and simultaneous start.
- [ ] A go/no-go review against the gates below.

#### ◆ Mainnet Beta (week 12, target 2026-12-21)

**Go/no-go gates (every one must be true):**
1. The external audit is complete and all critical and high findings are fixed and re-verified.
2. T1–T5 and T7 are done; the upgrade drill has been rehearsed on testnet.
3. The testnet soak has passed twice with no fork or stall (the known liveness stall is root-caused and fixed).
4. The tokenomics invariants hold over the whole testnet history.
5. The genesis has been rehearsed twice, and every validator has independently verified the genesis hash.
6. Incident runbook, on-call rota and a tested rollback-by-upgrade procedure are in place.
7. Legal review is complete.

**The Beta runs with:** 7–10 identified validators (PoA), 100 tx/block, transfers plus the full
DePIN lifecycle, rewards from the pool, burn live, D10 checkpoint anchoring, and wTSRQ on Sepolia
only.

#### Sprint 4: permissionless L1 v1.0 (weeks 12–26, target ~2027-03-29)

| Order | Item | Why this order |
|---|---|---|
| 1 | On-chain governance for parameters (F2) | Parameter changes stop needing a release plus an upgrade |
| 2 | Staking, delegation, slashing with delegator protection (A) | Opens validator entry; needs F for safe rollout |
| 3 | Hybrid PQ encrypted P2P (B) | Replaces the WireGuard mesh as validators become open |
| 4 | Light clients across validator-set changes | Receipts stay verifiable once the set rotates |
| 5 | Storage proofs (C), then the quantum class (Q) | The first objectively verified DePIN rewards |
| 6 | wTSRQ on Ethereum mainnet | Only after a bridge-committee audit |

### Top risks

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Audit slot not available in time | High | Beta slips | Book in week 0; the scope list is ready; move the date rather than launch unaudited |
| The state-performance rewrite (T3) introduces consensus bugs | Medium | Chain halt or fork | Differential testing: old vs new state on randomised histories must give identical roots |
| ~~The liveness stall is a consensus bug~~ | Resolved | It was: two bugs, now fixed | Keep running many-seed sweeps after any consensus change |
| Bandwidth limits with real validators on the WAN | Medium | Slow blocks | Launch cap of 100 tx/block; compact blocks (T5) |
| Tokenomics code error (permanent) | Low | Unfixable supply error | Invariant tests; audit scope; the genesis rehearsals check the allocation table |
| Key compromise at a validator | Low–medium | Double-signing (not punished in PoA) | Key custody (T7); rotation needs an upgrade; PoA partners are identified and contractually bound |
| Two-person team: one builder, one reviewer and operator | High | Scope slips; owner review becomes the bottleneck | The cut list is binding; tracks run in strict order; small reviewable commits; weekly go/no-go |
| No independent validators recruited in time | Medium | A Beta run only by us is centralised | Start recruiting in week 0; delay the Beta rather than launch with only our own nodes |

## Naming

The earlier working name "QMC / Quantum-Chain" and the proposed "Quantumina" both lean on
*quantum*. That word is crowded in crypto (QuantumCoin, Quantum/QUA, QANplatform, Qtum and
others). It also suggests the chain runs on quantum hardware, which is exactly the over-claim
this project avoids. Candidates checked by web search on 2026-09-25:

| Name | Meaning | Collision check |
|---|---|---|
| **CIV1** | *tessera* (a mosaic tile: every node is one tile of the mesh) + *q* | No results found |
| **Qelvara** | *q* + *velar* ("to keep vigil"): a network that keeps watch over its nodes | No results found |
| Quantumina | quantum + lumina | No direct collision; crowded "quantum" field |
| ~~Veritice~~ | verity + lattice | Too close to the Veritise (VTS) token |
| ~~Latticeum~~ | lattice cryptography | "Lattica" is an existing post-quantum cryptocurrency |
| ~~Tessera~~ | mosaic tile | Used by existing crypto projects |

Before committing to a name: check trademarks in the target markets, domain availability and
ticker availability on major listing sites.
