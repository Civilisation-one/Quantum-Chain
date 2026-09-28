# Tessarq guides

These guides take you from "what is this?" to changing the consensus-critical core. Each level
assumes the ones before it. Skip ahead if you already know the material.

| Level | You are... | Guides |
|---|---|---|
| **Beginner** | new to Tessarq, maybe new to blockchains | [1. What Tessarq is](beginner/01-what-is-tessarq.md) · [2. Your first local network](beginner/02-your-first-local-network.md) · [3. Glossary](beginner/03-glossary.md) · [Join Testnet-0 and use the faucet](beginner/join-testnet-0.md) |
| **Intermediate** | comfortable on the command line; you want to operate DePIN nodes or understand the economics | [4. The DePIN node lifecycle](intermediate/04-depin-node-lifecycle.md) · [5. CLI and RPC reference](intermediate/05-cli-and-rpc-reference.md) · [6. Token economics](intermediate/06-token-economics.md) · [7. EVM contracts on Sepolia](intermediate/07-evm-contracts-on-sepolia.md) |
| **Advanced** | you run infrastructure or build software that talks to Tessarq | [8. Running a validator network](advanced/08-running-a-validator-network.md) · [9. Protocol internals](advanced/09-protocol-internals.md) · [10. Building a client](advanced/10-building-a-client.md) |
| **Expert** | you change the protocol itself or review its security | [11. Contributing to the core](expert/11-contributing-to-the-core.md) · [12. Security and threat model](expert/12-security-and-threat-model.md) |

## Suggested paths

- **"I want testnet TSRQ."** [Join Testnet-0](beginner/join-testnet-0.md).
- **"I just want to see it work."** 1 → 2 → 4.
- **DePIN node operator.** 1 → 2 → 3 → 4 → 5 → 8.
- **Token holder or economics reviewer.** 1 → 3 → 6 → 7.
- **App or integration developer.** 2 → 5 → 9 → 10.
- **Core contributor or auditor.** 9 → 11 → 12, then [ARCHITECTURE.md](../ARCHITECTURE.md) and the audit in [audits/](../audits/).

## Conventions

- Commands are shown for **bash** (Linux, macOS, Git Bash on Windows). Where PowerShell differs, both are given.
- `$Q` means the `tessarq` binary: `target/release/tessarq` (or `target\release\tessarq.exe` on Windows).
- Example addresses and hashes are from a real run. Yours will be different.
- Each guide keeps **implemented** behaviour (in the code today) separate from **planned** behaviour (specified for v0.2 but not built yet). When they differ, the guide says so.

## Reference documents

These guides explain and link to the canonical specs. If a guide and a spec disagree, the spec and the code win:
[ARCHITECTURE.md](../ARCHITECTURE.md) · [TOKENOMICS.md](../TOKENOMICS.md) · [CONTRACTS.md](../CONTRACTS.md) · [DEPLOYMENTS.md](../DEPLOYMENTS.md) · [ROADMAP-v0.2.md](../ROADMAP-v0.2.md)
