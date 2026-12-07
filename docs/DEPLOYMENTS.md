# Deployments

## Current

**No contract is deployed for CIV1 yet.** `WrappedCIV1`, `QuantumJobStake`, `Civ1Vault` and
`IdentityRegistry` are deployed fresh when the network they serve exists: `script/Deploy.s.sol`
and `script/DeployVault.s.sol`, as [CONTRACTS.md](CONTRACTS.md) describes. Record each deployment
here when it is made: network, address, deploy transaction, block, and the configuration read
back from the chain.

One contract from the earlier test deployments is still in use: the **D10 registry on Sepolia**.
It carries no project name, and it holds the first commitment, the security review
([below](#first-d10-commitment-the-security-review-still-current)).

| Contract | Network | Address | Deploy tx | Block |
|---|---|---|---|---|
| C1-DePIN-D10 Message Commitment Registry | Ethereum Sepolia (11155111) | [`0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515`](https://sepolia.etherscan.io/address/0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515) | `0x7e9fdc6a5133ef6ee9004021d771c0cb3f9d5091621ab2c9e0ec32f614fa9fe7` | 11773507 |

Its source (`CivilisationOneD10.sol`) is left byte-identical on purpose, so that source
verification against the deployed bytecode still works. Its administrator and only authorised
submitter is still the deployer, `0x1Cbcfa76FA3d896c680BBa45E2371699Cb2D8fB7`.

### Before any deployment that matters

- **Admin roles go to a multisig**, not a single key: D10 ownership (`acceptOwnership` from the new owner), and `DEFAULT_ADMIN_ROLE` on wCIV1 and QuantumJobStake (transfers take effect after their 3-day delay).
- **Operational roles are granted deliberately:** `BRIDGE_ROLE` and `PAUSER_ROLE` on wCIV1, `SLASHER_ROLE` on QuantumJobStake, and D10 submitter authorisation for the anchor relayer.
- **The slash sink is the rewards-pool address**, not the deployer.
- **Source is published and verified** on the block explorer (`forge verify-contract` for each address).
- **The contracts have been audited by someone outside the team.** The review in `docs/audits/` is internal.

## Retired: Sepolia test deployments of 2026-09-24 and 2026-09-25

Two rounds of test contracts were deployed on Sepolia while the project carried earlier names.
Their wrapped tokens and stake contracts have those names fixed on-chain. **They are retired and
must not be used**; they are listed so that nobody mistakes them for the real thing.

| Contract | Round | Address |
|---|---|---|
| Wrapped token | 2026-09-25 | `0xA30E893B28Cc59Fce57CA33A99c942fB947E0a0d` |
| QuantumJobStake | 2026-09-25 | `0xe9EFE9de0fc1A3B0b1584ce2bf4245943678Ac99` |
| Wrapped token | 2026-09-24 | `0xcbea3dA6e36E70562b5229A80900657d42F164a8` |
| QuantumJobStake | 2026-09-24 | `0x366506e5Ac2D6Bc1dCA725F3a1FB9930abF32BF5` |

Each wrapped token had a supply of 0 when it was retired: nothing was ever bridged. The deploy
logs are in this repository's history (`contracts/broadcast/`, removed on 2026-11-30).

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
