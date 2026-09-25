# Deployments

## Current: Ethereum Sepolia (chain id 11155111), 2026-09-25, after the rename to Tessarq

The project was renamed from Quantum Mesh Chain (QMC) to **Tessarq**, with the token **TSRQ**.
The wrapped token and the stake contract were redeployed under the new names. The **D10 registry
was kept**: it is name-neutral, and it holds the anchored audit commitment and each node's hash
chain. For that reason its source (`CivilisationOneD10.sol`) is intentionally left byte-identical,
so source verification against the deployed bytecode still works.

Deployed with `script/Deploy.s.sol` and `D10=0x0D8C…3515` (reuse). The raw broadcast log is
`contracts/broadcast/Deploy.s.sol/11155111/run-1790329897188.json`.

| Contract | Address | Deploy tx | Block | Gas |
|---|---|---|---|---|
| C1-DePIN-D10 Message Commitment Registry (kept) | [`0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515`](https://sepolia.etherscan.io/address/0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515) | `0x7e9fdc6a5133ef6ee9004021d771c0cb3f9d5091621ab2c9e0ec32f614fa9fe7` | 11773507 | (2026-09-24) |
| **wTSRQ (Wrapped Tessarq)** | [`0xA30E893B28Cc59Fce57CA33A99c942fB947E0a0d`](https://sepolia.etherscan.io/address/0xA30E893B28Cc59Fce57CA33A99c942fB947E0a0d) | `0x362ccb66de0bb9e9ff7d1ed6b875676d6c0ec8a12ac7e10cf782109806461835` | 11778436 | 2,626,320 |
| **QuantumJobStake** | [`0xe9EFE9de0fc1A3B0b1584ce2bf4245943678Ac99`](https://sepolia.etherscan.io/address/0xe9EFE9de0fc1A3B0b1584ce2bf4245943678Ac99) | `0xef153f15883357a10f1586689fd01c811fbb358c09d6ecd68ab73a65cf1292d2` | 11778436 | 2,380,130 |

### Configuration verified on-chain after the redeploy

| Check | Value |
|---|---|
| wTSRQ name, symbol, decimals | Wrapped Tessarq, wTSRQ, 9 |
| wTSRQ `MAX_SUPPLY` / daily mint limit / supply | 1,000,000,000 / 10,000,000 / 0 (in whole tokens) |
| wTSRQ `defaultAdmin` | deployer |
| QuantumJobStake → wTSRQ, D10 | `0xA30E…0a0d`, `0x0D8C…3515` |
| `minStake` / `MAX_SLASH_BPS` / `DRIP_EPOCHS` / `EPOCH` | 900,000 units = **0.0009 wTSRQ** / 700 (7%) / 23 / 3600 s |
| Slash sink | deployer (pending: rewards pool) |
| D10 audit anchor | `verifyPayload(0x33ce…4591, report)` still returns **true** |

### Pending before wider use

- **Hand admin roles to a multisig.** The deployer currently holds D10 ownership, the wTSRQ and QuantumJobStake `DEFAULT_ADMIN_ROLE`, and is the slash sink. wTSRQ and QuantumJobStake admin transfers take effect after their 3-day delay; D10 needs `acceptOwnership` from the new owner.
- **Grant operational roles:** `BRIDGE_ROLE` and `PAUSER_ROLE` on wTSRQ, `SLASHER_ROLE` on QuantumJobStake, and D10 submitter authorisation for the anchor relayer.
- **Set the rewards-pool address** as the slash sink.
- **Publish verified source on Etherscan** (needs `ETHERSCAN_API_KEY`): `forge verify-contract` for each address. D10 must be verified against its unchanged source.

---

## Superseded: Ethereum Sepolia, 2026-09-24 (as Quantum Mesh Chain)

Kept for the record. **wQMC and the first QuantumJobStake are superseded** by the contracts
above and must not be used. The D10 registry from this deployment is still the current one.

Source: commit `b7183ca` (`contracts/`, Solidity 0.8.28, OpenZeppelin v5.7.0), deployed with `script/Deploy.s.sol`. The raw broadcast log is `contracts/broadcast/Deploy.s.sol/11155111/run-1790270701370.json`.

| Contract | Address | Deploy tx | Block |
|---|---|---|---|
| C1-DePIN-D10 Message Commitment Registry | [`0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515`](https://sepolia.etherscan.io/address/0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515) | `0x7e9fdc6a5133ef6ee9004021d771c0cb3f9d5091621ab2c9e0ec32f614fa9fe7` | 11773507 |
| wQMC (Wrapped QMC) | [`0xcbea3dA6e36E70562b5229A80900657d42F164a8`](https://sepolia.etherscan.io/address/0xcbea3dA6e36E70562b5229A80900657d42F164a8) | `0x4b4211225a2768749c5298a44f7e05a43b1befb8dd0e792ab3ad06b8c1cde807` | 11773508 |
| QuantumJobStake | [`0x366506e5Ac2D6Bc1dCA725F3a1FB9930abF32BF5`](https://sepolia.etherscan.io/address/0x366506e5Ac2D6Bc1dCA725F3a1FB9930abF32BF5) | `0xc0ce06b26288b134d0b5c594cae9995ee9581b908f2e3b35434984ba4c130eac` | 11773509 |

Deployer: `0x1Cbcfa76FA3d896c680BBa45E2371699Cb2D8fB7`. The key is in the local encrypted Foundry keystore `qmc-deployer`. Total deployment gas: 5,973,385.

### Configuration verified on-chain after that deployment

| Check | Value |
|---|---|
| D10 administrator / authorised submitter | deployer / `true` |
| wQMC name, symbol, decimals | Wrapped QMC, wQMC, 9 |
| wQMC `MAX_SUPPLY` / daily mint limit / supply | 1,000,000,000 / 10,000,000 / 0 |
| QuantumJobStake → wQMC, D10 | wired to the addresses above |
| `minStake` | 900,000 units = **0.0009 wQMC** |
| `MAX_SLASH_BPS` / `DRIP_EPOCHS` / `EPOCH` | 700 (7%) / 23 / 3600 s |

### First D10 commitment: the security review (still current)

| | |
|---|---|
| Message type | `AUDIT` (8) |
| Node ID | `keccak256("civilisation-one/quantum-chain/core-team")` = `0xe8f64a80…7dcd` |
| Payload | `keccak256` of `docs/audits/2026-09-24-c1-contracts.md` as committed in `5e78850` = `0xb321734f6e9a777b052e19c391b9b231b3d32ec7d6505969ffae96d632cf5a74` |
| Commitment ID | `0x33ce8bda0b9751e604f478607996170d7f49ae163b7480e34faf154109e84591` |
| Tx / block | `0xab7e18b166baf8a308028ccfc97542b7b6068e501b7d744d02ebbaa5a49e4a4b` / 11773512 |
| On-chain check | `verifyPayload(report)` = **true**; `verifyPayload(report + 1 byte)` = **false** |

Anyone can check that the report is unchanged since it was anchored:

```sh
cast call 0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515 "verifyPayload(bytes32,bytes)(bool)" \
  0x33ce8bda0b9751e604f478607996170d7f49ae163b7480e34faf154109e84591 \
  0x$(xxd -p docs/audits/2026-09-24-c1-contracts.md | tr -d '\n') --rpc-url https://ethereum-sepolia-rpc.publicnode.com
```

`.gitattributes` marks `docs/audits/**` as `-text`, so git never rewrites its line endings and a checkout on any OS gives the anchored bytes.
