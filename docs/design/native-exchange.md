# Native exchange on Tessarq: design

**Status:** proposal, 2026-09-27. Owner decision: TSRQ gets its market **on Tessarq itself**, as an
exchange built into the protocol, not a pool on another chain (see
[mainnet-readiness.md](../launch/mainnet-readiness.md), C1–C2).

**Implementation status (2026-09-28):** the deterministic constant-product AMM and LP-share arithmetic
live in `tessarq-core::amm`. Protocol v3's chain-side multi-asset ledger and bridge accounting are
implemented on the v3 feature branch: an authenticated asset registry, sparse-Merkle asset balances,
`TransferAsset`, quorum-approved `RegisterAsset` / `BridgeMint`, replay-protected deposits,
`BridgeBurn`, sequential withdrawals, supply caps and snapshot persistence. The Ethereum vault,
relayer and live USDC are **not** implemented or deployed yet, so no real bridged USDC exists on
Tessarq. AMM pool transactions remain disabled until v3 is merged and then wired into state.

## What it takes

A market needs a second asset to trade TSRQ against. Tessarq has only TSRQ, so the exchange has
four parts, each a protocol change shipped through the upgrade mechanism:

```
 Ethereum                               Tessarq
 ┌──────────────┐   deposits    ┌───────────────────────────┐
 │ TessarqVault │ ────────────▶ │ 1. Multi-asset ledger     │
 │ (locks USDC) │ ◀──────────── │ 2. Bridge mint / burn     │
 └──────────────┘  withdrawals  │ 3. AMM pools (TSRQ/USDC)  │
        ▲                       │ 4. Protocol-owned liquidity│
        └── bridge committee ───┤    from the liquidity bucket│
            (k-of-n, watches    └───────────────────────────┘
             both chains)                    ▲
                                  5. Wallet (ML-DSA in the browser)
```

## 1. Multi-asset ledger (protocol version 3)

Detailed transaction reference: [`RegisterAsset`](../protocol-v3-register-asset.md).

- An **asset registry** in state: a domain-separated SHA3-256 ID derived from origin chain and
  origin contract, with symbol, decimals, outstanding Tessarq supply and a **supply cap**.
- Balances of non-native assets live in their own sparse-Merkle leaves `(address, asset) →
  amount`, so they're provable to light clients like TSRQ balances. TSRQ stays the native balance.
- `TransferAsset { asset, to, amount }`. Fees are always paid in TSRQ, which keeps TSRQ the gas
  token and preserves the fee split and burn.
- Chain-side invariant: the registered outstanding supply equals the sum of Tessarq balances and
  never exceeds its cap. The chain cannot independently prove what an external Ethereum vault
  holds; bridge approvals are the trust boundary until a light-client or ZK bridge replaces them.

## 2. Bridge (protocol version 3, plus an Ethereum contract)

**Deposits (Ethereum → Tessarq).**
1. A user calls `TessarqVault.deposit(token, amount, tessarqAddress)` on Ethereum, which locks the
   tokens and emits `Deposit(id, token, amount, tessarqAddress)`.
2. Bridge approvers watch Ethereum, wait for **finality** (not just confirmations), and sign the
   canonical deposit message.
3. Anyone submits `BridgeMint { deposit_id, asset, to, amount, approvals }`. The chain checks a
   >2/3 approval quorum, signature binding, that `deposit_id` was never minted, and the asset cap,
   then credits `to`. In the first v3 implementation the current Tessarq validator set supplies
   this approval quorum; a separately keyed bridge committee remains a later hardening step.

**Withdrawals (Tessarq → Ethereum).**
1. `BridgeBurn { asset, amount, eth_recipient }` burns the asset on Tessarq and records a
   withdrawal with a sequential id.
2. Committee members sign the withdrawal with their **Ethereum (ECDSA) keys**. The vault releases
   funds against k-of-n ECDSA signatures and marks the id used.

**Limits currently implemented on Tessarq:** per-asset supply cap, checked arithmetic and
deposit-id replay protection. Per-day mint/withdraw limits and an emergency pause are still TODO
before any live vault is authorized.

**Approval committee in v3:** the first implementation deliberately reuses the current Tessarq
validator set and requires >2/3 voting power. This avoids changing genesis configuration while the
chain-side accounting is developed, but it couples consensus compromise to bridge compromise.
The target production design remains a separately keyed committee (proposed **3-of-5**) on separate
machines, with explicit rotation and pause governance.

**Honest trust statement.** This remains a **custodial, approval-secured bridge**. A quorum that
falsely approves deposits can create unbacked bridged assets; a compromised Ethereum release quorum
can steal vault funds. Supply caps bound Tessarq issuance but do not prove vault solvency. A
trust-minimised bridge (light client or ZK) is the long-term fix. The Ethereum side is **not
post-quantum**: its contract authorization ultimately depends on Ethereum's cryptography.

## 3. AMM (protocol version 4)

A constant-product market maker (`x · y = k`), the model Uniswap v2 proved out.

| Transaction | Effect |
|---|---|
| `CreatePool { asset }` | A TSRQ/`asset` pool; one pool per asset |
| `AddLiquidity { pool, tsrq, asset_amount, min_shares }` | Deposit both sides at the current ratio; receive LP shares |
| `RemoveLiquidity { pool, shares, min_tsrq, min_asset }` | Burn shares; receive both sides |
| `Swap { pool, give, amount_in, min_out, expires_at_height }` | Trade one side for the other |

