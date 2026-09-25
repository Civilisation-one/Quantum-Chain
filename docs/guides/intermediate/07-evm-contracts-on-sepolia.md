# 7. EVM contracts on Sepolia

**Level:** intermediate · **Time:** 20 minutes · **Needs:** [Foundry](https://book.getfoundry.sh/getting-started/installation) (`cast`, `forge`)

Tessarq has a second, smaller half that runs on **Ethereum's Sepolia testnet**. It doesn't verify
anything by itself. It's the **public anchor** and the **wrapped-token** layer:

```
device signs (ML-DSA) → Tessarq validators verify → commitment anchored on Ethereum (D10) → anyone can audit
                                               wTSRQ ⇄ native TSRQ (bridge)
                                               QuantumJobStake (bond for the quantum tier)
```

Canonical docs: [CONTRACTS.md](../../CONTRACTS.md) (design) and [DEPLOYMENTS.md](../../DEPLOYMENTS.md) (addresses).

## The three contracts

| Contract | Sepolia address | In one sentence |
|---|---|---|
| **C1-DePIN-D10 registry** | `0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515` | An append-only, per-node hash chain of commitments that proves a record **existed** at a time, not that it's **true** |
| **wTSRQ** | `0xA30E893B28Cc59Fce57CA33A99c942fB947E0a0d` | An ERC-20 token with 9 decimals, minted 1:1 only against TSRQ locked on the native chain, and capped at 1B |
| **QuantumJobStake** | `0xe9EFE9de0fc1A3B0b1584ce2bf4245943678Ac99` | The wTSRQ bond (at least 0.0009) that gates the quantum tier, slashable up to 7% over 23 hours |

## Read them yourself

You need no wallet and no funds for reading. Use any public Sepolia RPC:

```sh
RPC=https://ethereum-sepolia-rpc.publicnode.com

# wTSRQ
cast call 0xA30E893B28Cc59Fce57CA33A99c942fB947E0a0d "symbol()(string)"          --rpc-url $RPC
cast call 0xA30E893B28Cc59Fce57CA33A99c942fB947E0a0d "MAX_SUPPLY()(uint256)"     --rpc-url $RPC   # 1e18 base units = 1B wTSRQ
cast call 0xA30E893B28Cc59Fce57CA33A99c942fB947E0a0d "totalSupply()(uint256)"    --rpc-url $RPC   # 0: nothing bridged yet

# QuantumJobStake
cast call 0xe9EFE9de0fc1A3B0b1584ce2bf4245943678Ac99 "minStake()(uint256)"       --rpc-url $RPC   # 900000 = 0.0009 wTSRQ
cast call 0xe9EFE9de0fc1A3B0b1584ce2bf4245943678Ac99 "MAX_SLASH_BPS()(uint256)"  --rpc-url $RPC   # 700 = 7%

# D10
cast call 0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515 "commitmentCount()(uint256)" --rpc-url $RPC
```

Or open them on <https://sepolia.etherscan.io>.

## Try it: prove a document hasn't changed

The first D10 commitment anchors the security review report. From the repository root, this asks
Ethereum whether your copy of the report matches the anchored one byte for byte:

```sh
cast call 0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515 "verifyPayload(bytes32,bytes)(bool)" \
  0x33ce8bda0b9751e604f478607996170d7f49ae163b7480e34faf154109e84591 \
  0x$(xxd -p docs/audits/2026-09-24-c1-contracts.md | tr -d '\n') --rpc-url $RPC
```

It prints `true`. Edit one character of the file, run it again, and it prints `false`. That's the
whole idea of D10: **tamper evidence for anything you anchor**.

## How D10 commitments chain

Each commitment is:

```
C_i = keccak256(chainid, registry, nodeId, type, keccak256(payload), C_{i-1}, timestamp, nonce)
```

The contract **requires** `C_{i-1}` to be the node's latest commitment (zero for its first). A
node's history is therefore a single unbroken chain: it can't fork, skip entries or have entries
spliced in. Timestamps must be non-decreasing along the chain.

> **Hash gotcha.** Ethereum uses **Keccak-256**. Native Tessarq uses **SHA3-256**. They're different
> functions: same family, different padding. Anything anchored in D10 must be hashed with Keccak.
> A Tessarq evidence hash can't be reused as-is.

## Trust model, briefly

- **The bridge isn't post-quantum.** Ethereum can't cheaply verify ML-DSA signatures, so wTSRQ is minted by a committee holding classical ECDSA keys. Safeguards: each Tessarq lock can be used once, a 10M-per-day mint limit, and a pause switch. Redemption can never be paused.
- **Admin keys are still held by the deployer.** Moving them to a multisig is pending ([DEPLOYMENTS.md](../../DEPLOYMENTS.md#pending-before-wider-use)).
- **Internally reviewed, not externally audited.** [Audit report](../../audits/2026-09-24-c1-contracts.md). Testnet only.

## Build and test the contracts

```sh
cd contracts
forge build
forge test          # unit tests, fuzz tests and a stake-conservation invariant
```
