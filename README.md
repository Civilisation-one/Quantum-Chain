# Civ1 TOKEN DePIN infrastructure (Annalea)

A standalone Layer-1 blockchain. Its native transactions carry out the
[Civilisation.One DePIN](https://github.com/Civilisation-one/DePIN) contribution lifecycle, and it
uses post-quantum cryptography throughout.

> **Where this lives.** The chain has one history in two repositories:
> [`Quantum-Chain`](https://github.com/Civilisation-one/Quantum-Chain) is the canonical one, and
> [`Dev8-DePIN-Distributed-Systems-Engineer`](https://github.com/Civilisation-one/Dev8-DePIN-Distributed-Systems-Engineer)
> is the Developer 8 working line, which can be ahead of it.
> [docs/PLAN.md](docs/PLAN.md) says where things stand and what comes next,
> [AGENTS.md](AGENTS.md) how work is done, and [CLAUDE.md](CLAUDE.md) where things are.

- **Own chain, own validators.** Tendermint-style BFT consensus. A block is final once validators holding more than 2/3 of voting power sign it. There are no forks or reorgs, and consensus stays safe while less than 1/3 of voting power is Byzantine.
- **Post-quantum by default.** Every transaction, vote, proposal, node enrollment and contribution event is signed with **ML-DSA-65** (FIPS 204, formerly Dilithium). Each message type signs under its own context string, so a signature for one type can't be replayed as another. All hashing is **SHA3-256**.
- **DePIN is the protocol, not an app.** Nodes enroll with both the operator and the node signing. Contributions are signed, sequence-numbered and freshness-checked, and every new one is **quarantined**. It becomes accepted only when validators with more than 2/3 of voting power attest to it. Rewards are paid out of a genesis rewards pool only on acceptance, so evidence validity and economics stay separate, as the DePIN spec requires.
- **ThinLine evidence discipline.** Receipts carry ThinLine evidence labels, and the chain keeps the most conservative label the accepting quorum gave. Experiment records `E = (H, M, D, C, P, R, Σ, Π)` are anchored as hash commitments. A submitter can label its own record `preliminary` at most.
- **Deterministic on-chain assessment.** The rule layer of the `MultiLayerRecogniser` is ported to integer fixed-point math, so every validator computes the same `FieldAssessment` for sensor observations.
- **Light-client verifiable receipts.** `civ1 verify-receipt` needs only `genesis.json`. It checks the commit certificate and then the sparse-Merkle inclusion proof of the receipt in the certified state root.

**Wallet and DEX in the browser:** `web/dex`, a static site whose keys and signatures come from
the same Rust code as the CLI, compiled to WebAssembly ([deploy/dex/README.md](deploy/dex/README.md)).

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design, trust boundaries and what is and isn't claimed. **New here?** The [guides](docs/guides/README.md) go step by step from beginner to expert.

**Status:** `0.2.0-dev` (unreleased), implementing protocol versions 1–5: the native bridge (v3), exchange pools (v4) and the FRX router and factory with the Civilisation.One country registry (v5). Versions and what each adds are in [CHANGELOG.md](CHANGELOG.md). The v0.1.0 baseline is complete; the v0.2.0 plan (staking and slashing, post-quantum encrypted P2P, verifiable storage evidence, upgrades and governance) is in [docs/ROADMAP-v0.2.md](docs/ROADMAP-v0.2.md). The launch plan (permissioned Mainnet Beta, then permissionless L1) and the L1 evaluation are in [docs/ROADMAP-LAUNCH.md](docs/ROADMAP-LAUNCH.md).

## Quick start

```sh
cargo build --release
Q=target/release/civ1

$Q testnet --validators 4 --dir testnet            # keys, genesis, configs
for i in 0 1 2 3; do $Q run --config testnet/node$i/config.json & done
$Q get --rpc http://127.0.0.1:8650 status

# DePIN lifecycle
$Q keygen --out testnet/sensor.json
$Q enroll --key testnet/faucet.json --node-key testnet/sensor.json --resource sensor --capability field-array \
   --class member --simulated
$Q heartbeat --key testnet/faucet.json --node-key testnet/sensor.json --lease-ms 60000   # node/<id> status -> active
$Q contribute --key testnet/faucet.json --node-key testnet/sensor.json \
   --quantity 4 --unit sample-batch --evidence-file raw.bin --observation-file field.json   # prints event_id
for i in 0 1 2; do
  $Q attest --rpc http://127.0.0.1:865$i --key testnet/node$i/key.json \
     --event <event_id> --verdict accept --label reproduced_result
done
$Q verify-receipt --genesis testnet/genesis.json --event <event_id>
```

RPC endpoints: `GET /status /block/{h} /account/{addr} /node/{id} /contribution/{id} /receipt/{id} /experiment/{id} /validators /genesis`, `POST /tx`, and `GET /metrics` for monitoring ([deploy/monitoring](deploy/monitoring/README.md)).

## Validation

```sh
cargo test --workspace          # 166 tests
cargo clippy --workspace --all-targets -- -D warnings
```

| Suite | What it proves |
|---|---|
| `crypto`, `merkle`, `smt`, `recogniser` unit tests | ML-DSA sign/verify/tamper/context binding; Merkle proofs for every leaf of 1–39-leaf trees; sparse Merkle tree history independence over 3,000 random inserts/updates/deletes, proof verification and tamper rejection; determinism of the recogniser |
| `consensus_sim` (10 tests) | Real engines on a deterministic simulated network with message delays, 10% message loss, a crashed validator, no quorum (no commit), a 2/2 partition (no commit, then heal), catch-up sync, a Byzantine equivocator (no fork, equivocation detected), and an 8-seed randomized adversarial sweep. Every run asserts one block hash per height on every replica.. Regressions: a crashed validator costs few rounds (proposer drawn per round), and re-proposals of another validator's valid block are accepted. |
| `atomicity` | Randomized property test: thousands of valid and invalid transactions of every type; every rejected one must leave the state bit-identical (block building and admission rely on this) |
| `economics` (4 tests + 5 unit tests) | Genesis must allocate exactly 1B CIV1; the per-block fee split reproduces the TOKENOMICS.md table and sums exactly; only certificate signers share validator fees; vesting blocks spending until it unlocks; keyless protocol accounts; the randomized test also checks supply conservation and that supply never rises or crosses the floor |
| `depin_lifecycle` (11 tests) | Quarantine → attestation quorum → acceptance and reward; rejection by more than 1/3; receipt proof verifies and forged, under-quorum or foreign-validator-set proofs fail; replay, forgery, stale and future events, wrong key, wrong resource class, revocation, non-validator and duplicate attestations, experiment self-certification; tampered blocks and certificates rejected |
| `upgrades` (5 tests) | Validator-quorum upgrade scheduling and cancellation; activation at the exact height; header version enforcement; simulated networks where an old binary halts at the boundary, and where too few validators upgrade and the chain halts rather than forks |
| `civ1-node` unit tests (5) | Handshake signatures bind both nonces, chain, genesis, key and context; peer policy and identity pinning; per-IP rate limiter; encrypted key files (round trip, wrong password, tampering, key binding) |
| `e2e_testnet` (4 tests) | 4 real `civ1` processes over TCP: finality and agreement, the full DePIN flow via the CLI, light-client receipt check, one node killed (the others continue), restart (log re-verified, catch-up sync, identical hashes). Upgrade drill: an on-chain scheduled upgrade, the old binary exits cleanly at the boundary and rejoins after "upgrading". Peer admission: a trusted full node syncs, a stranger with a valid key gets no blocks, a wrongly pinned peer is refused. A validator runs from an encrypted key; the explorer is served; a genesis is built from exported public keys only |

## EVM contracts

`contracts/` (Foundry) holds the C1 contract system: the **C1-DePIN-D10 Message Commitment Registry** (hash-chained DePIN commitments), **wCIV1** (1:1 wrapped Civ1, capped at 1B), and **QuantumJobStake** (a bond of at least 0.0009 wCIV1 for the quantum tier, with 7%-maximum slashing dripped over 23 hourly epochs). See [docs/CONTRACTS.md](docs/CONTRACTS.md).

```sh
cd contracts && forge test     # 53 tests incl. fuzz + invariant; security review in docs/audits/
```

## Layout

```
crates/civ1-core   crypto, merkle, sparse Merkle state tree, types, state machine, consensus engine, chain, recogniser, thinline
crates/civ1-node   `civ1` binary: p2p, RPC, block log, CLI
contracts/        Solidity (Foundry): D10 registry, wCIV1, QuantumJobStake
docs/             architecture, roadmap, tokenomics, contracts
docs/guides/      beginner → expert guides for users, operators and developers
deploy/           launch procedure and rehearsal, runbook, install scripts, systemd units, monitoring
```
