# Quantum-Chain Security and Architecture Review

**Review date:** 2026-12-06  
**Repository:** `Civilisation-one/Quantum-Chain`  
**Reviewed base:** `main` at `70f38962fe691757e6a5a25867236ac17380e146`  
**Review branch:** `audit/security-review-2026-12-06`  
**Status:** Initial source and CI review; not an external security audit.

## Executive decision

**Mainnet / real-value deployment: NO-GO on the evidence reviewed.**

The repository contains substantial implementation work: a custom Tendermint-style BFT state machine, transaction/state execution, ML-DSA signing, encrypted keyfiles, peer authentication, bridge logic, AMM/FRX modules, node RPC, persistence, deployment scripts, and Solidity contracts. Presence of code is not evidence of protocol safety or production readiness.

Two independent CI gates were failing in the latest inspected run, and the Rust test suite did not execute because Clippy failed first. The contract compiler failure is a case-sensitive source-path mismatch. A quorum calculation has a concrete integer-overflow defect that can invalidate the consensus threshold for sufficiently large but accepted validator-power totals.

This review does not certify cryptographic implementations, consensus safety, economic soundness, bridge custody, or production operations.

## Review basis and limitations

- Repository tree inspected at the reviewed base commit; recursive tree response was not truncated.
- Read selected consensus, state, bridge, AMM, node RPC, peer/configuration, persistence, wallet/keyfile, CI, contract, threat-model, architecture/readiness files.
- Inspected GitHub Actions run **47620296227** and its job logs.
- No local build or test execution was performed during this review.
- This is not yet an exhaustive line-by-line audit of every source file, dependency, submodule, deployment target, or live validator.
- Findings below distinguish confirmed source/CI defects from documented design gaps and recommendations.

## Findings

### QCH-001 — Critical: quorum threshold multiplication can overflow

**Location:** `crates/civ1-core/src/consensus.rs`, `ValidatorSet::quorum()`  
**Evidence:** `self.total_power() * 2 / 3 + 1`

The constructor verifies that the sum of validator powers fits in `u64`, but does not constrain the sum to at most `u64::MAX / 2`. A validator set with a larger valid total therefore passes construction while the multiplication in `quorum()` overflows. Depending on build mode, this can panic or wrap. A wrapped threshold can be materially below the intended strict two-thirds threshold and undermine the safety condition relied upon by commit certificates and other quorum decisions.

**Required correction**
- Calculate threshold arithmetic in `u128`, then checked-convert to `u64`.
- Define the exact intended integer rule for the smallest integer strictly greater than two-thirds.
- Add boundary/property tests around `u64::MAX / 2`, `u64::MAX`, and small totals.
- Search all voting-power, stake, reward, supply and aggregate arithmetic for the same class of issue.

**Acceptance evidence:** regression tests fail on the old implementation and pass on the corrected implementation; consensus certificate tests exercise boundary validator sets.

### QCH-002 — High: Rust CI blocks the test suite

