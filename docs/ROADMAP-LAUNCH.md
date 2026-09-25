# QMC launch roadmap (crunch plan) and L1 evaluation

**Status:** proposal for team review, 2026-09-25. Week numbers start Monday 2026-09-28. Dates
are estimates; external audit availability is the main factor that can move them.

**Goal:** get QMC to a live, public mainnet as fast as is responsibly possible, without
shipping anything that's permanent and wrong (supply, genesis, key custody) or unrecoverable
(no upgrade path).

**Summary:**
- QMC is **already an L1** in the technical sense. The question is how to launch it as a *public, production* L1. Recommendation: **yes, stay a sovereign L1**. Launch in two steps: a **permissioned Mainnet Beta around week 10** (known validators, proof-of-authority), then **permissionless proof-of-stake around week 24**.
- Everything that can be cut from launch is cut and scheduled after it. What can't be cut: the audit, the tokenomics fixed at genesis, the upgrade mechanism, the state-performance fix, the liveness fix and key custody.

---

## Part 1: L1 evaluation

### Is QMC an L1?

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

**Recommendation: A.** QMC's defining property is post-quantum security from the device
signature to the finalised receipt. Today that's only achievable on a chain that controls its
own signature scheme end to end. Every alternative either gives that up or costs months of
rewriting to end up in roughly the same position. QMC keeps the good parts of B and E anyway,
through **D10 checkpoint anchoring** and the **wQMC bridge**: Ethereum is used for public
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

**Capacity for launch:** with `max_txs_per_block = 100` (~530 KB blocks) and ~1 s blocks, QMC
handles **~100 tx/s (~8.6M tx/day)**. That's far more than the planned DePIN workload (13
builders plus an initial 300-member service), and not intended for DeFi-scale throughput. It
matches the chain's purpose.

**Design consequence for DePIN:** an on-chain heartbeat costs ~5.4 KB. 1,000 nodes beating every
20 s would be 50 tx/s, half of launch capacity. So heartbeats should use **minute-scale leases**
(e.g. a 10-minute lease renewed every 3 minutes). Anything finer-grained should be aggregated
off-chain and checkpointed. This is recorded in the Developer 8 plan (task 8.27).

### Honest caveats

- **Economic security of proof-of-stake is bounded by the value staked.** A new token with a small market cap is cheap to attack under pure PoS. That's why the plan launches as **PoA with reputable, identified validators** and moves to PoS only once staked value is meaningful.
- **Only one client implementation exists.** A bug in `qmc-core` is a bug in the whole network. Mitigations: an external audit, the adversarial simulation suites, and a tested upgrade path.
- **The `ml-dsa` crate is unaudited** (its own README says so). Before mainnet, either get it audited or switch to an audited ML-DSA implementation behind the existing `crypto.rs` interface (for example, evaluate `aws-lc-rs`).
- **"Quantum" means quantum-resistant.** QMC doesn't run on quantum hardware. Quantum computers enter as a **DePIN resource class** (the Q track: IBM Quantum + Q-CTRL). Marketing must not claim more.
- **"AI" means deterministic, auditable assessment.** The on-chain recogniser is a deterministic rule engine. Non-deterministic ML inference can't be part of consensus. AI and ML workloads enter as **verifiable compute contributions** labelled with ThinLine evidence levels.
- **Token issuance has legal and regulatory implications.** Get legal review before mainnet genesis; this document is not legal advice.

---

## Part 2: The crunch roadmap

### Launch scope: what's in, what's cut

