# Becoming a Tessarq validator (Testnet-0 → Mainnet Beta)

**Purpose:** send this to prospective validator operators. Tessarq is a post-quantum Layer-1 for
decentralised physical infrastructure (DePIN). We're looking for **7–10 independent
organisations** to run validators, first on Testnet-0 and then on the permissioned Mainnet Beta.

## Why independent operators matter

A blockchain is only as trustworthy as the independence of its validators. Tessarq finalises a
block when validators holding more than 2/3 of voting power sign it, and it stays safe while less
than 1/3 misbehave. That guarantee means little if one organisation runs most of the validators.
Your participation is what makes the network credible.

## What running a validator involves

| | Requirement |
|---|---|
| **Machine** | A dedicated Linux server or VM: 4+ cores, 16 GB RAM, 200 GB SSD to start. Post-quantum signatures are CPU-heavy but modest at this scale. |
| **Network** | Stable connection; static IP or DNS name; ~50 Mbit/s. Every transaction is ≥ 5 KB because post-quantum signatures are large. |
| **Clock** | NTP or chrony enabled. Blocks more than 10 s ahead of your clock are rejected. |
| **Security** | The validator key is generated on your server, encrypted at rest, and never shared; you send only its public key. Remote-signer or HSM support is coming. |
| **Availability** | Aim for high uptime. A validator that's offline costs the network a round whenever it's chosen to propose. |
| **Upgrades** | Install new releases before scheduled protocol upgrades. A node on an old release stops cleanly at the upgrade height, so operators need to be reachable. |
| **Communication** | A named contact, and a channel (e.g. a private chat) for coordinating upgrades and incidents. |

Testnet-0 runs on a private mesh (VPN or WireGuard) because transport encryption is still being
built. Validators never need to expose ports to the public internet.

## What validators receive

- **Protocol income:** validators share a growing part of transaction fees, split pro rata by power among the validators that signed each block (see `docs/TOKENOMICS.md`). Fee income is small at first because of the early fee burn.
- **Bootstrap delegations:** the genesis allocation reserves 50M TSRQ for delegation to early independent validators. The mechanism arrives with staking.
- **Testnet participation:** the genesis allocation reserves 50M TSRQ for early DePIN and testnet operators (1-year vesting). The distribution rules are still to be defined.

Commercial terms beyond the protocol (for example service agreements for the Mainnet Beta) are
**to be agreed** individually.

## Process and timeline

1. **Now:** an intro call. You receive the operator guide (`docs/guides/advanced/08-running-a-validator-network.md`) and the step-by-step runbook (`deploy/README.md`).
2. **Testnet-0 (target: mid-October 2026):** generate your validator key on your own machine, send us only its public key and address, and join the mesh.
3. **Public testnet (November):** a 24-hour soak, upgrade drills and incident exercises.
4. **Genesis rehearsals (December):** two full rehearsals; you independently verify the genesis hash.
5. **Mainnet Beta (target: 2026-12-21).**

## Candidate tracker (internal)

| Organisation | Contact | Region | Infra | Status | Notes |
|---|---|---|---|---|---|
| | | | | Contacted / Interested / Testnet-0 / Committed | |

Aim for diversity: different organisations, hosting providers, jurisdictions and regions. No
single operator, provider or country should control 1/3 of voting power.
