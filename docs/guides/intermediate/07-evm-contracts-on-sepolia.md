# 7. EVM contracts on Sepolia

**Level:** intermediate · **Time:** 20 minutes · **Needs:** [Foundry](https://book.getfoundry.sh/getting-started/installation) (`cast`, `forge`)

CIV1 has a second, smaller half that runs on **Ethereum's Sepolia testnet**. It doesn't verify
anything by itself. It's the **public anchor** and the **wrapped-token** layer:

```
device signs (ML-DSA) → CIV1 validators verify → commitment anchored on Ethereum (D10) → anyone can audit
                                               wCIV1 ⇄ native CIV1 (bridge)
                                               QuantumJobStake (bond for the quantum tier)
```

Canonical docs: [CONTRACTS.md](../../CONTRACTS.md) (design) and [DEPLOYMENTS.md](../../DEPLOYMENTS.md) (addresses).

## The three contracts

| Contract | Sepolia address | In one sentence |
|---|---|---|
| **C1-DePIN-D10 registry** | `0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515` | An append-only, per-node hash chain of commitments that proves a record **existed** at a time, not that it's **true** |
| **wCIV1** | not deployed yet | An ERC-20 token with 9 decimals, minted 1:1 only against CIV1 locked on the native chain, and capped at 1B |
| **QuantumJobStake** | not deployed yet | The wCIV1 bond (at least 0.0009) that gates the quantum tier, slashable up to 7% over 23 hours |

## Read them yourself

You need no wallet and no funds for reading. Use any public Sepolia RPC:

```sh
RPC=https://ethereum-sepolia-rpc.publicnode.com

# D10
cast call 0x0D8CB2d3D08B920e8396E89c76be1d76E5D73515 "commitmentCount()(uint256)" --rpc-url $RPC
```

wCIV1 and QuantumJobStake aren't deployed for CIV1 yet ([DEPLOYMENTS.md](../../DEPLOYMENTS.md)). To
read them, deploy them to a local chain first (`anvil`, then `script/Deploy.s.sol` as in
[CONTRACTS.md](../../CONTRACTS.md)) and put the addresses it prints in `WCIV1` and `STAKE`:

```sh
cast call $WCIV1 "symbol()(string)"         --rpc-url $RPC   # wCIV1
cast call $WCIV1 "MAX_SUPPLY()(uint256)"    --rpc-url $RPC   # 1e18 base units = 1B wCIV1
cast call $WCIV1 "totalSupply()(uint256)"   --rpc-url $RPC   # 0: nothing bridged yet
cast call $STAKE "minStake()(uint256)"      --rpc-url $RPC   # 900000 = 0.0009 wCIV1
cast call $STAKE "MAX_SLASH_BPS()(uint256)" --rpc-url $RPC   # 700 = 7%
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

> **Hash gotcha.** Ethereum uses **Keccak-256**. Native CIV1 uses **SHA3-256**. They're different
> functions: same family, different padding. Anything anchored in D10 must be hashed with Keccak.
> A CIV1 evidence hash can't be reused as-is.

## Trust model, briefly

- **The bridge isn't post-quantum.** Ethereum can't cheaply verify ML-DSA signatures, so wCIV1 is minted by a committee holding classical ECDSA keys. Safeguards: each CIV1 lock can be used once, a 10M-per-day mint limit, and a pause switch. Redemption can never be paused.
- **A single key must not hold the admin roles.** They go to a multisig before any deployment that matters ([DEPLOYMENTS.md](../../DEPLOYMENTS.md#before-any-deployment-that-matters)).
- **Internally reviewed, not externally audited.** [Audit report](../../audits/2026-09-24-c1-contracts.md). Testnet only.

## Build and test the contracts

```sh
cd contracts
forge build
forge test          # unit tests, fuzz tests and a stake-conservation invariant
```
