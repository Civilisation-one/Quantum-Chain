# 1. What QMC is

**Level:** beginner · **Time:** 10 minutes · **Needs:** nothing

Quantum Mesh Chain (QMC) is a blockchain for **DePIN**: decentralised physical infrastructure
networks. Real-world devices such as sensors, compute servers, storage boxes and network relays do
useful work. QMC records that work in a way that nobody can quietly rewrite, and pays for it only
after independent checks.

## The problem it solves

Say a weather sensor on a roof reports "I collected 4 batches of readings." Why would anyone
believe it? The sensor's owner has every reason to exaggerate if exaggeration gets paid.

QMC answers this in three steps:

1. **The device signs its claim** with its own cryptographic key, so nobody else can forge a claim in its name.
2. **Every new claim starts in quarantine.** It isn't trusted and nothing is paid.
3. **Independent validators review it.** The claim is accepted, and the reward paid, only when validators holding more than two-thirds of the voting power agree.

The result is a **receipt**. Anyone can check it later using only one public file (`genesis.json`), without trusting any server.

## The main ideas, in plain words

**A blockchain** is a shared ledger that many computers keep identical copies of. New entries are grouped into **blocks**, and each block points to the previous one, so changing history means redoing everything after it.

**Validators** are the computers that agree on each new block. QMC uses a voting method called **BFT consensus** (Byzantine fault tolerance). A block is **final** as soon as validators with more than 2/3 of the voting power sign it. There is no "wait for 6 confirmations" and no reorganisation afterwards. This stays safe as long as less than 1/3 of the voting power is dishonest.

**Post-quantum cryptography.** Most blockchains sign with elliptic-curve keys, which a large enough quantum computer could break. QMC signs everything with **ML-DSA-65**, a US government standard (FIPS 204) designed to resist quantum computers. That is what "quantum" in the name means: *quantum-resistant*. QMC does **not** run on quantum hardware.

**A node** has two meanings in this project, so watch the context:

- A **validator node** runs the `qmc` software and takes part in consensus.
- A **DePIN node** is a physical device (a sensor, a server) enrolled on the chain to do work.

**The operator** is the person or organisation responsible for a DePIN node. Operator and device have **separate keys**, and both must sign when the device is enrolled.

## What QMC does *not* claim

This matters as much as what it does:

- **A receipt doesn't prove the physical work happened.** It proves that more than 2/3 of validator power reviewed the claim and what label they gave it. Validators can be fooled by good forgeries, and the design says so openly.
- **The on-chain "AI" assessment is advisory.** A deterministic pattern check scores sensor data, but only validator votes decide acceptance.
- **It isn't production-ready.** The current version is `0.2.0-dev`. The network layer isn't encrypted yet and the cryptography library is unaudited. See [guide 12](../expert/12-security-and-threat-model.md).

## The pieces of the project

| Piece | What it is | Where |
|---|---|---|
| **The chain** | The blockchain itself, written in Rust | `crates/qmc-core`, `crates/qmc-node` |
| **The `qmc` program** | One binary that runs a node *and* acts as the command-line tool | built from `crates/qmc-node` |
| **The EVM contracts** | Smart contracts on Ethereum's Sepolia testnet: a public commitment registry, a wrapped token (wQMC) and a staking contract | `contracts/` |
| **The token (QMC)** | Pays fees and rewards. The v0.2 plan fixes supply at 1 billion. | [TOKENOMICS.md](../../TOKENOMICS.md) |

## Next

[Guide 2](02-your-first-local-network.md) runs a 4-validator QMC network on your own computer in
about 15 minutes. If a word here was unfamiliar, see the [glossary](03-glossary.md).
