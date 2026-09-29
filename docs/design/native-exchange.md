# Native exchange on Tessarq: design

**Status:** proposal, 2026-09-27. Owner decision: TSRQ gets its market **on Tessarq itself**, as an
exchange built into the protocol, not a pool on another chain (see
[mainnet-readiness.md](../launch/mainnet-readiness.md), C1–C2).

**AMM implementation status (2026-09-28):** the deterministic constant-product arithmetic and LP-share
math now live in `tessarq-core::amm`, with invariant/adversarial tests. It is intentionally **not**
wired into chain state or exposed as transactions yet: protocol v3's multi-asset ledger and bridged
asset balances must land first. The proposed 0.05%-of-volume TSRQ burn is also not implemented in
the arithmetic core because its exact denomination for both swap directions must be fixed before it
becomes consensus logic.

## What it takes

A market needs a second asset to trade TSRQ against. Tessarq has only TSRQ, so the exchange has
four parts, each a protocol change shipped through the upgrade mechanism:

**Where the USDC lives (decided 2026-09-28): Base.** USDC exists only on chains its issuer, Circle,
supports, so real USDC can't be created on Tessarq; it's held by our own vault contract on Base
(an Ethereum rollup where Circle issues native USDC, and fees are cents rather than dollars), and
Tessarq holds a 1:1 bridged representation. Base is EVM, so everything below that says "Ethereum"
applies to it unchanged: the committee's `eth_chain_id` is 8453 (Base Sepolia: 84532).

