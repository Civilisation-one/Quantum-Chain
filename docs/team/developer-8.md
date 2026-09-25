# Civilisation.One — Developer 8: DePIN & Distributed Systems Engineer

<p align="center"><strong>8 | Nodes with bounded authority on a post-quantum L1</strong><br>Build an auditable network of centre, country and member nodes on Tessarq.</p>

<p align="center">
  <a href="#mission"><img alt="Developer 8 mission" src="https://img.shields.io/badge/Developer%208-DePIN%20%26%20Nodes-1f6feb"></a>
  <a href="#task-board"><img alt="30 task board" src="https://img.shields.io/badge/Task%20Board-30%20Tasks-8250df"></a>
  <a href="#first-delivery-slice"><img alt="First delivery" src="https://img.shields.io/badge/First%20Delivery-Node%20Registry-2ea043"></a>
  <a href="#chain-foundation"><img alt="Tessarq L1" src="https://img.shields.io/badge/Chain-Tessarq%20L1%20%C2%B7%20ML--DSA--65-5a32a3"></a>
  <a href="#completion-controls"><img alt="Completion controls" src="https://img.shields.io/badge/Completion-Checklist-orange"></a>
</p>

> **Status:** active role. Some P0 tasks have code and tests on `main` and are in **REVIEW**
> (see [Evidence](#evidence-on-main)). None is ticked `[x]`, because closing a task needs the
> owning reviewer (Developer 9, Developer 0 or Developer 12) as well as evidence. The
> centre / country / member hierarchy is an architectural proposal; no country or member node is
> deployed yet.

## Navigation

[Mission](#mission) · [Chain foundation](#chain-foundation) · [Ownership](#ownership-and-boundaries) · [Task board](#task-board) · [First delivery](#first-delivery-slice) · [Node contract](#node-contract-on-tessarq) · [Capacity](#capacity-and-cost-model) · [Handoffs](#handoffs) · [Completion controls](#completion-controls)

## Mission

Developer 8 owns the **DePIN layer of Tessarq**: node registration, discovery, authenticated
heartbeats, status, bounded work and auditable telemetry. On Tessarq these are **native L1
transactions and consensus state**, not an application running on top. Every node message is
signed with a post-quantum key, every status is derived from finalised chain state, and every
receipt can be checked by a light client holding only `genesis.json`.

The first working journey:

**approved operator enrolls a node → node proves its registered identity → publishes a signed
heartbeat → public view shows safe status and a receipt → a stale or revoked node loses active
status**

```text
Operator-approved enrolment (EnrollNode, dual-signed ML-DSA)
                              ↓
              node identity = SHA3(node public key)
                              ↓
          signed Heartbeat → lease + health (consensus state)
                              ↓
   status_at(block time): pending · active · degraded · offline · revoked
                              ↓
        public audit projection + receipt (Merkle proof vs. certified state root)
                              ↓
   bounded jobs in later phases: compute · storage · sensor · AI · quantum
```

Developer 0 defines the Centre / Country / MirrorME Member / Body-Observer node model and the
governance boundaries. Developer 1 coordinates integration. Developer 2 owns the platform-facing
API. Developer 9 owns identity and cryptographic policy. Developer 11 operates the network.

## Chain foundation

What "L1, quantum-native, AI-based" means for this role, precisely. Keep claims within these
lines in code, docs and public material.

| Term | What it means on Tessarq | What it does **not** mean |
|---|---|---|
| **L1** | Own validators, own BFT consensus with instant finality (>2/3 power), own state and token. Ethereum (D10, wTSRQ) is used for anchoring and liquidity only. | Borrowed security from another chain |
| **Quantum-native** | (1) Post-quantum security end to end: ML-DSA-65 (FIPS 204) signs every transaction, vote and node message, each under its own context string; SHA3-256 everywhere. (2) Quantum computers as a **DePIN resource class** (the Q track: IBM Quantum + Q-CTRL), with results verified by deterministic on-chain verifiers where the circuit class allows. | That the chain runs on quantum hardware, or that "ran on a QPU" is trustlessly proven (it's labelled `preliminary` until proof-of-quantumness matures) |
| **AI-based** | Deterministic, auditable assessment in consensus: the fixed-point `MultiLayerRecogniser` rule layer scores sensor observations identically on every validator. AI and ML workloads are contributed as **verifiable compute**, with ThinLine evidence labels. | Non-deterministic model inference inside consensus, or AI output treated as proof. The recogniser is advisory; validators decide. |

Canonical references: [ARCHITECTURE.md](../ARCHITECTURE.md) · [ROADMAP-LAUNCH.md](../ROADMAP-LAUNCH.md) · [guide 4: DePIN lifecycle](../guides/intermediate/04-depin-node-lifecycle.md) · [guide 9: protocol internals](../guides/advanced/09-protocol-internals.md)

## Ownership and boundaries

| Developer 8 owns | Agreed interface with another owner |
|---|---|
| Node agent (`tessarq-agent`), the on-chain registry protocol (`EnrollNode`, `Heartbeat`, `RevokeNode`), discovery and the telemetry schema | Developer 2 owns the authenticated platform API and durable service contracts over Tessarq RPC |
| Status transitions, leases, work admission and the retry protocol | Developer 11 owns validator and node deployment, observability and recovery |
| The DePIN public audit event model (projection of on-chain records) | Developer 3 builds the public view and explorer; Developer 10 owns map and country reference data |
| Distributed failure tests: `Sim` adversarial suites and the multi-process testnet | Developer 12 independently verifies receipts and claims (light-client proofs) |
| Protocol-level proof of node identity (node-key signatures, context strings) | Developer 9 owns key issuance, revocation policy, the ML-DSA implementation choice and security requirements |

**Authority rule:** a node advertising capacity gets no permission to execute arbitrary work.
Identity, capability, authorisation and operation scope are separate checks, and each is
enforced **on-chain**, not only in the agent. Revocation or an expired lease denies new work.

**Chain rule:** anything that changes signed bytes, transaction encoding or state layout is a
protocol change. Follow [the core contribution rules](../guides/expert/11-contributing-to-the-core.md#the-consensus-safety-rules):
append enum variants, never reorder; validate before mutating; a new context string for each new
signed message.

## Task board

Link the issue or PR and the [completion evidence](#completion-controls) before marking `[x]`.
A status tag follows each task: `TODO`, `IN PROGRESS`, `REVIEW` (code and tests on `main`,
awaiting the reviewer) or `BLOCKED`.

### P0 — Registry, identity and status

- [ ] **8.01** Inventory existing DePIN, node and telemetry code; identify canonical repositories. — `IN PROGRESS`: Tessarq (`crates/tessarq-core`, `crates/tessarq-node`) is canonical for the chain-level registry. `HMCP`, `ThinLine-3D` and `Civilisation-One-Data` are still not accessible (token lacks Contents: Read).
- [ ] **8.02** Confirm node classes and allowed relationships with Developers 0 and 1. — `WAITING ON OWNER`: the proposed classes (centre, country, member, observer) are on-chain as a declared, permission-free field; the owner confirms or renames them before genesis. Allowed relationships between classes are not modelled yet.
- [ ] **8.03** Define node IDs, operator IDs, node classes, capabilities and registry states. — `IN PROGRESS`: node ID, operator, resource class, capability, `node_class`, a `simulated` flag and the five states exist on-chain. Missing: structured capabilities and permitted scopes (see [node contract](#node-contract-on-tessarq)).
- [ ] **8.04** Specify a versioned enrolment and identity-proof protocol with Developer 9. — `REVIEW`: dual-signed `EnrollNode` under context `tessarq/depin/enroll/v2` (v2 adds class and `simulated`), bound to the chain ID, with a two-step device flow (`enroll-request` / `enroll-submit`). Needs a written spec and sign-off.
- [ ] **8.05** Build a minimal node agent that registers only through an approved operator flow. — `REVIEW`: `tessarq-agent` (`crates/tessarq-node/src/bin/tessarq-agent.rs`): node-signed heartbeats paid from the node's own account, RPC failover, pinned genesis, restart recovery from chain state, exit status 4 on revocation; systemd unit and bring-up guide in `deploy/agent/`. Registration goes only through the operator's `enroll-submit`. Tested in `e2e_testnet`.
- [ ] **8.06** Implement authenticated heartbeat and status reporting with replay protection. — `REVIEW`: commits `7096c22`, `e08fe32`.
- [ ] **8.07** Model pending, active, degraded, offline and revoked status transitions. — `REVIEW`: `NodeRecord::status_at`, evaluated at finalised block time. Commit `7096c22`.
- [ ] **8.08** Persist node events and generate verifiable enrolment and heartbeat receipts. — `REVIEW`: events persist in the self-verifying `blocks.log`; each node record stores its last heartbeat receipt hash; `GET /node/{id}/proof` returns a `NodeProof` that `tessarq verify-node` checks from genesis alone.
- [ ] **8.09** Publish a privacy-filtered public audit projection and API contract. — `REVIEW`: `/node/{id}` returns `NodeView` (status as of a finalised block, class, simulated flag, lease, receipts; no operator account or public key). The chain itself stays public, so this limits display, not access. Needs owner sign-off on the field list.
- [ ] **8.10** Test rejected identity, duplicate enrolment, stale heartbeat and revocation. — `REVIEW`: `depin_lifecycle` (`enrollment_requires_node_key_and_is_unique`, `heartbeat_guards`, `heartbeat_lease_drives_node_status`, `contribution_guards`) `node_classes_public_view_and_node_proofs` (centre/country/member slice) and `e2e_testnet` (pending → active → offline across 4 processes; the agent through restart and revocation).

### P1 — Topology and bounded work

- [ ] **8.11** Add country-node metadata from a versioned geographic source without equating a map point with a live node. — `TODO`. Only a lease-backed `active` status counts as live.
- [ ] **8.12** Implement discovery by node class, capability, health and permitted scope. — `TODO`. Needs 8.03 fields and an indexed RPC query.
- [ ] **8.13** Define topology updates and node relationship changes as auditable events. — `TODO`. New transaction types, appended to `TxPayload`.
- [ ] **8.14** Introduce lease expiry and bounded clock-skew handling for node status. — `IN PROGRESS`: leases are bounded by `min_lease_ms..=max_lease_ms`; skew is bounded by `event_max_future_ms` (30 s) and `max_clock_drift_ms` (10 s); timestamps can't go backwards.
- [ ] **8.15** Define a versioned job envelope with payload size, memory, time and retry limits. — `TODO`. It covers the compute, AI and quantum job classes (joint with ROADMAP-v0.2 §Q1).
- [ ] **8.16** Add capability-based admission and per-hop resource checks before dispatch. — `TODO`.
- [ ] **8.17** Record job state transitions and an idempotent result receipt. — `TODO`. Reuse the quarantine → attestation → receipt pattern.
- [ ] **8.18** Handle worker disconnect, delayed acknowledgement and duplicate messages safely. — `TODO`.
- [ ] **8.19** Keep member-private work on approved nodes and prevent public telemetry from revealing its content. — `TODO`. On-chain stays commitments-only; raw evidence never goes on-chain.
- [ ] **8.20** Test a small simulated centre/country/member topology under churn and outages. — `TODO`. Extend the `Sim` harness; label simulated nodes as simulated.

### P2 — Operational scale and public evidence

- [ ] **8.21** Publish protocol compatibility rules for node-agent versions and rolling upgrades. — `IN PROGRESS`: chain-side versioning is done (launch track T1: `protocol_version` in headers, validator-quorum scheduled upgrades, clean halt). Agent-side version negotiation is TODO.
- [ ] **8.22** Add rate limits, backpressure and quotas for registration, telemetry and jobs. — `IN PROGRESS`: mempool admission now refuses failing transactions (`e08fe32`), and admission cost is linear (`cb78967`). Per-sender and per-node quotas are still TODO (launch track T4).
- [ ] **8.23** Measure accepted-on-time jobs, rejection causes, latency and resource saturation. — `TODO`.
- [ ] **8.24** Validate node-reported capacity against observed behaviour before trust increases. — `TODO`. Keep declared capacity separate from verified contribution records.
- [ ] **8.25** Test compromised/revoked credentials, replayed messages and false telemetry. — `IN PROGRESS`: replay, wrong-key, cross-chain and revoked cases are covered for enrolment, heartbeats and contributions. Compromised-key rotation is TODO.
- [ ] **8.26** Define audit event retention, correction records and public redaction with Developer 9. — `TODO`. On an append-only chain, corrections are new events, never rewrites.
- [ ] **8.27** Run capacity tests against an explicit workload model for 13 builders and an initial 300-member service. — `TODO`. See the [capacity model](#capacity-and-cost-model) below.
- [ ] **8.28** Document disaster recovery, node re-enrolment and key-rotation effects with Developer 11. — `TODO`. Revocation is final, so re-enrolment means a new node key.
- [ ] **8.29** Keep orbital/QVIREAX simulations separately labelled as research until independently validated. — `TODO`. Anchor them as ThinLine `ExperimentRecord`s, which can self-declare at most `preliminary`.
- [ ] **8.30** Deliver reproducible topology, protocol and audit verification evidence to Developers 0, 1 and 12. — `TODO`.

## First delivery slice

Complete **8.01–8.10** on a local Tessarq testnet (`tessarq testnet`, 4 validators) with a centre node,
one country node and one member node represented by test identities. Demonstrate enrolment,
heartbeat, status expiry, revocation and the privacy-filtered public audit record. Label any
simulated node visibly as simulated. Location or registered status must never be presented as
proof of deployed capacity.

| Checkpoint | Observable acceptance evidence on Tessarq | Today |
|---|---|---|
| Enrolment | Operator-signed `EnrollNode` transaction with the node's co-signature; node record in finalised state | ✅ in code and tests |
| Health | Valid heartbeats move the node `pending → active`; an expired lease shows `offline` at the next block time | ✅ in code, tests and e2e |
| Denial | Unknown, duplicate, revoked or replaying nodes are refused at submission with a reason, and can't renew active status | ✅ in code and tests |
| Audit | Public projection shows status, `status_as_of` and the receipt without private operator data | ✅ `NodeView` and `NodeProof` (8.08, 8.09); field list awaits owner sign-off |
| Recovery | Agent restart reconnects safely with the same scoped identity (sequence resumes from the chain) | ✅ `tessarq-agent`, tested through a restart in e2e (8.05) |
| Review | Versioned schema, test trace and node/event receipts linked | ⚠️ needs Developer 9 review and a spec document |
| Node classes | Centre, country and member test identities | ✅ on-chain, labelled simulated, in `depin_lifecycle`; the taxonomy awaits owner confirmation (8.02) |

## Node contract on Tessarq

The proposed message shape from the role brief, mapped field by field to what Tessarq stores today.
Additions must be appended to the encoding and reviewed as protocol changes.

| Proposed field | Tessarq today | Gap / plan |
|---|---|---|
| `node_id` | `NodeRecord.node_id` = `SHA3("tessarq/address/v1" ‖ ML-DSA public key)` | — |
| `operator_id_ref` | `NodeRecord.operator` (the enrolling account) | Privacy: hide or pseudonymise it in the public projection (8.09) |
| `node_class` | — | Add `NodeClass { Centre, Country, Member, Observer }` after Developer 0 accepts the taxonomy |
| `protocol_version` | Signature contexts are versioned (`…/v1`) | Block-level `protocol_version` (launch track T1); per-message version field for the agent |
| `identity_credential_ref` | `NodeRecord.public_key` (ML-DSA-65, 1,952 B) | Issuance and revocation policy from Developer 9 |
| `capabilities` | `capability`: one free-text string, 1–256 B, plus `resource` class | Structured list with a registry of allowed values |
| `permitted_scopes` | — | New field; checked on-chain at work admission (8.16) |
| `declared_capacity` | — | New, and kept **separate** from verified capacity |
| *(verified capacity)* | Accepted `ContributionRecord`s: quantity, label, validator attestations | The only source for "verified" |
| `observed_health` | `health: healthy \| degraded` | Richer telemetry off-chain, committed by hash |
| `sequence_number` | `heartbeat_sequence` (heartbeats), `last_sequence` (contributions) | — |
| `timestamp` | `last_heartbeat_ms` (never goes backwards) | — |
| `lease_expires_at` | `lease_expires_at_ms` | — |
| `status` | Derived: `status_at(last finalised block time)` | — |
| `signature_ref` | The node signature inside the finalised transaction (in the block) | Index it for audit lookups |
| `event_receipt_ref` | `last_heartbeat_receipt` (SHA3 of the heartbeat) | A light-client proof endpoint (8.08) |

Keep declared capacity distinct from verified capacity. A country capital in a dataset is a
geographic reference, not an active Country Node. Public audit records should show what was
observed, when, and its verification state. Corrections are new events, never silent rewrites.
An append-only chain enforces that anyway.

## Capacity and cost model

Measured on 2026-09-25 (see [ROADMAP-LAUNCH.md](../ROADMAP-LAUNCH.md#measured-feasibility-release-build-this-machine-2026-09-25)).
Every node transaction carries an ML-DSA public key and signature: **~5.4 KB on-chain**. The
launch configuration targets ~100 tx/s.

| Workload (8.27) | Assumption | On-chain load |
|---|---|---|
| 13 builders' test nodes | 13 nodes, heartbeat every 3 min | 0.07 tx/s |
| 300-member service | 300 member nodes, heartbeat every 3 min | 1.7 tx/s |
| Growth scenario | 1,000 nodes, heartbeat every 20 s | **50 tx/s: half of launch capacity** ❌ |
| Growth scenario, tuned | 1,000 nodes, 10-min lease renewed every 3 min | 5.6 tx/s ✅ |

**Design rule:** on-chain heartbeats establish **liveness at minute scale**. Anything finer
(second-level telemetry, per-job progress) belongs off-chain, signed by the node key, and
committed on-chain periodically by hash.

## Handoffs

| Direction | Required handoff | Status |
|---|---|---|
| Developer 0 → 1 → 8 | Approved node taxonomy, authority model and public-benefit claim limits | Waiting (blocks 8.02/8.03) |
| Developer 8 ↔ 2 | Enrolment and heartbeat APIs, job state and event-receipt contracts over Tessarq RPC | RPC exists; contract spec TODO |
| Developer 8 → 3/10 | Safe public audit fields, country metadata and map status semantics (`status` + `status_as_of`) | TODO (8.09) |
| Developer 8 ↔ 9 | Credentials, ML-DSA signing contexts, replay controls, revocation rules, validator key custody | Review requested for 8.04/8.06 |
| Developer 8 → 11/12 | Agent deployment, recovery runbook, test topology, light-client verification packet | TODO |

Use this task record when adding a node capability or protocol change:

```yaml
id: "8.XX"
title: ""
owner: "Developer 8"
reviewer: ""
node_classes: []
protocol_version: ""
tessarq_tx_types: []              # TxPayload variants added or changed (append-only)
signing_contexts: []          # e.g. tessarq/depin/heartbeat/v1
state_changes: []             # fields added to NodeRecord / ChainParams (changes the state root)
identity_and_scope_ref: ""
public_data_classification: ""
resource_limits: {}
onchain_cost_bytes_per_event: 0
failure_modes: []
acceptance_tests: []
security_tests: []
evidence_links: []
status: "TODO"
developer_0_acceptance_required: false
developer_9_review_required: true
```

## Completion controls

<p>
  <img alt="TODO" src="https://img.shields.io/badge/STATUS-TODO-lightgrey">
  <img alt="In progress" src="https://img.shields.io/badge/STATUS-IN%20PROGRESS-yellow">
  <img alt="Review" src="https://img.shields.io/badge/STATUS-REVIEW-blue">
  <img alt="Blocked" src="https://img.shields.io/badge/STATUS-BLOCKED-red">
  <img alt="Complete" src="https://img.shields.io/badge/STATUS-COMPLETE-brightgreen">
</p>

Badges display labels or link to sections; they don't update issue status. Close a task only
after the controls that apply pass:

- [ ] Node class, operator, identity and allowed capability are documented.
- [ ] Authorised and denied enrolment and operation cases pass tests, both state-level (`depin_lifecycle`) and multi-process (`e2e_testnet`).
- [ ] Replay, lease expiry, revocation and offline behaviour are exercised.
- [ ] The public audit event is privacy-filtered and references its verification receipt.
- [ ] Bounded work has measured admission limits and idempotent outcomes where relevant.
- [ ] Protocol version, encoding changes (append-only), deployment notes and the recovery path are documented.
- [ ] `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test --workspace` pass on Linux and Windows CI.
- [ ] Developer 9 reviews identity and security changes; Developer 0 accepts governance changes.
- [ ] The issue links code, tests, simulated topology and review evidence.

**Completion rule:** scoped identity + bounded protocol + failure tests + auditable status +
review. A heartbeat alone doesn't show that a distributed network works.

### Evidence on `main`

| Commit | Tasks | What it contains |
|---|---|---|
| `7096c22` | 8.06, 8.07, 8.10, 8.14 | Heartbeat tx (context `tessarq/depin/heartbeat/v1`), bounded leases in `ChainParams`, monotonic timestamps, derived status, `/node/{id}` status, `tessarq heartbeat` CLI, state and e2e tests |
| `e08fe32` | 8.06, 8.22, 8.25 | Submission refuses transactions that would fail (replays, revoked nodes, wrong signers) with a reason |
| `cb78967` | 8.22 | Linear-cost mempool admission (hash and sender cached) |

---

<p align="center"><strong>Civilisation.One · Developer 8</strong> — Nodes can contribute only within verified, revocable scope, on a chain where every node signature is post-quantum.</p>
