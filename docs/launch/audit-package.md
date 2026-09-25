# Tessarq external audit package

**Purpose:** send this to audit firms (who to ask and a ready request: [audit-outreach.md](audit-outreach.md)) to request scope and quotes. It says what Tessarq is, what
to review, what the system claims, and what we already know is missing. Request quotes from 2–3
firms with **Rust consensus/cryptography** experience, and separately from firms with
**Solidity** experience, since the ideal firm for each half may differ.

## What Tessarq is (for the auditor)

A standalone Layer-1 blockchain for decentralised physical infrastructure (DePIN):

- **Consensus:** Tendermint-style BFT with instant finality; a stake-weighted proposer drawn per (height, round).
- **Cryptography:** post-quantum end to end: ML-DSA-65 (FIPS 204) for every transaction, vote, proposal and node message, each under its own context string; SHA3-256 with domain separation.
- **DePIN evidence lifecycle:** node-signed contributions are quarantined, then accepted or rejected by validator attestation quorum, with light-client-verifiable receipts.
- **State:** a canonical sparse Merkle tree, versioned protocol upgrades, and a fixed 1B-token supply with a quadratic fee burn.

Repository: `github.com/Civilisation-one/Quantum-Chain` (to be renamed), branch `main`. Design
docs: `docs/ARCHITECTURE.md`, `docs/TOKENOMICS.md`, `docs/CONTRACTS.md`, and the threat model
in `docs/guides/expert/12-security-and-threat-model.md`.

## Scope

### Part 1: native chain (Rust), highest priority

| Component | Files | Lines (approx., excl. blanks and comments) | Focus |
|---|---|---|---|
| Consensus engine | `crates/tessarq-core/src/consensus.rs` | 550 | Safety and liveness under <1/3 Byzantine power; locking, valid-value re-proposal, round skip, equivocation handling, proposer selection |
| State machine | `state.rs`, `chain.rs`, `types.rs`, `genesis.rs` | 1,250 | Transaction validation and atomicity, replay protection, DePIN rules, block validity, mempool admission |
| Economics | `economics.rs` | 200 (incl. tests) | Supply conservation, the fee split and burn floor, vesting, keyless protocol accounts |
| State tree and proofs | `smt.rs`, `merkle.rs`, `ReceiptProof` in `chain.rs` | 280 (incl. tests) | Canonical form, proof soundness, domain separation |
| Cryptography usage | `crypto.rs` | 180 | ML-DSA usage and context binding, hashing, key handling |
| Node | `crates/tessarq-node/src/*.rs` | 1,960 (incl. `compact.rs` unit tests) | P2P framing and handshake, compact proposals and transaction fetches (`compact.rs`), sync, persistence, state snapshots and replay, RPC exposure, the upgrade halt |

About **4,600 lines** in total (counted 2026-09-25). Tests (about 1,800 lines) are in `crates/*/tests/`, plus unit tests inside some modules.

### Part 2: EVM contracts (Solidity), Ethereum Sepolia today

| Contract | Lines | Notes |
|---|---|---|
| `CivilisationOneD10.sol` | 145 | Hash-chained commitment registry; deployed and holding an anchored audit commitment |
| `WrappedTSRQ.sol` | 80 | Bridged ERC-20, mint cap and rate limit, pause |
| `QuantumJobStake.sol` | 168 | Stake with 7% maximum slash dripped over 23 epochs |

Prior internal review: `docs/audits/2026-09-24-c1-contracts.md`.

## Claims the audit should try to break

1. No two conflicting blocks are ever finalised while less than 1/3 of voting power is Byzantine.
2. Blocks keep being finalised when more than 2/3 of voting power is honest, connected and time-synchronised (including with a crashed or Byzantine proposer).
3. A rejected transaction leaves state bit-identical (block building and admission apply transactions in place).
4. Every replica computes the same state root. The incrementally maintained tree always equals a from-scratch rebuild.
5. Supply never increases, never falls below 850M TSRQ, and `Σ balances + collected fees = total supply`.
6. Signatures can't be replayed across message types, chains, or (for node messages) sequence numbers.
7. A receipt proof verifies only for a record included in a state root finalised by >2/3 of the genesis validator power.
8. A node whose binary can't execute a scheduled protocol version halts instead of forking.
9. A node resuming from an on-disk state snapshot ends up in exactly the state full replay would produce, and refuses a snapshot that doesn't match its certified block log.
10. A block rebuilt from a compact proposal (transaction hashes, filled from the mempool or fetched from peers) is exactly the block the proposer signed; a peer can't make others build or fetch a different one.

## Evidence we can provide

- 69 automated tests, including: a deterministic network simulator with loss, partitions, crashes and an equivocating validator; a 64-seed Byzantine sweep; a randomized atomicity and supply-conservation property test; sparse Merkle tree history-independence tests; 4-process end-to-end tests including an upgrade drill, restarts from a state snapshot (and from a corrupted one), and compact-proposal propagation.
- Two consensus liveness bugs found and fixed on 2026-09-25, with regression tests (see ARCHITECTURE.md §4.2). We'd like particular scrutiny of the engine around them.

## Known limitations (out of scope, or report only)

- The `ml-dsa` crate (0.1.1) is **unaudited** by its authors. We'd like advice on replacing it with an audited implementation.
- P2P peers authenticate with an ML-DSA handshake and validators admit only known identities, but the stream isn't encrypted after the handshake; hybrid post-quantum transport is planned. Please review the handshake (`crates/tessarq-node/src/handshake.rs`).
- No staking or slashing yet: the Mainnet Beta runs a fixed, identified validator set.
- Validator keys are encrypted at rest (Argon2id + XChaCha20-Poly1305, `crates/tessarq-node/src/config.rs`), with the password on the same host; HSM or remote-signer support is planned.

## What we'd like to receive

A findings report with severity ratings, a fix-review round, and permission to publish the final
report, which we'd anchor on Ethereum via D10, as we did for the internal review.

## Timeline

We're targeting a Mainnet Beta around **2026-12-21** and would like the audit to start by
**early November 2026**. We can freeze the audited commit on request.