| In the Mainnet Beta (must have) | Cut from launch, scheduled after |
|---|---|
| Protocol versioning and height-scheduled upgrades (F1, without on-chain voting) | On-chain governance voting (upgrades are coordinated by the validator multisig at launch) |
| Tokenomics in code: 1B fixed supply, allocations, vesting locks, fee split, quadratic burn to the 850M floor, rewards pool (no minting) | Staking, delegation, slashing (A): Beta is PoA |
| State performance: no full state clone per trial transaction; persistent state snapshots | Sparse Merkle tree, state sync from snapshots |
| Liveness fix for the crash-and-restart stall | Hybrid post-quantum encrypted P2P (B); Beta uses an authenticated validator mesh over WireGuard |
| Authenticated validator P2P identity; RPC rate limits; public RPC on separate full nodes | Storage proofs (C), quantum jobs (Q) |
| Bandwidth: compact block propagation, or a launch cap of 100 tx/block | A rich explorer and SDKs (launch with a minimal read-only explorer) |
| DePIN first slice 8.01–8.10 (Developer 8) | DePIN P1/P2 (topology, bounded jobs) |
| Validator key custody (encrypted keystore or remote signer) | HSM integration for every validator |
| D10 checkpoint anchoring of QMC headers to Ethereum | Trust-minimised (ZK) bridge |
| External audit of `qmc-core` + contracts, with findings fixed | wQMC on Ethereum mainnet (after the bridge committee and audit) |

### Timeline

```
Week   0    1    2    3    4    5    6    7    8    9   10  ...  16  ...  24
       ├─S0─┤
       ├──────── S1: launch-blocking engineering ─┤
       ├─ audit booked ──────── audit in progress ────────┤
                           ├──── S2: public testnet ────────────┤
                                         ├── genesis rehearsals ─┤
                                                         ◆ Mainnet Beta (PoA)
                                                              ├─── S4: permissionless L1 ───◆ v1.0 (PoS)
```

#### Sprint 0: freeze and de-risk (week 0, 2026-09-28)

- [ ] **Book the external audit this week.** It's the critical path, with a typical 4–8-week lead time. Scope: `qmc-core` (consensus, state machine, crypto usage), `qmc-node` P2P, and the three contracts.
- [ ] Root-cause the e2e crash-and-restart liveness stall; add a `Sim` regression seed.
- [ ] Decide the open tokenomics items: the developer and platform account addresses, key-rotation policy, and a **size-based fee** (every transaction is ≥ 5 KB).
- [ ] Write the genesis ceremony plan: who generates which keys where, and how the genesis hash is verified independently.
- [ ] Recruit **7–10 Beta validator operators** (partner organisations on separate infrastructure).
- [ ] Start legal review of token issuance.

#### Sprint 1: launch-blocking engineering (weeks 1–4)

Run in parallel. Owners are proposed by role, and the team should confirm them.

| Track | Deliverable | Proposed owner | Done when |
|---|---|---|---|
| **T1 Upgrades** | `protocol_version` in the header; height-scheduled activation; clean halt on an unknown version | core | Multi-process drill: an old binary halts at the upgrade height; the new one continues |
| **T2 Tokenomics** | Genesis allocations and vesting locks; fee split 30/13/57 with quadratic burn; 850M floor; DePIN rewards paid from the pool; `Σ balances + pools = supply` invariant | core | Invariant tests on every block of a randomised sweep; the fee table from TOKENOMICS.md reproduced exactly |
| **T3 State performance** | Journaled or overlay state for trial execution (no full clone); cached leaf hashes; state snapshot on disk | core | 500-tx block builds in < 200 ms at 1M accounts; restart without full replay |
| **T4 Network hardening** | ML-DSA-authenticated validator handshake (`node_id@host:port`); per-message size limits; RPC rate limiting; per-sender mempool caps | Dev 9 review + core | A flood peer is throttled; a wrong identity is rejected; the testnet keeps finalising |
| **T5 Bandwidth** | Compact block propagation (proposals carry tx hashes; peers fill them from their mempools), or ship with 100 tx/block | core | Proposer upload per block below 10% of its full size on a warm mempool |
| **T6 DePIN first slice** | Developer 8's 8.01–8.10: node classes, public audit projection, heartbeat receipt proofs, `qmc-agent` heartbeat loop with restart recovery | **Dev 8** | See [team/developer-8.md](team/developer-8.md) |
| **T7 Key custody** | Encrypted validator keystore or remote-signer protocol; operator key kept off the device | Dev 9 | No plaintext seeds on validator hosts |
| **T8 Anchoring** | Relayer that anchors `(height, block hash, state root)` into D10 every N blocks | Dev 8 / Dev 11 | Any Beta block can be checked against an Ethereum anchor |
| **T9 Contracts ops** | Admin roles to a multisig; bridge committee; Etherscan verification (the DEPLOYMENTS.md pending list) | contracts | All pending items in DEPLOYMENTS.md closed |
| **T10 Public surface** | Minimal read-only explorer (blocks, accounts, nodes, receipts); public RPC full nodes | Dev 2 / Dev 3 | Explorer shows live testnet data |