```
 Base                                   Tessarq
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

- An **asset registry** in state: `AssetId = SHA3("tessarq/asset/v1", origin chain, origin
  contract)`, with symbol, decimals, the bridge that may mint it, and a **supply cap**.
- Balances of non-native assets live in their own sparse-Merkle leaves `(address, asset) →
  amount`, so they're provable to light clients like TSRQ balances. TSRQ stays the native balance.
- `TransferAsset { asset, to, amount }`. Fees are always paid in TSRQ, which keeps TSRQ the gas
  token and preserves the fee split and burn.
- Invariant, checked every block: the Tessarq supply of each bridged asset equals what the vault
  holds for it (minted − burned), and never exceeds its cap.

## 2. Bridge (protocol version 3, plus our vault contract on Base)

**Built (2026-09-28):** the Tessarq side, as protocol version 3 (`crate::bridge`,
`state/assets.rs`), with tests in `tests/bridge.rs` and a multi-process test in `e2e_testnet`; and
the vault, `contracts/src/TessarqVault.sol` (no owner, no admin key, no upgrade path; tests and
invariants in `contracts/test/TessarqVault.t.sol`; deploy with `script/DeployVault.s.sol`).

**Deposits (Base → Tessarq).**
1. A user calls `TessarqVault.deposit(amount, tessarqRecipient)` on Base, which locks the USDC
   (refusing anything above the vault cap) and emits `Deposit(id, from, tessarqRecipient, amount)`
   with a sequential id.
2. Committee members each watch Base and wait for **finality** (the L1 batch containing it is
   final on Ethereum), not just a sequencer confirmation.
3. Each member sends its own `ConfirmDeposit { asset, deposit_id, to, amount }` transaction. The
   asset is minted when `threshold` current members have confirmed **the same** deposit, recipient
   and amount; a member confirming different details starts a separate claim that never combines
   with the others. A minted deposit (keyed by vault, asset and id) can never be minted again.
   *(Changed from the first draft's single transaction carrying k signatures: separate
   confirmations need no off-chain signature gathering between members, and every confirmation is
   on the public record.)*

**Relayer (built 2026-09-28):** `tessarq-bridge` (`crates/tessarq-node/src/bin/tessarq-bridge.rs`,
Ethereum client in `src/eth.rs`, deploy kit in `deploy/bridge/`). Each member runs one with both
keys. It confirms deposits once their Base block is finalized, approves withdrawals exactly as
Tessarq recorded them (simulating each approval first), and watches both chains. A vault release
with no matching Tessarq withdrawal, a minted deposit that differs from the vault's event, or a
vault holding less than the Tessarq supply (seen twice) makes it pause the vault and the asset
and stop. It is tested end to end against anvil running the real vault
(`e2e_testnet::bridge_relayers_move_usdc_both_ways_and_pause_on_a_forged_release`).

**Withdrawals (Tessarq → Base).**
1. `Withdraw { asset, amount, eth_recipient }` burns the asset on Tessarq and records a
   withdrawal with a sequential id (`GET /withdrawals/{asset}`).
2. Each signer calls `approveWithdrawal(id, recipient, amount)` on the vault with its **ECDSA
   key**; the USDC is released once `threshold` signers have approved exactly the same details,
   within the daily limit, and the id is marked used. Same pattern, no signature gathering.

**The vault's own rules** mirror Tessarq's: the signer set, threshold and limits change only with
`threshold` signer approvals of the exact change (approvals under a replaced signer set stop
counting); any single signer can pause, and resuming takes `threshold`. It refuses fee-on-transfer
tokens. **Known limit:** Circle can blacklist an address; a withdrawal to a blacklisted recipient
can't be released and its USDC stays in the vault (there is no redirect, by design: nobody can
change where a burned withdrawal goes).

**Limits (in code, not policy):** a per-asset supply cap, separate per-UTC-day mint and
withdrawal limits, and a pause that **any single member** can trigger (a false alarm costs only
delay, while a real one must be stopped fast) and only a **validator quorum** can lift. A pause
stops minting and withdrawing; transfers between Tessarq accounts continue, so nobody's balance
is frozen.

**The committee, listings and limits are decided by validators** (`VoteBridge`, >2/3 of power):
n members (1–16) with separate ML-DSA (Tessarq) and ECDSA (Ethereum) keys, on separate machines
run by separate people, and a threshold that must be a strict majority. Proposed: **3-of-5**. When
the committee is replaced, confirmations from removed members stop counting.

**Honest trust statement.** This is a **custodial, committee-secured bridge**. If k members
collude or are compromised, they can steal what's in the vault. Bridges are the most attacked
component in crypto; the caps and daily limits bound the loss, and a trust-minimised bridge
(light client or ZK) is the long-term fix. The Ethereum side is **not post-quantum**: the vault
depends on ECDSA like everything else on Ethereum.

## 3. AMM (protocol version 4)

Security analysis, design rules and loss limits: [amm-security.md](amm-security.md).

**Built (2026-09-28)** as protocol version 4: MarekK's pool arithmetic (`amm.rs`), one clearing
price per block (`clearing.rs`), pools and LP positions in state (`exchange.rs`,
`state/pools.rs`). Tests: `tests/exchange.rs`, `clearing` unit tests (including 3,000 randomised
rounds) and the multi-process `e2e_testnet` run from v1 to v4.

A constant-product market maker (`x · y = k`), the model Uniswap v2 proved out, with every swap in
a block filled at **one price** (amm-security.md §4, option B).

| Transaction | Effect |
|---|---|
| `SeedPool` (validator decision, §4) | The only way a pool is created; one pool per asset |
| `AddLiquidity { asset, tsrq, asset_amount, min_shares }` | Deposit both sides at the current ratio; receive LP shares. Anyone, on equal terms |
| `RemoveLiquidity { asset, shares, min_tsrq, min_asset }` | Burn shares; receive both sides. **Always allowed**, even when paused |
| `Swap { asset, direction, amount_in, min_out, expires_at_height }` | An order: its input is held by the vault until the end of the block, then it fills at the block's price or is refunded in full |

- **One price per block.** Buys and sells are matched against each other; only the net imbalance
  trades against the curve. Everyone in the block gets the same price, so transaction order is
  worth nothing and sandwiching is impossible. Nobody does worse than their whole side would have
  trading alone against the pool, and the smaller side does better.
- **Swap fee 0.30% on the net amount the pool absorbs, all to liquidity providers.** (The proposed
  burn cut was dropped: decision S6 in amm-security.md.) Orders matched against each other pay no
  pool fee.
- **Loss limits (refund, never partial fill):** an order is refunded in full if it would get less
  than its `min_out`, if the block's net trade would take in more than 2.47% of a reserve (about a
  5% price move), or if the pool would pay out more than 10% of a reserve in the hour.
- **Pause:** pausing an asset (any one bridge committee member) also stops its pool's swaps and
  deposits; orders already in the block are refunded; withdrawals of liquidity stay open. Resuming
  needs a validator decision.
- **Size cap** per pool (`max_asset_reserve`), set when it's created and changed by validators
  (`SetPoolLimits`, which also sets the impact and outflow bounds).
- **No donation attack:** every pool's tokens sit in one keyless vault account, and reserves are
  tracked in each pool's record; transfers to the vault are refused.
- **Integer math only** (`u128`), rounding always in the pool's favour, so every replica agrees and
  no rounding can drain a pool.
- **First-deposit protection:** the first 1,000 LP share units are locked forever, which blocks the
  known share-inflation attack on empty pools.
- **Slippage and staleness:** every swap carries `min_out` and an expiry height; it fails instead of
  filling at a worse price.
- **Price history (built in protocol v5, [frx.md](frx.md)):** cumulative-price accumulators and
  24 hourly observations per pool give a time-weighted average price. Nothing on-chain reads a
  pool's price today, and the spot price must never be used as an oracle.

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

**Built** as validator decisions (`SeedPool`, `UnseedPool`, >2/3 of power) rather than a separate
liquidity committee: the validators already decide the bridge, and one decision process is simpler
to secure. USDC to pair with the bucket's TSRQ is first sent to the bucket's address
(`asset-transfer` to `economics::liquidity_bridge()`), where it becomes protocol-owned.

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

| Step | Protocol | What | Estimate | Status |
|---|---|---|---|---|
| 1 | v3 | Multi-asset ledger, asset registry, `TransferAsset` | 3–4 days | ✅ built |
| 2 | v3 | Bridge mint and burn on Tessarq, committee, caps, pause | 4–5 days | ✅ built |
| 3 | — | `TessarqVault.sol` (Foundry, with fuzz and invariant tests) | 3–4 days | ✅ built |
| 4 | — | `tessarq-bridge` relayer daemon for committee members | 4–5 days | ✅ built |
| 5 | v4 | AMM pools, swaps, LP shares (one clearing price per block) | 5–6 days | ✅ built |
| 6 | v4 | Protocol-owned liquidity (`SeedPool`) | 2 days | ✅ built |
| 7 | — | Web wallet (WASM ML-DSA) and explorer pages for pools | 8–10 days | |
| 8 | — | Testnet: Base Sepolia vault, test USDC, a live TSRQ/USDC pool on Testnet-0 | 2–3 days | |
| 9 | v5 | FRX router and factory, pool oracles, pause, timelocked governance, the 137 CIV1 countries and their treasuries ([frx.md](frx.md)) | — | ✅ built |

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
