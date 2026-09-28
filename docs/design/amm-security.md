# Liquidity pool security: how Tessarq's native exchange avoids being drained

**Status:** analysis and proposal, 2026-09-28. Companion to [native-exchange.md](native-exchange.md).

**The honest bottom line.** No liquidity pool is risk-free, and nobody can promise one that can
never be hacked. What *can* be done is to (1) make the known drain techniques structurally
impossible rather than merely defended against, (2) prove the core invariants with tests and an
audit, and (3) cap what any unknown bug can cost, so a mistake is a bounded loss and not the
whole pool. This document does all three and lists the risks that remain.

## 1. How pools actually get drained

Almost every large AMM loss falls into one of these classes (examples are well-documented public
incidents across the industry):

| # | Class | How it works | Typical loss |
|---|---|---|---|
| 1 | **Bridge or mint failure** | The other asset in the pool is minted without backing (a forged bridge message, stolen bridge keys). The attacker sells the fake asset into the pool and takes the real side | Whole pool, often more |
| 2 | **Math and rounding bugs** | Rounding in the trader's favour, overflow, or a wrong formula lets each swap take slightly more than it should; repeated in a loop | Whole pool |
| 3 | **Reentrancy and callbacks** | Pool code calls out to attacker code mid-update, which re-enters while the state is inconsistent | Whole pool |
| 4 | **Flash-loan price manipulation** | Borrow a huge amount for one transaction, move the pool's spot price, exploit another protocol that reads that price as an oracle, repay | The *other* protocol |
| 5 | **Share inflation (first depositor / donation)** | In an empty or tiny pool, the attacker donates tokens directly to inflate the share price, so the next depositor's shares round down to zero | The next depositor's funds |
| 6 | **Admin or upgrade key compromise** | Whoever can upgrade or administer the pool contract is phished or hacked | Whole pool |
| 7 | **Sandwiching (MEV)** | Whoever orders transactions trades just before and after a user's swap, forcing a worse price on the user | A slice of each trade, continuously |
| 8 | **Thin-liquidity manipulation** | A small pool's price is pushed around cheaply, misleading users or anything that trusts the price | Users' trades; reputation |
| 9 | **Stablecoin issuer action** | The issuer freezes the bridge vault's address or the stablecoin depegs; the bridged tokens on the pool lose their backing | The stablecoin side |

Class 1 is the largest source of losses in the industry. For Tessarq it's the **bridge**, not the
pool, that is the most dangerous component (§6).

## 2. What Tessarq's design removes outright

Tessarq's exchange is **native**: pool logic is part of the state machine, executed identically by
every validator, not a contract that arbitrary code can call. That removes several classes by
construction, **as long as we keep it that way**. These are design rules, not features:

| Rule | Removes | Why it holds |
|---|---|---|
| **R1. No callbacks, hooks or composability inside a swap.** A transaction is one payload applied atomically; no user code runs | Class 3 (reentrancy) | There is no code to re-enter. `apply_tx` already guarantees all-or-nothing |
| **R2. No flash loans or flash swaps**, ever, as a protocol feature | Class 4 | Price manipulation needs real capital held across blocks, and the attacker bears the arbitrage loss |
| **R3. Internal reserve accounting.** Pool reserves are protocol state, changed only by pool transactions. There is no "balance of the pool address" to donate to, and no `sync` or `skim` | Class 5 (donation) | A transfer to a pool's address is refused; nothing can change reserves except Add, Remove, Swap and Seed |
| **R4. The protocol never reads the spot price.** Nothing on-chain (rewards, fees, collateral, bridge limits) may use a pool's instantaneous price; only the time-weighted average, and only for display until reviewed | Class 4, Class 8 against the protocol | Manipulating the price within a block gains nothing on-chain |
| **R5. No admin on pools.** No key can pause, drain, reprice or upgrade a pool. Pool rules change only through a protocol upgrade: >2/3 of validators, scheduled at least 600 blocks (~40 minutes) ahead, during which anyone can withdraw | Class 6 | There is no admin key to steal |
| **R6. Pool creation is restricted.** Only a listed asset can get a pool, and its first pool is created by the liquidity committee's seeding, not by the first comer | Class 5 on new pools; price squatting | Nobody can front-run the launch with a pool at an absurd price |

## 3. The math, specified so it can't leak value

A constant-product pool holds reserves `x` (TSRQ) and `y` (the other asset), and keeps
`k = x · y` from ever decreasing.

**Swap, exact input** (fee `f` in basis points, 30 = 0.30%):

```
in_after_fee = amount_in × (10000 − f)
amount_out   = ⌊ in_after_fee × y ⌋ / ( x × 10000 + in_after_fee )      (rounded DOWN)
```

