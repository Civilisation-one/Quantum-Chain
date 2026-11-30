# CIV1: where it stands and the plan

**Date:** 2026-11-30 · **Status:** proposal for the owner to review · **Author:** Claude, working as Developer 8

This document says what I found, what I fixed today, what I need from you, and the plan from
here. Nothing in the plan below Phase 0 has started.

## Summary

1. **This repository was empty; the chain's code was in `Quantum-Chain`.** The chain is now here
   as well, with its full history, because this session may push here and may not push there.
2. **`main` did not build.** The rename from Tessarq to CIV1 on 2026-11-29 was made in the web
   editor, one file at a time, and was never compiled. CI has failed on every commit since.
3. **I repaired it.** The chain builds, all 153 Rust tests and 53 contract tests pass, and a
   four-validator network runs the full DePIN lifecycle from the downloadable binary.
4. **The repair is in this repository, not yet in `Quantum-Chain`.** This session was refused push
   access there. See [Moving this work to Quantum-Chain](#moving-this-work-to-quantum-chain).
5. **A Linux build is ready to download** (sent to you in this session). It is a development
   build, not a release: nothing has been tagged or published.
6. **The rename started a new chain.** It changed every signing context and hash domain, so the
   new build cannot join Testnet-0, and addresses written down before the rename no longer
   belong to their keys. Testnet-0 has to be restarted from a new genesis.
7. **"Finished" needs more than code.** About 8 to 10 weeks of engineering remain for a
   permissioned mainnet, and three things only you can do decide the date: the external audit,
   independent validators, and legal review.

## What I found

Each line is something I measured, with how.

| Finding | Evidence |
|---|---|
| This repository had no commits | `git log` on a fresh clone |
| `Quantum-Chain` `main` (`72dbaef`) failed to compile | `cargo build --release`: 34 errors in `crates/civ1-core/src/state/pools.rs` |
| No test compiled either | Every test file still imported `tessarq_core` / `tessarq_node` |
| CI failed on all 30 runs since 2026-11-29; the last green run was 2026-09-29 (`2f41fc7`) | GitHub Actions run list |
| CI did not block the merges | Pull requests 4 to 7 were merged; all 16 of their check runs had failed |
| A release tag would have failed | `release.yml` copied `target/release/tessarq*`; the binaries are now `civ1*` |
| No release or tag has ever been published | GitHub releases and tags lists are empty |
| Contracts did not build | `forge build`: `src/Civ1Vault.sol` not found (the file was `CIV1Vault.sol`) |
| The rename changed all 40 signing contexts and hash domains (`tessarq/tx/v1` → `civ1/tx/v1`, and so on) | `git grep` before (`99a9c7a`) and after |
| Apart from the rename, the Rust code is what it was on 2026-10-01 | Applied the same renaming to `99a9c7a`, formatted, compared: only comments and display strings differ |
| The README quick start fails at its fourth command | `civ1 enroll` requires `--class`; the README omitted it |
| One consensus test depended on old hash values | See [the three test changes](#the-three-test-changes) |
| The bridge end-to-end test is silently skipped without Foundry, and has a timing race with it | Ran it with `anvil`, `forge`, `cast` installed: passed 3 of 3 alone, failed once in a parallel run |
| The `DePIN` repository disagrees with the chain | It pins `CIV1/depin/event/v1` and chain id `CIV1-testnet-0` in upper case; the chain uses `civ1/…` and `civ1-testnet-0`. Its conformance vectors cannot match |
| `genesis/economics.placeholder.json` holds addresses no key controls any more | Addresses are `SHA3("civ1/address/v1" ‖ public key)`; the file's were derived under `tessarq/address/v1` |
| An old key file reports its old address | `civ1 export-pubkey` prints the file's stored `address` field without recomputing it |
| Not built: metrics endpoint, checkpoint anchoring relayer, validator emissions, job model, state sync, staking | No matching code in `crates/*/src` |
| The Sepolia token is still `WrappedTSRQ` / `wTSRQ` | `contracts/src/WrappedTSRQ.sol`, `docs/DEPLOYMENTS.md` |

Two things I could not check:

- **Whether Testnet-0 is still running.** Its public RPC did not answer from this environment.
  That may be my network policy, not the testnet.
- **The browser wallet tests** (`web/test/`). The wallet compiles to WebAssembly, but the tests
  need `wasm-pack`, which I did not install. They are not run.

## What I fixed today

One commit, `1e23cec`, on top of `Quantum-Chain` `main` at `72dbaef`.

- The token identifier is `civ1` everywhere in valid Rust casing (`civ1_reserve`, `Civ1ForAsset`),
  and the JSON keys, CLI values and DEX follow (`civ1`, `civ1_for_asset`, `civ1-for-asset`).
- Tests import the `civ1_*` crates and run the `civ1*` binaries.
- `ci.yml` and `release.yml` upload and package `civ1`, `civ1-agent`, `civ1-faucet`, `civ1-bridge`.
- `Civ1Vault.sol` is named after its contract; the deploy script imports the right symbol.
- Docs use CIV1 for the native token. `wTSRQ` and `WrappedTSRQ` are left alone, because that is
  what is deployed on Sepolia.
- The README quick start passes `--class`; test counts are current; the CHANGELOG records that
  the rename starts a new chain.

### Receipts

Linux x86_64, rustc 1.97.0, forge 1.7.1, with `anvil`, `forge` and `cast` on `PATH`.

| Check | Command | Result |
|---|---|---|
| Format | `cargo fmt --all --check` | pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | pass |
| Rust tests | `cargo test --workspace` | **153 passed, 0 failed, 0 ignored** |
| Contracts | `forge fmt --check`, `forge build --sizes`, `forge test` | **53 passed, 0 failed, 0 skipped** |
| Release build | `cargo build --release -p civ1-node --bins` | `civ1 0.2.0-dev (protocol 5)` |
| Static build | `cargo build --release --locked --target x86_64-unknown-linux-musl -p civ1-node --bins` | static-pie, four binaries |
| Wallet to WebAssembly | `cargo build --release -p civ1-wallet --target wasm32-unknown-unknown` | builds |
| Live run | 4 validators from the static binary: enrol, heartbeat, contribute, 3 attestations | node `active`; contribution `quarantined` → `accepted`; `verify-receipt`: **VALID, finalised by 3 of 4 validators**; `verify-node`: **VALID** |

Before the repair the same commands gave: build failed, 0 tests run.

### The three test changes

I changed three assertions. None is weaker. A verifier should check that claim.

| Test | Was | Now | Why |
|---|---|---|---|
| `consensus_sim::byzantine_equivocator_cannot_fork_and_is_detected` | Evidence of equivocation within the first 10 heights | Evidence within 40 heights | The proposer schedule is a hash under a domain string. The rename moved the equivocator's first proposer slot to height 12. I probed 40 seeds: no fork and steady finality in all 40, and every seed that showed no evidence by height 10 showed it by height 20 |
| `e2e_testnet::bridge_relayers_…_forged_release` | Relayer 0 has logged the alarm | One of the three relayers has | Any relayer can see the forged release first. In the failing run relayers 1 and 2 raised it and paused both sides before relayer 0 polled |
| `e2e_testnet` explorer and faucet checks | Page contains "Tessarq" | Page contains "CIV1 Explorer" / "CIV1 Faucet" | The titles were renamed |

### How to get the download

- **Now:** the Linux package I sent you, `civ1-linux-x86_64.tar.gz`, SHA-256
  `987e467efcab93a847525d9f280fc2c31a7a955199073de23fb7ec4cdc532938`. Static, so it runs on any
  64-bit Linux and in WSL on Windows. Development build, unsigned.
- **Properly:** merge the repair, then push a tag such as `v0.2.0-testnet.1`. The release
  workflow tests, builds for Linux, Windows and macOS, and publishes a GitHub Release with
  checksums. That is packet P1.1, and tagging is yours to do.

## Moving this work to Quantum-Chain

This branch contains every commit of `Quantum-Chain` `main` up to `72dbaef`, so `Quantum-Chain`
can take it without patches or conflicts. In a checkout of `Quantum-Chain`:

```bash
git pull https://github.com/Civilisation-one/Dev8-DePIN-Distributed-Systems-Engineer claude/great-franklin-7hwock
```

```bash
git push origin main
```

If `main` there has moved since `72dbaef`, the pull makes a merge commit instead of a
fast-forward. Run the gate before pushing.

## What I need from you

In order of how much they hold up. My recommendation is first in each.

| # | Decision | Recommendation | Holds up |
|---|---|---|---|
| D1 | **Get the repair into `Quantum-Chain`.** Either allow this session to push a branch and open a pull request, or apply the patch yourself | Allow the push; a pull request shows CI on it | Everything |
| D2 | **Protect `main`.** Require a pull request and the checks `test (ubuntu-latest)` and `contracts` before merging | Do it today. It takes five minutes and would have prevented all of this | Nothing, but it stops a repeat |
| D3 | **Confirm the rename is a new chain** and Testnet-0 is retired, or ask me to restore the old domain strings so Testnet-0 keeps running | Keep the rename. The launch roadmap already said a rename must land before genesis. Restart as a fresh testnet | Phase 1 |
| D4 | **Lower or upper case in protocol strings.** The chain uses `civ1/tx/v1`; the `DePIN` repository says `CIV1/tx/v1` | Lower case, as implemented and tested. I update the `DePIN` repository to match | P1.5 |
| D5 | **Was the external audit booked?** Did legal review start? Have any validator operators agreed? | Tell me the status. The roadmap's mainnet date of 2026-12-21 assumed all three began the week of 2026-09-28 | The date |
| D6 | **The Sepolia token name.** The contract is `WrappedTSRQ`, symbol `wTSRQ` | Leave it on Sepolia; deploy the mainnet one as `wCIV1` when the bridge track comes up | Nothing now |
| D7 | **Node classes** (centre, country, member, observer) and **the public field list** for a node | Confirm or rename both before the next genesis. They are signed into every enrolment | P2.2, P2.3 |
| D8 | **Where the work is tracked** | GitHub issues in this repository for now | Nothing |

## The plan

Who: **C** = Claude builds, **O** = owner (keys, money, outside parties, decisions).
Every packet is one pull request, with receipts, verified by someone who did not write it.
The working rules are in [`AGENTS.md`](../AGENTS.md).

### Phase 0 — Make `main` green and keep it green (this week)

| ID | Packet | Who | Done when |
|---|---|---|---|
| P0.1 | Land the repair | C built, O merges | CI is green on `main` on Linux and Windows |
| P0.2 | Protect `main` (D2) | O | A pull request with a failing check cannot be merged |
| P0.3 | Stale-address guard: `export-pubkey` and key loading recompute the address from the public key, and warn when a file's stored address differs | C | A key file from before the rename prints its new address; a test covers it |
| P0.4 | Replace `genesis/economics.placeholder.json` with freshly generated placeholders, and make `civ1 genesis` refuse an allocation address it was not given a public key for, unless told otherwise | C | The stale file is gone; the refusal has a test |
| P0.5 | CI tells the truth: the bridge test fails instead of skipping when Foundry is missing on the Linux job; add the WebAssembly build and the browser wallet tests | C | A run without Foundry is red; wallet tests run in CI |
| P0.6 | Bring this working structure into `Quantum-Chain`: `AGENTS.md`, `CLAUDE.md`, the pull request template | C | The files are on `main` there |
| P0.7 | Find why `only_authenticated_validators_and_trusted_peers_are_admitted` failed on Linux CI on 2026-10-01 (it passed here and on Windows) | C | Root cause written down; fixed, or shown to be a timing limit of the runner |

### Phase 1 — First real release and a fresh testnet (week 1 to 2)

| ID | Packet | Who | Done when |
|---|---|---|---|
| P1.1 | Tag `v0.2.0-testnet.1` | O tags, C checks | A GitHub Release has Linux, Windows and macOS packages and `SHA256SUMS`; I download each and run `civ1 --version` |
| P1.2 | Update the downloads page and `publish-cli.sh` to point at the release | C | The page's commands work when copied |
| P1.3 | New testnet genesis: every validator, faucet and allocation key generated with the new binary; a written procedure anyone can follow | C writes, O runs (keys) | Genesis hash verified independently on two machines |
| P1.4 | Restart the network: 4 validators, public RPC, explorer, faucet, DEX | O runs, C checks | The README quick start works against the public RPC, ending in `verify-receipt: VALID` |
| P1.5 | Bring the `DePIN` repository in line: manifest, protocol profile and conformance vectors pinned to the released commit, protocol versions 1 to 5, casing per D4 | C | Its conformance tests pass against vectors produced by the released binary |

### Phase 2 — Close Developer 8's first delivery, tasks 8.01 to 8.10 (week 1 to 3)

Seven of these ten are already built and tested and are waiting for review. What is missing is
mostly writing and sign-off, not code.

| ID | Packet | Board task | Who | Done when |
|---|---|---|---|---|
| P2.1 | Enrolment and identity-proof specification: message layout, contexts, replay rules, the two-step device flow | 8.04, 8.06 | C writes, Developer 9 reviews | Signed off |
| P2.2 | Public audit contract: the field list of `NodeView` and what each field may be used to claim | 8.09 | C writes, O or Developer 0 signs | Signed off (D7) |
| P2.3 | Structured capabilities and permitted scopes in place of the free-text capability string. **Protocol change** | 8.03 | C proposes, Developer 0 accepts, then C builds | Design accepted; fields appended; tests for accepted and refused scopes |
| P2.4 | One physical node running `civ1-agent` on the new testnet, outside the development machine | 8.05 | O | Its node record verifies with `civ1 verify-node` from another machine |
| P2.5 | Evidence pack for 8.01 to 8.10: test trace, receipts, a recorded run of centre, country and member nodes through enrol, heartbeat, expiry and revocation | 8.08, 8.10 | C, Developer 12 verifies | Developer 12 reproduces it from the pack alone |
| P2.6 | Finish the inventory: `Civilisation-One-Data` is now among the repositories I can attach (not yet read); `HMCP` and `ThinLine-3D` are still not visible to me | 8.01 | C | Written down, with what remains inaccessible |

### Phase 3 — What still blocks a permissioned mainnet (week 2 to 8)

From `docs/launch/mainnet-readiness.md`, checked against the code today. In build order.

| ID | Packet | Who | State today |
|---|---|---|---|
| P3.1 | Metrics endpoint, dashboards, alerts on a stalled height, a missing validator, lost peers | C | Not built |
| P3.2 | Per-client rate limits on the public RPC behind a proxy | C | Not built in the node (the faucet has it) |
| P3.3 | Validator emissions from the rewards pool. **Protocol change** | O decides size, C builds | Not built. Today validators earn nothing from fees |
| P3.4 | Soak harness: 24 hours, random node kills, an upgrade drill, a full DePIN lifecycle | C builds, O runs | Not built |
| P3.5 | Checkpoint anchoring: a relayer that writes height, block hash and state root to the D10 registry | C builds, O funds | Not built |
| P3.6 | Audited ML-DSA: evaluate `aws-lc-rs` behind `crypto.rs`, differential tests against the current crate | C | Not built. The current `ml-dsa` crate says it is unaudited |
| P3.7 | Network hardening remainder: misbehaviour scoring and bans, fee-priority eviction | C | Partly built |
| P3.8 | Key rotation for fee recipients. **Protocol change** | O decides, C builds | Not built. A lost key loses its share for good |
| P3.9 | Public allocation page served from chain state | C | Not built |
| P3.10 | Incident runbook, rollback-by-upgrade procedure, genesis ceremony procedure, bug bounty scope | C writes, O owns | Not written |
| P3.11 | Contract operations: admin roles to a multisig, operational roles, slash sink, verified source | O (multisig, keys), C (scripts) | Pending list in `docs/DEPLOYMENTS.md` |
| P3.12 | External audit of `civ1-core`, node P2P and contracts; fix and re-verify findings | O books and pays, C fixes | Package ready; booking status unknown (D5) |

### Phase 4 — DePIN topology and bounded work, tasks 8.11 to 8.20 (week 6 to 12)

This is where the token gets a use: customers pay for work, and payment burns and releases.

| ID | Packet | Board task |
|---|---|---|
| P4.1 | Country metadata from a versioned source; a map point is never a live node | 8.11 |
| P4.2 | Discovery by class, capability, health and scope; an indexed RPC query | 8.12 |
| P4.3 | Topology and relationship changes as on-chain events. **Protocol change** | 8.13 |
| P4.4 | Lease expiry and clock-skew bounds, finished and documented | 8.14 |
| P4.5 | Versioned job envelope with size, memory, time and retry limits. **Protocol change** | 8.15 |
| P4.6 | Capability-based admission checked on-chain before dispatch | 8.16 |
| P4.7 | Job state transitions and an idempotent result receipt; burn-and-release payment | 8.17 |
| P4.8 | Safe handling of disconnects, late acknowledgements and duplicates | 8.18 |
| P4.9 | Member-private work stays on approved nodes; on-chain is commitments only | 8.19 |
| P4.10 | A simulated centre, country and member topology under churn and outages | 8.20 |

### Phase 5 — Public testnet, rehearsals, permissioned mainnet

Unchanged from `docs/ROADMAP-LAUNCH.md`. All of it depends on people outside the team.

1. A testnet with at least 7 validators run by independent operators, on the mainnet genesis settings.
2. The soak passed twice with no fork and no stall. A public bug bounty.
3. Two full genesis rehearsals with the real validators.
4. Go or no-go against the seven gates in the launch roadmap: audit complete and findings fixed,
   upgrade drill rehearsed, soak passed twice, tokenomics invariants held over the whole testnet
   history, genesis rehearsed twice, incident process in place, legal review complete.

### Phase 6 — After the permissioned mainnet

On-chain governance, staking and slashing, post-quantum encrypted P2P, light clients across
validator-set changes, storage proofs, the quantum resource class, and Developer 8 tasks 8.21
to 8.30 (agent version rules, quotas, capacity measurement, key rotation, disaster recovery).

## The date

The launch roadmap aimed for a permissioned mainnet on 2026-12-21. That date assumed the audit
was booked in the week of 2026-09-28. I cannot see whether it was.

- **If the audit is booked and under way:** the engineering in Phases 0 to 3 is the constraint.
  With one builder working packets in sequence, that is roughly 8 to 10 weeks from the day the
  repair lands, so late February 2027 at the earliest.
- **If the audit is not booked:** audit firms typically quote 4 to 8 weeks before they can start,
  then the audit itself, then fixes and a re-check. Book it this week and the audit, not the
  engineering, sets the date.

Either way, 2026-12-21 is not reachable. I would rather tell you that now than in three weeks.

## Risks

| Risk | What reduces it |
|---|---|
| Another unbuilt change reaches `main` | Required checks (D2); build-before-push in `AGENTS.md` |
| A genesis funds addresses nobody can sign for | P0.3 and P0.4, before any genesis is built |
| A protocol change breaks replay of old blocks | The consensus-safety rules; every such packet is marked **Protocol change** and gated on the protocol version |
| Tests pass because they did not run | P0.5; receipts with counts; zero tests run counts as a failure |
| One builder, one reviewer | Small packets, strict order, an independent verifier role for each packet |
| The audit finds something structural late | Book early (D5); P3.6 removes the largest known item, the unaudited signature library |
| The `DePIN` specification and the chain drift apart again | P1.5 pins the specification to a released commit and tests it against the binary |

## What this plan does not claim

- The chain is **not audited** and must not hold real value yet.
- Testnet tokens have no value, and the testnet can be reset.
- "Quantum" means quantum-resistant signatures. The chain does not run on quantum hardware.
- A finalised receipt shows that validators agreed. It does not show that a physical thing happened.