- **Swap fee 0.30%**, kept in the pool (paid to liquidity providers). Proposed: **0.05% of that
  goes to the TSRQ burn**, so exchange volume also reduces supply toward the floor (owner decision).
- **Integer math only** (`u128`), rounding always in the pool's favour, so every replica agrees and
  no rounding can drain a pool.
- **First-deposit protection:** the first 1,000 LP share units are locked forever, which blocks the
  known share-inflation attack on empty pools.
- **Slippage and staleness:** every swap carries `min_out` and an expiry height; it fails instead of
  filling at a worse price.
- **Price history:** each pool keeps cumulative-price accumulators, so a time-weighted average
  price (TWAP) is available on-chain for later features. The spot price must never be used as an
  oracle.
- **Ordering (MEV).** The block proposer orders transactions and could sandwich swaps. Under PoA
  the validators are identified and bound by contract; `min_out` caps the damage. Encrypted or
  batch-auction ordering is a later improvement.

### LP-share arithmetic now implemented

For the first deposit `(x, y)`:

```text
total_shares    = floor(sqrt(x * y))
locked_shares   = 1,000
provider_shares = total_shares - locked_shares
```

For later proportional deposits:

```text
shares = min(
    tsrq_in  * total_shares / tsrq_reserve,
    asset_in * total_shares / asset_reserve
)
```

Excess input on the non-limiting side is returned, rather than donated to existing LPs. Removing
liquidity burns shares and returns the same floor-rounded fraction of both reserves. The 1,000
locked shares cannot be burned.

The swap core uses the 0.30% LP fee and exact-input constant-product pricing. The fee stays in the
pool, and tests assert that the reserve product never decreases after a swap.

## 4. Protocol-owned liquidity from the liquidity bucket

The 100M TSRQ liquidity-and-bridge bucket sits at a keyless address. Version 4 adds exactly one
way to move it:

- `SeedLiquidity { pool, tsrq }`, signed by k-of-n of a **liquidity committee** named at genesis,
  moves TSRQ from the bucket **into a pool only**, together with the matching amount of the other
  asset, which the committee must deposit (so the committee sets the price with real money). The
  LP shares are credited to the **bucket's own address**, not to any person.
- The shares can't be transferred. They can only be removed back into the bucket, by the same
  quorum. **Nobody can take the bucket's TSRQ out of the protocol**; the committee can only decide
  how much of it is on the market.
- Per-block and per-day limits on how much can be seeded or removed.

The first pool's starting price is set by the first `SeedLiquidity`: the USDC the committee
deposits against the TSRQ it releases. That is the launch valuation, and it's an owner decision.

## 5. Wallet

Ordinary Ethereum wallets can't sign ML-DSA transactions, so users need a Tessarq wallet:

- **Web wallet** served by the RPC nodes: ML-DSA-65 in WebAssembly (compiled from the same
  `tessarq-core` crypto code), keys encrypted in the browser with a passphrase (Argon2id +
  XChaCha20-Poly1305, as for validator keys), and export and import of CLI key files.
- Screens: balances, send, deposit (shows the vault address and the user's Tessarq address to put
  in the deposit), withdraw, swap, add or remove liquidity.
- Later: a browser extension, so keys don't depend on a web page.

## Build order and effort

| Step | Protocol | What | Estimate |
|---|---|---|---|
| 1 | v3 | Multi-asset ledger, asset registry, `TransferAsset` | **implemented on PR #3; validation pending** |
| 2 | v3 | Tessarq-side bridge mint/burn, replay protection and supply cap | **implemented on PR #3; daily limits/pause still TODO** |
| 3 | — | `TessarqVault.sol` (Foundry, with fuzz and invariant tests) | 3–4 days |
| 4 | — | `tessarq-bridge` relayer daemon for committee members | 4–5 days |
| 5 | v4 | AMM pools, swaps, LP shares, TWAP | 5–6 days |
| 6 | v4 | Protocol-owned liquidity (`SeedLiquidity`) | 2 days |
| 7 | — | Web wallet (WASM ML-DSA) and explorer pages for pools | 8–10 days |
| 8 | — | Testnet: Sepolia vault, test USDC, a live TSRQ/USDC pool on Testnet-0 | 2–3 days |

About **6–7 weeks of building**, in sequence, each step with adversarial tests and an upgrade on
Testnet-0. **The audit scope grows** by the vault contract, the bridge and the AMM; add them to the
booking now. Together with the audit, the exchange is on the critical path for the Mainnet Beta
date.

## Decisions needed

| # | Decision | Proposal |
|---|---|---|
| X1 | Counter-assets at launch | **USDC only** (one asset keeps the bridge and audit small); ETH later |
| X2 | Bridge committee | **3-of-5**, separate people and machines; who? |
| X3 | Liquidity committee | The same five people or a separate group; 3-of-5 |
| X4 | Swap fee and burn cut | 0.30% fee; 0.05% of volume burned |
| X5 | Launch liquidity | How much TSRQ from the bucket and how much USDC: this sets the starting price |
| X6 | Launch caps | Vault cap (e.g. $250k at launch), daily withdrawal limit |

## Legal

Running a bridge that custodies stablecoins, and an exchange, is regulated activity in many
jurisdictions even when it's code. Add both to the questions for counsel
([legal-questions.md](../launch/legal-questions.md)) before the Ethereum vault goes to mainnet.