**Location:** `.github/workflows/ci.yml`; `crates/civ1-core/tests/upgrades.rs`  
**Observed run:** [GitHub Actions run 47620296227](https://github.com/Civilisation-one/Quantum-Chain/actions/runs/47620296227)

The Ubuntu job passed formatting, then failed at:

```text
cargo clippy --workspace --all-targets -- -D warnings
```

The reported `clippy::needless_range_loop` diagnostics are in `upgrades.rs` around lines 237, 252 and 268. The subsequent `cargo test --workspace` step was skipped. The Windows Clippy step was cancelled, and its test step was also skipped.

**Required correction**
- Rewrite the three loops using iterator/enumerate patterns where semantically correct.
- Do not silence the lint globally or weaken `-D warnings` to make CI green.
- Re-run formatting, Clippy, the complete workspace test suite, and release build on Linux and Windows.

**Acceptance evidence:** green CI with the test and release-build steps actually executed, not skipped.

### QCH-003 — High: Solidity import path has a case mismatch

**Locations:**
- `contracts/test/CIV1Vault.t.sol`: imports `../src/Civ1Vault.sol`
- Actual source file in repository tree: `contracts/src/CIV1Vault.sol`

The CI compiler on Linux first reported `src/Civ1Vault.sol` not found. The source file exists, but its filename is `CIV1Vault.sol`; the test import used `Civ1Vault.sol`. After correcting that path, the deployment script exposed a second mismatch: `contracts/script/DeployVault.s.sol` imported the symbol `CIV1Vault`, while the source declares `Civ1Vault`. Both must match exactly.

**Required correction**
- Keep the filename `CIV1Vault.sol`, import the declared symbol `Civ1Vault` in both test and deployment script.
- Run `forge fmt --check`, `forge build --sizes`, and `forge test -vvv` on Linux.
- Add a CI environment that catches case-sensitive path errors.

**Acceptance evidence:** the compiler resolves all contract sources and the unit, fuzz and invariant test step runs.

### QCH-004 — Medium: RPC rate-limit bucket cleanup does not evict ordinary idle clients

**Location:** `crates/civ1-node/src/rpc.rs`, `Limiter::allow()`

When the bucket map grows above 10,000 entries, cleanup retains entries where `tokens < burst`. A client bucket is normally decremented below `burst` when the request is admitted. Its token count is only replenished when that same IP is seen again; elapsed idle time alone does not update the stored token count. Consequently, one-request client entries can remain in the map indefinitely, so the intended cleanup does not reliably bound memory growth.

**Required correction**
- Store last-seen time and evict by age, or calculate refill/expiry during cleanup.
- Make the bucket table bounded with a documented eviction policy.
- Add deterministic tests for many one-request IPs, idle expiry, and sustained active clients.
- Consider a sharded/concurrent limiter if contention becomes material.

**Audit-branch change:** replaced the ineffective token-count cleanup with least-recently-seen eviction at a hard 10,000-entry cap and added a unique-client regression test. CI has not yet completed for this change.

**Acceptance evidence:** stress test demonstrates bounded bucket count under a large number of unique source addresses.

### QCH-005 — Medium: imported encrypted keyfiles can request excessive Argon2 work

**Location:** `crates/civ1-wallet/src/keyfile.rs`, `decrypt_secret()`

The file format accepts KDF parameters up to 1 GiB of Argon2 memory and 16 passes. The code describes this as a bound, but the maximum is still large enough to exhaust memory or stall a machine when an application unlocks an attacker-supplied keyfile. The keyfile parser also reads the entire file before parsing it.

**Required correction**
- Use a much lower configurable maximum appropriate to target hardware and a hard maximum file size.
- Validate salt and ciphertext lengths before expensive KDF work.
- Return a clear “unsupported KDF cost” error without attempting the derivation.
- Add tests proving oversized parameters and oversized files are rejected before expensive allocation.

**Acceptance evidence:** bounded resource tests for hostile keyfile inputs on supported desktop and server profiles.

### QCH-006 — Medium / documented gap: RPC rate limiting is not proxy-client aware

**Locations:** `crates/civ1-node/src/rpc.rs`; `docs/launch/mainnet-readiness.md`

The limiter keys on the TCP peer address from `ConnectInfo`; it does not use a trusted forwarded-client address. The readiness document explicitly records that clients behind Caddy currently share one rate-limit identity. This can cause unfair throttling and makes per-client limits ineffective behind a reverse proxy.

**Required correction**
- Define a trusted-proxy boundary and parse forwarded client IPs only from explicitly trusted proxy peers.
- Never trust arbitrary client-supplied `X-Forwarded-For`.
- Test direct and reverse-proxy paths, including spoofed forwarded headers.
- Keep a global node-level limit in addition to per-client limits.

### QCH-007 — High / documented gap: P2P transport is not encrypted or integrity-protected after handshake

**Location:** `docs/guides/expert/12-security-and-threat-model.md`; P2P implementation in `crates/civ1-node/src/handshake.rs`

The repository's own threat model states that peer identity is authenticated using a nonce-based ML-DSA handshake, but the stream is not encrypted or integrity-protected after that handshake. Signed consensus messages reduce the risk of forged consensus votes, but do not provide confidentiality or integrity for all peer traffic.

**Required correction**
- Treat validator networking as private-network/VPN-only until a secure transport is implemented and reviewed.
- Design authenticated key establishment and an encrypted, integrity-protected channel with replay protection.
- Test downgrade, replay, peer substitution, key rotation and connection-restart behavior.

### QCH-008 — High / documented gap: validator set is fixed and has no staking, slashing or rotation

**Location:** `docs/guides/expert/12-security-and-threat-model.md`; consensus/state governance paths

The threat model states that the validator set is fixed in genesis, with no staking, slashing or rotation. Equivocation can be detected, but detection does not itself punish or remove a compromised validator. Recovery from validator-key compromise therefore requires an operationally coordinated protocol/genesis process.

**Required correction**
- Specify validator onboarding, removal, key rotation, emergency recovery and governance authority.
- Make the safety/liveness assumptions explicit for the chosen validator model.
- Test validator-set transition safety before enabling dynamic membership.
- Do not describe detection as mitigation unless enforcement exists.

### QCH-009 — High / documented gap: bridge custody and classical ECDSA trust boundary

**Locations:** `crates/civ1-core/src/bridge.rs`, `contracts/src/CIV1Vault.sol`, `docs/guides/expert/12-security-and-threat-model.md`

The bridge uses a separate EVM committee and classical ECDSA signers; the threat model also identifies deployer/admin-key centralisation. The post-quantum properties of the native chain do not transfer to the EVM custody path. A compromise of the committee or relevant admin authority can affect bridged assets even if native consensus remains safe.

**Required correction**
- Keep bridged assets and limits conservative until independent bridge and contract audits are complete.
- Move contract administration to a properly designed multisig/timelock arrangement and publish signer/custody procedures.
- Test signer rotation, threshold changes, replay across vault deployments, pause/unpause, daily limits, token edge cases and relayer failure.
- Document the distinct ECDSA trust model prominently.

### QCH-010 — High / documented gap: no independent cryptographic implementation audit

**Locations:** `crates/civ1-core/src/crypto.rs`, `crates/civ1-wallet/src/keyfile.rs`, `docs/launch/mainnet-readiness.md`

The readiness documentation says the ML-DSA crate is unaudited and an external audit of core, P2P and contracts remains outstanding. Implementing ML-DSA-65 and ML-KEM-768 APIs does not establish a secure implementation, correct parameter handling, side-channel resistance, correct entropy, or safe key lifecycle.

**Required correction**
- Commission independent cryptographic review and evaluate a well-maintained, independently audited implementation.
- Add known-answer tests and differential tests against an independent implementation.
- Review randomness, secret zeroization, error paths, serialization and protocol-domain separation.
- Avoid marketing language that implies quantum-proof security without clearly stating implementation and migration assumptions.

## Additional architecture and operations observations

| Area | Source evidence | Assessment |
|---|---|---|
| Consensus | `crates/civ1-core/src/consensus.rs`, consensus simulation tests | Custom BFT implementation is a critical trust root. The arithmetic defect above is confirmed; a full algorithmic safety review remains outstanding. |
| State execution | `crates/civ1-core/src/state.rs`, `chain.rs`, atomicity tests | Large protocol surface; review deterministic execution, atomic rollback, integer bounds and state-root compatibility for every transaction path. |
| Persistence | `crates/civ1-node/src/store.rs` | Append-only block log and snapshots are implemented. The documented snapshot trust limitation remains: restored snapshots do not re-verify every historical certificate. |
| AMM / FRX | `crates/civ1-core/src/amm.rs`, `state/pools.rs`, `frx.rs` | Integer arithmetic and explicit slippage checks are positive design choices; economic manipulation, oracle behavior, liquidity concentration and adversarial ordering still require independent review and property testing. |
| Consent / knowledge | `state.rs`, `nexus.rs` | On-chain consent receipts and knowledge hashes provide evidence/provenance primitives, not proof that off-chain content is true or remains available. Preserve the distinction between evidence validation and truth claims. |
| Node RPC | `crates/civ1-node/src/rpc.rs` | Public read API and signed transaction submission; resource limits, proxy trust, payload limits, observability and abuse controls need production validation. |
| Deployment | `deploy/`, `docs/launch/mainnet-readiness.md` | Existing deployment instructions are not equivalent to reproducible, independently exercised production operations. Backup/restore, monitoring, incident response, key recovery and multi-operator drills remain release gates. |

## CI evidence

Workflow run [47620296227](https://github.com/Civilisation-one/Quantum-Chain/actions/runs/47620296227):

| Job | Result | Consequence |
|---|---|---|
| Rust Ubuntu | Failed at Clippy | Workspace tests and release build skipped |
| Rust Windows | Cancelled at Clippy | Workspace tests skipped |
| Solidity contracts | Failed at `forge build --sizes` | Contract tests skipped |

Therefore, this review does **not** report that Rust tests or Solidity tests passed. The observed run did not execute them.

## Prioritised remediation plan

### P0 — Restore verifiable build and consensus arithmetic
1. Fix QCH-001 and add overflow boundary/property tests.
2. Fix QCH-002 without suppressing warnings.
3. Fix QCH-003 and run the complete Foundry suite.
4. Run full Rust tests and release builds on Linux and Windows.
5. Re-run CI from the audit branch and record exact run IDs and job conclusions.

### P1 — Reduce protocol and custody risk
1. Independent review of consensus algorithm, validator-set assumptions, state transition determinism and upgrade path.
2. Independent review of ML-DSA/ML-KEM integration, randomness, serialization and key handling.
3. Independent review of bridge contracts, committee governance, relayer, replay protection and limits.
4. AMM/FRX property tests, adversarial simulations, oracle review and economic attack analysis.
5. Fix RPC limiter eviction and trusted-proxy identity handling; add payload and concurrency limits.

### P2 — Production readiness
1. Secure P2P transport and documented network trust boundary.
2. Validator key custody, rotation, recovery and incident drills.
3. Reproducible release artifacts, dependency/submodule pinning and software supply-chain review.
4. Monitoring/alerting, backups, restore drills, upgrade rehearsals, incident response and bug bounty.
5. Independent operators and a sustained multi-validator soak test before real-value launch.

## Civilisation.One integration boundary

Quantum-Chain should provide shared verification, ordering, consent receipts, provenance and coordination primitives. It must not become an authority that can unilaterally decide what members may know, believe or publish. Member sovereignty and human approval remain outside consensus; the chain records verifiable actions and evidence, not objective truth or personal conscience.

## Review disposition

- **Mainnet / real-value launch:** NO-GO.
- **Private testnet / controlled development:** conditional GO, with explicit testnet-only asset and custody limits.
- **Changes made to application code:** none in this review.
- **Next review stage:** remediation branch work followed by a deeper module-by-module audit and independent external review.


## Audit-branch remediation status (2026-12-06)

The following changes have been pushed to `audit/security-review-2026-12-06` and are under review in [draft PR #9](https://github.com/Civilisation-one/Quantum-Chain/pull/9):

| Item | Change on branch | Validation status |
|---|---|---|
| QCH-001 | `u128` quorum intermediate plus maximum-total-power regression test | CI pending |
| QCH-002 | Three Clippy range loops rewritten using iterators | CI pending |
| QCH-003 | Test import path corrected; deployment-script symbol import corrected after CI exposed the second mismatch | CI pending |
| QCH-004 | Rate-limit bucket table hard-capped at 10,000 with least-recently-seen eviction and regression test | CI pending |

The first PR workflow run was triggered before the final deployment-script correction and RPC limiter commit had both been included in the tested head. It exposed the second Solidity import defect. A fresh workflow run for the latest branch head is required before these fixes can be called validated.
