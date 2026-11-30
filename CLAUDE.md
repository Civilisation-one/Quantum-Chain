# CLAUDE.md — project context

Start at [`AGENTS.md`](AGENTS.md) (the loop and the rules). This file is the map: what exists,
where it lives, and the commands that prove it works. The plan is [`docs/PLAN.md`](docs/PLAN.md).

## The project in five lines

- **CIV1** is a standalone Layer-1 blockchain for the Civilisation.One DePIN network.
- Consensus is Tendermint-style BFT: a block is final when validators holding more than 2/3 of
  voting power sign it. No forks, no reorgs.
- Every signature is post-quantum (**ML-DSA-65**, FIPS 204); every hash is **SHA3-256**.
- DePIN is part of the protocol: enrolling a node, heartbeats, contributions and validator
  attestations are native transactions, not an application on top.
- Status: `0.2.0-dev`, protocol versions 1–5 implemented, never released, not audited.
  A four-validator Testnet-0 was started on 2026-09-27.

## Where things live

| Repository | What it holds | Role |
|---|---|---|
| [`Quantum-Chain`](https://github.com/Civilisation-one/Quantum-Chain) | The whole chain: Rust workspace, Solidity contracts, browser wallet and DEX, deploy kit, docs, the plan and these rules | **Canonical** |
| [`Dev8-DePIN-Distributed-Systems-Engineer`](https://github.com/Civilisation-one/Dev8-DePIN-Distributed-Systems-Engineer) | The same history. Developer 8's working line: changes are made and checked here first when they can't be pushed to the canonical repository | **Working line**, can be ahead |
| [`DePIN`](https://github.com/Civilisation-one/DePIN) | DePIN architecture, the CIV1 compatibility profile, conformance vectors, a Python prototype | **Specification.** Must agree with the chain |

```
crates/civ1-core     consensus-critical, no I/O: crypto, types, state machine, consensus engine,
                     sparse Merkle state tree, bridge, exchange pools, FRX router
crates/civ1-node     the `civ1` binary (node, RPC, CLI) plus civ1-agent, civ1-faucet, civ1-bridge
crates/civ1-wallet   key files and signing, native and compiled to WebAssembly for the browser
contracts/           Solidity (Foundry): D10 registry, WrappedCIV1, QuantumJobStake, Civ1Vault,
                     IdentityRegistry
web/dex              static browser wallet and DEX
deploy/              runbooks, install scripts, systemd units, downloads page
docs/                architecture, roadmaps, tokenomics, guides, launch material
docs/PLAN.md         where things stand and what comes next
docs/team/developer-8.md   the Developer 8 task board (30 tasks)
```

## The gate

Run all of it before pushing. This is what CI runs.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p civ1-node --bins
```

```bash
cd contracts && forge fmt --check && forge build --sizes && forge test
```

Notes:

- `cargo test --workspace` takes several minutes. `e2e_testnet` starts real `civ1` processes on
  local TCP ports; do not run two copies at once.
- The compiler is pinned in `rust-toolchain.toml`; rustup installs it on first use. CI uses the
  same one, so a lint cannot pass here and fail there.
- The bridge end-to-end test needs `anvil`, `forge` and `cast` on `PATH` and is skipped without
  them, unless `CIV1_REQUIRE_FOUNDRY=1` is set (CI sets it on Linux): then it fails instead.
  Contracts need the submodules: `git submodule update --init --recursive`.
- The browser wallet: `web/build.sh` (it names the `wasm-bindgen-cli` version it needs), then
  `web/dev-chain.sh DIR`, `node web/test/wallet-e2e.mjs RPC DIR target/debug/civ1` and
  `node web/test/ui-e2e.mjs DEX_URL RPC DIR/user.json BROWSER`. As root or in a container, set
  `CIV1_BROWSER_ARGS=--no-sandbox`.
- Measure before and after a performance change, on the same machine:
  `cargo run --release -p civ1-core --example bench -- 100000 500`.
- Foundry without GitHub access: `npm install @foundry-rs/forge @foundry-rs/anvil @foundry-rs/cast`.

## Releases

Pushing a tag `v*` runs `.github/workflows/release.yml`: tests, then builds
for Linux x86_64, Windows x86_64 and macOS arm64, then publishes a GitHub Release with
`SHA256SUMS`. A tag containing `-` (for example `v0.2.0-testnet.1`) is marked as a pre-release.
Tagging is the owner's action (see "Ask the owner first" in `AGENTS.md`).

## Rules that are easy to break

- **Never rename by search-and-replace in the web editor.** Renaming a signing context or hash
  domain (`civ1/tx/v1`, `civ1/address/v1`, …) changes every address, signature and block hash.
  It is a new chain. Do it locally, compile, run the gate.
- **Borsh encodes by position.** New `TxPayload` variants go at the end. Never reorder fields of
  anything signed or hashed.
- **`civ1-core` does no I/O, reads no clock, uses no randomness.** Time arrives as a parameter.
  That is what makes the deterministic simulation tests possible.
- **No floating point and no `HashMap` iteration** in anything that affects state or hashes.
- **Tests that depend on hash values are fragile.** The proposer schedule is a hash of height and
  round under a domain string. Assert the property, with a bound, not "it happens by height 10".
- **Display name versus identifier.** The token and chain are written `CIV1` in prose. Rust
  identifiers are `civ1_reserve`, `Civ1ForAsset`; JSON keys and CLI values are `civ1`,
  `civ1_for_asset`, `civ1-for-asset`. The wrapped token contract is `WrappedCIV1`, symbol
  `wCIV1`. No earlier name of the project appears anywhere in the tree; keep it that way.

## What must not be claimed

Keep public wording inside these lines (from the Developer 8 brief):

| Term | Means | Does not mean |
|---|---|---|
| L1 | Own validators, own BFT consensus, own state and token | Borrowed security from another chain |
| Quantum | Post-quantum signatures end to end; quantum computers as a future DePIN resource class | The chain runs on quantum hardware |
| AI | A deterministic fixed-point rule engine every validator computes identically | Model inference inside consensus |

A signature proves key possession. A finalised receipt proves validator agreement. Neither
proves that a physical thing happened.

## People and reviews

| Who | Owns |
|---|---|
| Developer 8 | Node agent, on-chain registry protocol, heartbeats, status, the audit event model, failure tests |
| Developer 9 | Identity and cryptographic policy; reviews anything touching keys or signing contexts |
| Developer 0 | Node taxonomy and governance boundaries; accepts governance changes |
| Developer 11 | Deployment, observability, recovery |
| Developer 12 | Independent verification of receipts and claims |
| Owner | Keys, money, releases, networks, the audit, legal |
