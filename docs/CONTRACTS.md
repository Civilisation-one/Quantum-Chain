# C1 contract system (EVM)

The native Tessarq (Rust) is where DePIN evidence is verified, by validator consensus and deterministic verifiers. The EVM contracts are the **public anchoring and wrapped-token layer** on **Ethereum**: the Sepolia testnet (chain id 11155111) first, then Ethereum mainnet after an external audit:

```
Physical event → signed receipt (ML-DSA) → verification on Tessarq → C1-DePIN-D10 commitment (EVM) → reward/audit
                                                                  wTSRQ ⇄ native TSRQ (bridge)
                                                                  QuantumJobStake (wTSRQ bond for the quantum tier)
```

| Contract | File | Role |
|---|---|---|
| **C1-DePIN-D10 Message Commitment Registry** | `contracts/src/CivilisationOneD10.sol` | Stores only commitments `C_i = keccak256(chainid, registry, nodeId, type, H(payload), C_{i-1}, τ, nonce)` as a per-node hash chain. It proves a record **existed** at a time with a provenance link. It does not prove the record was **true**. |
| **wTSRQ** | `contracts/src/WrappedTSRQ.sol` | ERC-20 (9 decimals, permit). Minted 1:1 only against finalised Tessarq lock transactions (each lock used once), burned to redeem. Hard cap of 1B, the native supply. |
| **QuantumJobStake** | `contracts/src/QuantumJobStake.sol` | wTSRQ bond that gates the quantum tier: **≥ 0.0009 wTSRQ**. Slashing up to **7%**, dripped over **23 one-hour epochs**; the account is jailed and its stake frozen during the drip; every slash must cite a unique D10 `DISPUTE` commitment; slashed wTSRQ goes to the rewards pool. |

## D10: follows the provided design, with these hardening changes

The interface, message types, commitment formula, `verifyPayload`, and "commitments only, no raw data" rule are kept as specified. Changes:

1. **The hash chain is enforced.** The design describes the audit chain `C_0 → C_1 → … → C_n`, but the draft accepted any `previousCommitment`. The contract now requires `previousCommitment == latestCommitment[nodeId]` (zero for a node's first entry), so a node's history can't fork, skip or be spliced. Timestamps must also be non-decreasing along a node's chain and non-zero.
2. **The administrator can be rotated.** The draft's `immutable administrator` could never be replaced if lost or compromised. It now uses OpenZeppelin `Ownable2Step` (the new admin must accept). `administrator()` is still exposed for compatibility. The deployer passes the admin address explicitly, so it can be a multisig from the start.
3. **Hash-function note.** The EVM uses **Keccak-256**, while Tessarq natively uses **SHA3-256**, a different function (the padding differs). The payload hash anchored in D10 is `keccak256(evidence)`, which `verifyPayload` requires. The Tessarq relayer must compute Keccak for anchors, not reuse Tessarq's SHA3 digests.

**Receipts:** the design's receipt `R_i = (n_i, τ_i, m_i, h_i, c_{i-1}, σ_i, v_i)` maps as follows. `n, τ, m, h, c_{i-1}` are stored in D10. `σ_i` (the ML-DSA node signature, 3309 B, too expensive to verify on the EVM) and `v_i` (the verification result) live on Tessarq, where the signature is checked and the validators' verdict is final. D10 anchors that finalised outcome.

## Trust model and known limits

- **Bridge (wTSRQ).** Tessarq validators sign with ML-DSA, which the EVM can't verify economically, so `BRIDGE_ROLE` must be a **threshold committee attested by the Tessarq validator set**. The EVM side of the bridge is only as strong as that committee and its classical ECDSA keys, and is **not post-quantum**. A zero-knowledge proof of ML-DSA commit certificates is the path to closing this gap.
- **Anchoring authority.** Only authorised submitters (the Tessarq anchor relayer) can register in D10. An anchor is only as trustworthy as the Tessarq finality behind it.
- **The quantum-tier bond is small.** The maximum 7% slash of the 0.0009 wTSRQ minimum is 0.000063 wTSRQ. The bond works as an access gate and a Sybil speed bump, not as a strong economic deterrent. Deterrence mainly comes from forfeited rewards and permanent penalty history. `minStake` can be raised by the admin (via governance) if abuse appears.
- **Internally reviewed; not externally audited.** See [audits/2026-09-24-c1-contracts.md](audits/2026-09-24-c1-contracts.md): 2 high, 3 medium and 3 low findings. All but one are fixed; the remaining high finding (the bridge's ECDSA committee is not post-quantum) is architectural and has mitigations (daily mint limit, mint pause). Deploy to testnets only until an independent audit is done.
- **Circuit breakers.** wTSRQ minting is limited to `mintLimitPerWindow` per day (default 10M) and can be paused by `PAUSER_ROLE`; redemptions are never paused. A QuantumJobStake account can be slashed only once per 23-hour drip, and each D10 `DISPUTE` commitment can be used once.

## Build and test

```sh
cd contracts
forge build
forge test          # unit tests, 2,000-run fuzz tests, and the stake-conservation invariant
ADMIN=0x... REWARDS_POOL=0x... forge script script/Deploy.s.sol --rpc-url $SEPOLIA_RPC_URL --verify --broadcast --account deployer
```

Once deployed, the contracts can be read independently with the Singularity MCP plugin (`read_contract` and `transaction` on Sepolia) and on sepolia.etherscan.io.