#### Sprint 2: public testnet (weeks 4–8)

- [ ] Testnet-1 with **≥ 7 validators on independent infrastructure**, running the Beta genesis configuration.
- [ ] The v0.2 release gate adapted: a 24-hour soak with random node kills, an upgrade-halt drill and a full DePIN lifecycle, with no fork and no stuck height.
- [ ] At least one physical DePIN node (not simulated) running `qmc-agent` outside the dev environment.
- [ ] A public bug bounty for testnet (a scope and payout table).
- [ ] Fix all audit findings as they arrive; re-audit the fixes.
- [ ] Incident runbook, monitoring and alerting (Dev 11).

#### Sprint 3: genesis rehearsals (weeks 8–10)

- [ ] Two full genesis rehearsals with the real Beta validators: key generation on their own machines, independent genesis-hash verification, and simultaneous start.
- [ ] A go/no-go review against the gates below.

#### ◆ Mainnet Beta (week 10, target 2026-12-07)

**Go/no-go gates (every one must be true):**
1. The external audit is complete and all critical and high findings are fixed and re-verified.
2. T1–T5 and T7 are done; the upgrade drill has been rehearsed on testnet.
3. The testnet soak has passed twice with no fork or stall, and the liveness stall is root-caused.
4. The tokenomics invariants hold over the whole testnet history.
5. The genesis has been rehearsed twice, and every validator has independently verified the genesis hash.
6. Incident runbook, on-call rota and a tested rollback-by-upgrade procedure are in place.
7. Legal review is complete.

**The Beta runs with:** 7–10 identified validators (PoA), 100 tx/block, transfers plus the full
DePIN lifecycle, rewards from the pool, burn live, D10 checkpoint anchoring, and wQMC on Sepolia
only.

#### Sprint 4: permissionless L1 v1.0 (weeks 10–24, target ~2027-03-15)

| Order | Item | Why this order |
|---|---|---|
| 1 | On-chain governance (F2) | Upgrades stop depending on an off-chain multisig |
| 2 | Staking, delegation, slashing with delegator protection (A) | Opens validator entry; needs F for safe rollout |
| 3 | Hybrid PQ encrypted P2P (B) | Replaces the WireGuard mesh as validators become open |
| 4 | Light clients across validator-set changes | Receipts stay verifiable once the set rotates |
| 5 | Storage proofs (C), then the quantum class (Q) | The first objectively verified DePIN rewards |
| 6 | wQMC on Ethereum mainnet | Only after a bridge-committee audit |

### Top risks

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Audit slot not available in time | High | Beta slips | Book in week 0; the scope list is ready; move the date rather than launch unaudited |
| The state-performance rewrite (T3) introduces consensus bugs | Medium | Chain halt or fork | Differential testing: old vs new state on randomised histories must give identical roots |
| The liveness stall is a consensus bug | Medium | Halts under crashes | Top priority in S0; `Sim` sweep with crash-and-restart schedules |
| Bandwidth limits with real validators on the WAN | Medium | Slow blocks | Launch cap of 100 tx/block; compact blocks (T5) |
| Tokenomics code error (permanent) | Low | Unfixable supply error | Invariant tests; audit scope; the genesis rehearsals check the allocation table |
| Key compromise at a validator | Low–medium | Double-signing (not punished in PoA) | Key custody (T7); rotation needs an upgrade; PoA partners are identified and contractually bound |
| Team capacity (13 developers across many tracks) | High | Scope slips | The cut list above is binding; weekly go/no-go on track status |