**Mandatory checks, in this order, before any state is written:**
1. `amount_in > 0`, `amount_out > 0`, `amount_out < y` (a pool can never be emptied).
2. `amount_out ≥ min_out` and `height ≤ expires_at_height` (the user's protection).
3. **The invariant check**, recomputed from scratch: `(x + amount_in) · (y − amount_out) ≥ x · y`.
   If it fails, the transaction is rejected. This is a second, independent line of defence: even if
   the formula above had a bug, a swap that lowers `k` can't happen.

**Integer rules:**
- **All intermediates in 256-bit integers.** Reserves are `u64` (up to ~1.8 × 10¹⁹), so `x · y`
  can reach ~3.4 × 10³⁸, and with the ×10000 fee factor it **overflows `u128`**. Using `u128` here
  would be a real bug. Use a 256-bit type (or `u128` with a proven reordering), with checked
  arithmetic that rejects the transaction on overflow instead of wrapping.
- **Every rounding goes in the pool's favour:** output down, required input up, shares minted down,
  amounts returned on withdrawal down. Any leftover dust stays in the pool.
- **Minimum amounts:** a swap, deposit or withdrawal below a minimum (e.g. 1,000 base units) is
  rejected, so rounding can't be farmed with dust.

**Liquidity shares:**
- First deposit: `shares = √(x · y)`, of which **1,000 units are locked forever** (Uniswap v2's
  defence against share-price inflation). With R3 and R6 as well, the first-depositor attack is
  closed three times over.
- Later deposits: `shares = ⌊ min(dx · S / x, dy · S / y) ⌋`, where `S` is total shares; any excess
  of one side is refunded, not donated.
- Withdrawal: `dx = ⌊ shares · x / S ⌋`, `dy = ⌊ shares · y / S ⌋`.

## 4. Sandwiching: the one attack a native AMM doesn't remove by itself

The block proposer chooses the order of transactions, so it can buy just before a user's swap
and sell just after. Under the Mainnet Beta's proof of authority the validators are identified and
contractually bound, which deters it, but deterrence isn't prevention. Two options:

**Option A: sequential swaps with slippage limits** (Uniswap v2 behaviour).
Each swap executes at its position in the block. `min_out` bounds what a sandwich can take (to the
user's slippage tolerance, e.g. 0.5%). Simple to build and audit, but the proposer can still take
up to that tolerance on every trade.

**Option B: one clearing price per block (frequent batch auction)** — **recommended.**
Swaps in a block aren't executed one by one. At the end of the block (`finish_block`, which
already runs for fees), the chain nets all buys against all sells, trades only the **net** amount
against the curve, and fills **every swap in the block at the same price**. Swaps whose `min_out`
isn't met at that price are refunded in full.

- **Ordering inside a block becomes meaningless**, so sandwiching and front-running within a block
  are impossible, not just limited. This is the approach used by Penumbra's native DEX and by
  batch-auction exchanges such as CoW Protocol.
- Opposite trades cancel before they touch the curve, so users get better prices and liquidity
  providers are exposed to less adverse flow.
- **Cost:** more complex than Option A (netting, deterministic refund of orders that miss their
  limit, fair pro-rata fills), so more to test and audit. It's much harder to retrofit later than
  to build in from the start, which is why this is the time to decide.

## 5. Loss limits: bounding what an unknown bug can cost

Even with everything above, assume some bug gets through. These limits make it survivable. All
are enforced in the state machine; none depends on anyone being awake.

| Limit | Proposal | Effect |
|---|---|---|
| **L1. Outflow breaker** | No more than **10% of either reserve** can leave a pool per hour (net of inflows) | A drain, whatever the cause, takes days, not one block. Legitimate large trades are split up |
| **L2. Per-swap price impact cap** | A single swap may move the price at most **5%** | Stops a single transaction from sweeping the pool; bounds manipulation of the price history |
| **L3. TVL caps at launch** | A maximum pool size (e.g. **$250k** of USDC side), raised in steps by protocol upgrade after each clean period | The worst case at launch is known in advance |
| **L4. Bridge mint limits** (§6) | Per-day mint cap on bridged USDC | Fake USDC can't be minted faster than L1 lets TSRQ out |
| **L5. Exits always open** | A pause, triggered by the bridge committee or a validator quorum, halts **swaps and deposits only**. `RemoveLiquidity` and bridge withdrawals within limits always work | Nobody's funds are ever trapped by a safety mechanism |
| **L6. Automatic halt on invariant failure** | If any end-of-block pool or supply invariant fails, the pool pauses itself (with L5 exits still open) | A detected inconsistency stops trading instead of compounding |

L1 and L4 together matter most: they are sized so that **even a fully compromised bridge can't
drain the pool before the outflow breaker and the daily mint cap have made the loss visible and
the pause has been triggered.**

## 6. The bridge is the real risk

A perfect pool is still drained if the bridge mints unbacked USDC: the attacker sells it for the
pool's real TSRQ. Controls, in addition to those in [native-exchange.md](native-exchange.md):

- **Deposits count only after Ethereum finality** (two epochs, ~13 minutes), not confirmations,
  so a reorg can't un-deposit backed USDC after it's minted.
- **Committee keys are independent**: 5 people, 5 machines, hardware keys for the Ethereum side,
  3-of-5 threshold, no single operator running two members.
- **Supply invariant checked every block:** bridged USDC on Tessarq ≤ the vault's attested
  balance. A mismatch trips L6.
- **Per-day mint cap (L4) below the pool's hourly outflow allowance × 24**, and a vault cap.
- **Monitoring:** alert on any mint, any pause, any breaker trip, any withdrawal above a threshold.

**Stablecoin issuer risk (class 9) can't be engineered away.** Circle can freeze any address,
including the vault; if it did, bridged USDC on Tessarq would be unbacked. Mitigations are legal
(counsel, compliance with the issuer's terms, sanctions screening) and operational (the vault cap
keeps exposure small).

## 7. Verification: how we show it's correct

| Method | What it catches |
|---|---|
| **Property tests** (randomised sequences of Add / Remove / Swap / Seed, thousands of seeds): `k` never decreases; reserves equal the sum of their movements; supply conservation holds for every asset; a full withdrawal of all shares returns no more than the reserves; no swap empties a side | Math and accounting bugs |
| **Differential tests** against an independent reference model (a small Python implementation of the same formulas with exact rationals) on millions of random inputs, including extremes (reserves near `u64::MAX`, 1-unit amounts) | Rounding and overflow bugs the Rust code shares with itself |
| **Adversarial simulations**: scripted attackers (sandwich, dust farming, inflation, breaker probing, fake-mint via a compromised committee in test) against the multi-process testnet | Protocol-level attacks and limit sizing |
| **Atomicity test** (the existing `tests/atomicity.rs` pattern): every rejected pool transaction leaves state byte-for-byte unchanged | Partial-write bugs |
| **Fuzzing** (`cargo-fuzz`) of pool transaction decoding and execution | Panics and edge cases |
| **External audit** of the AMM, the bridge and the vault contract | What we didn't think of |
| **Staged launch**: testnet with test USDC → mainnet with low caps (L3) → caps raised after clean periods; **bug bounty** sized to the TVL | Real-world surprises, at bounded cost |

## 8. What remains after all of this

To be explicit about what can't be removed:

1. **Bridge custody.** A collusion or compromise of 3 of the 5 committee members can steal the
   vault, bounded by the caps. The long-term fix is a trust-minimised bridge (Ethereum light client
   or ZK proofs verified on Tessarq).
2. **Stablecoin issuer actions** (freeze, depeg).
3. **Validator collusion.** More than 2/3 of validators can finalise any state; under PoA that is a
   legal and reputational bond, later an economic one through staking and slashing.
4. **Impermanent loss.** Liquidity providers, including the protocol's own liquidity, lose
   relative to holding when the price moves. This is how AMMs work, not a hack, but it must be
   disclosed to anyone who provides liquidity.
5. **Thin markets.** A small pool's price is easy to move and doesn't mean much. Deep liquidity is
   the only fix.
6. **Residual bugs**, bounded by the limits in §5.

## 9. Decisions (2026-09-28)

The owner delegated these to engineering, with the brief "fair and viable for everyone". Each
choice favours users and liquidity providers over the operators of the chain.

| # | Decision | Chosen | Why it's the fair choice |
|---|---|---|---|
| S1 | Sequential swaps or one clearing price per block | **One clearing price per block (B)** | Nobody, including the block proposer, can profit from transaction order; every trader in a block gets the same price |
| S2 | Outflow breaker | **10% of a reserve per hour** | A drain becomes visible and stoppable long before it's total; ordinary users never hit it |
| S3 | Per-swap price impact cap | **5%** | A single trade can't sweep a pool or wreck the price for others |
| S4 | Launch size cap | **$250k of the stablecoin side, doubled after each 30 days without incident** | The worst case is known and small while the code is new |
| S5 | Who can pause | **Bridge: any single member, lifted only by validators (built in v3). Pools: >2/3 of validators or 3 of 5 members. Exits always open** | Stopping an attack must be fast; resuming needs broad agreement; a pause never traps anyone's funds |
| S6 | Swap fee | **0.30%, all of it to liquidity providers** | The people taking the risk get the reward. The 0.05% burn cut is dropped: the chain already burns through transaction fees, and a cut would make the protocol's own liquidity a fee collector |
| S7 | Who can provide liquidity | **Anyone**, on the same terms as the protocol's own liquidity | No privileged LPs; protocol-owned liquidity has no special rights except that its shares can't leave the bucket |
