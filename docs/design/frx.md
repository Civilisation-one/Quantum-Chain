# FRX: Tessarq's native router and factory, and the Civilisation.One country registry

**Status:** built as protocol version 5, 2026-09-29. Code: `crates/tessarq-core/src/frx.rs`
(types, oracle, registry) and `src/state/frx.rs` (transactions, governance, DEX view). Tests:
`tests/frx.rs` and the `frx` unit tests. Not yet active on Testnet-0: validators must schedule the
upgrade (`signal-upgrade`, version 5).

The Civilisation.One *137 Country DEX Standard v1.0* (`registry/civ1/`) describes an EVM-style
DEX registry: Uniswap-style routers and factories, ERC-20 tokens and placeholder (`TBD`)
addresses. FRX is the Tessarq-native version. The router and factory are protocol rules, not
contracts. Every `TBD` in the country registry becomes a real Tessarq account, and every field of
the DEX standard has a native value (§5).

## 1. What version 5 adds

| Part | What it does |
|---|---|
| **Factory** | Registers every pool with an `FrxPool` record: pool id, status (`ACTIVE`, `TESTNET`, `PAUSED`, `DEPRECATED`), fee, audit hash, version and oracle. Activation registers the pools that already exist; a pool created later by `SeedPool` is registered in the same transaction. Creation stays a validator decision that seeds from the liquidity bucket (v4) |
| **Router** | `RouteSwap { input, output, amount_in, min_out, expires_at_height }` trades any token for any other. TSRQ ↔ asset is one pool. Asset → asset goes through TSRQ, one leg per block |
| **Oracle** | Each pool accumulates its price over time and keeps 24 hourly observations: a time-weighted average price over up to a day, on-chain. The spot price is never an oracle |
| **Pause** | `PausePool { asset }`: any **single** validator or bridge committee member stops a pool's swaps and deposits at once. Orders already in the block are refunded; exits stay open |
| **Governance** | `VoteFrx { proposal }`, decided at >2/3 of validator power. Anything that opens a pool or moves funds waits a **600-block timelock** after the decision and can be cancelled meanwhile. Pausing and deprecating take effect at once |
| **Countries** | The 137 CIV1 countries, registered at activation, each with its own keyless treasury, liquidity and donation accounts |
| **Treasuries** | Validators can decide (timelocked) to put a treasury's TSRQ and asset into a pool. The LP shares sit in the country's liquidity account and can only ever return to its treasury |
| **Self-halt** | At the end of every block, if the exchange vault holds less than it owes a pool, that pool pauses itself (amm-security.md L6) |

## 2. The router

A pool keeps **one clearing price per block** (amm-security.md §4), so all of a pool's orders in a
block must be known before it clears. An asset → asset route needs the first pool's output before
it can trade in the second, and the second pool may have its own orders in the same block. Clearing
both in one block would give one of them two prices. So:

1. **Block N:** the first leg (asset A → TSRQ) is an ordinary order in pool A. When it fills, its
   TSRQ stays in the exchange vault as a **route leg** recorded in state.
2. **Block N+1:** the leg joins pool B's orders (TSRQ → asset B) with the route's `min_out`.
3. If the second leg can't fill (below `min_out`, over a pool bound, or pool B is paused), the
   trader receives **the TSRQ** from the first leg. They never receive less than a whole leg's
   result, and nothing is ever filled below `min_out`.

The first leg has no minimum of its own. It is bounded by pool A's impact and outflow limits, and
the route's minimum applies to what the trader finally receives. `GET /frx/quote` and
`tessarq route-swap` quote both legs; the CLI sets `min_out` to the quote less `--slippage-bps`.

Between blocks the vault holds exactly **the pools' reserves plus the TSRQ of waiting route legs**
(checked after every block in the tests).

## 3. Governance and the timelock

| Action | Effect | Delay |
|---|---|---|
| `set_pool_status` to `PAUSED` or `DEPRECATED` | Stops swaps and deposits | none |
| `set_pool_status` to `ACTIVE` or `TESTNET` | Reopens | 600 blocks |
| `set_audit_hash` | Records the SHA3-256 of an independent audit report for a pool | 600 blocks |
| `set_country_status` to `PAUSED` or `DEPRECATED` | Stops treasury deposits for that country | none |
| `set_country_status` to `ACTIVE` or `TESTNET` | Reopens | 600 blocks |
| `set_ai_president` | Records the country's AI-President identity (a Tessarq address) | 600 blocks |
| `treasury_provide` | Treasury TSRQ and asset into a pool; LP shares to the country's liquidity account | 600 blocks |
| `treasury_withdraw` | LP shares burned; both sides to the country's treasury. Allowed even when paused | 600 blocks |
| `cancel` | Cancels a decided proposal still in its timelock | none |

An action is checked when validators vote on it and **again when its timelock ends**. If it no
longer applies at that point (for example, the country was paused meanwhile), it is recorded as
`failed` and changes nothing. `GET /frx/proposals` lists open votes and the queue, and
`GET /frx/decision/{id}` shows each outcome.

A proposal file for `tessarq vote-frx --proposal p.json`:

```json
{ "action": { "type": "treasury_provide", "country": 1, "asset": "<asset id>",
              "tsrq": 40000000000, "asset_amount": 40000000 },
  "nonce": 0 }
```

## 4. The country registry, native

Each country's accounts are derived from its ISO code as protocol addresses
(`SHA3("tessarq/protocol-account/v1", "civ1/<ISO>/<role>")`). **No key exists for any of them**,
so their funds move only through the rules above.

| CIV1 registry field | Tessarq value |
|---|---|
| `country_index` | `Country.index`, 1–137 (`"001"` in the CIV1 export) |
| `country`, `iso_alpha2` | As in the registry (`XK`, Kosovo, is a user-assigned code, not ISO 3166-1) |
| `bank_account_address` | The country **treasury**: `civ1/<ISO>/treasury`. An on-chain account, not a bank account. Anyone can fund it; only `treasury_provide` moves funds out, and only into a pool |
| `pools_address` | The country's **liquidity account**: `civ1/<ISO>/liquidity`. Holds the LP shares from `treasury_provide`, which only `treasury_withdraw` can burn, paying the treasury. Transfers to it are refused (tokens there could never leave) |
| `ai_president_qid` | `Country.ai_president`: the Tessarq address of the country's AI-President identity, set by validators. **It grants no permission**: it can't vote, pause or move funds |
| `donation_pool_address` | `civ1/<ISO>/donations`. Anyone can donate TSRQ or assets. **Nothing can spend donations yet**: how they are disbursed is an open decision (§7) |

Every country starts as `TESTNET`. Validators promote each one to `ACTIVE` by decision.
`GET /civ1/countries` returns the registry in its own CIV1-COUNTRY-REGISTRY-1.0 format, with
these accounts in place of `TBD`. `GET /civ1/country/{iso}` also shows its LP positions.

## 5. The DEX standard, native

Following the registry's own rule that *a country record does not imply a pool*, a listing exists
for each country **and each pool its liquidity account holds shares in**. `GET /civ1/dex` returns
them.

| CIV1-DEX-STANDARD field | Tessarq value |
|---|---|
| `dex_id` | `SHA3("tessarq/civ1-dex/v1", country index, asset)` |
| `country_id`, `iso` | From the country record |
| `chain_id` | The Tessarq chain id (e.g. `tessarq-testnet-0`) |
| `dex_router` | `frx::router()`, a keyless identifier. Routing is a protocol rule; transfers to it are refused |
| `factory` | `frx::factory()`, likewise |
| `router_version` | `1` (FRX rules; protocol version 5) |
| `base_asset` | `TSRQ`: every pool is TSRQ/asset |
| `quote_asset` | The asset id: `SHA3(origin chain, origin token)` of the bridged token |
| `pool_address` | The pool id, `SHA3("tessarq/frx-pool/v1", asset)` |
| `treasury_address`, `donation_pool` | The country's accounts (§4) |
| `fee_bps` | `30`: 0.30% of the net amount the pool absorbs, all to liquidity providers |
| `oracle` | `frx-twap:<pool id>`: the pool's own time-weighted price (`GET /frx/pool/{asset}/twap`) |
| `chain_status` | The most restrictive of the pool's status, the country's status and the asset's bridge pause |
| `audit_hash` | `FrxPool.audit_hash`, set by `set_audit_hash` once an independent audit covers the pool |
| `admin_multisig` | `tessarq-validators>2/3:<validator set hash>`: every administrative action is a >2/3 validator decision |
| `upgrade_authority` | Protocol upgrades (`SignalUpgrade`, >2/3 of validators, at least `min_upgrade_lead_blocks` ahead) plus the FRX timelock |
| `emergency_pause` | `PausePool`: any one validator or bridge committee member; reopening needs a decision and the timelock |
| `version` | `pool-v<n>.country-v<m>`: changes whenever either record changes |

## 6. The security baseline, native

| CIV1 requirement | How Tessarq meets it |
|---|---|
| Multisig administration | Every administrative change is a >2/3-of-power validator decision (`VoteFrx`, `VoteBridge`). No single key can change anything except pause |
| Timelocked upgrades | Protocol upgrades need a quorum and a minimum lead time (3,600 blocks by default); FRX decisions that open or move funds wait 600 blocks and can be cancelled |
| Emergency pause | Any single validator or bridge member pauses a pool at once; the bridge pause also stops its pools. Exits always stay open |
| Reentrancy protection | Not applicable as a bug class: there are no contracts or callbacks. Each transaction runs to completion, and a rejected one leaves the state byte-for-byte unchanged (tested) |
| Slippage limits | Every swap and route carries `min_out` and an expiry height; below `min_out` it's refunded in full, never partly filled |
| Oracle manipulation protection | One clearing price per block (no in-block manipulation), a 5% per-block impact cap, a 10%-per-hour outflow breaker, and a time-weighted oracle, so a one-block spike moves the hourly average by a fraction of a percent (tested) |
| Contract verification | The rules are the node's source code; every node re-executes every block and checks the state root, so no unverified code runs. The release binary and protocol version are what to verify |
| Independent audit hash | `audit_hash` per pool, recorded by validator decision |

**Token interfaces.** Tessarq assets aren't ERC-20 contracts. `TransferAsset` is the transfer, and
there are **no approvals or allowances**, so the approval-phishing and infinite-allowance classes
don't exist. Every transaction is signed with ML-DSA-65 under a domain-separated context that
includes the chain id; this plays the role EIP-712 typed signing and EIP-2612 permits play on
Ethereum. ERC-165 has no counterpart: there are no contracts to query. On Base, where USDC lives,
`TessarqVault` is an ordinary contract that works with ERC-20 USDC.

## 7. Open decisions

| # | Decision | Current behaviour |
|---|---|---|
| F1 | How donations are disbursed, and whether the AI-President has a role in it | Donations accumulate; nothing can spend them |
| F2 | Whether the AI-President identity gets any permission (e.g. proposing treasury actions for validators to decide) | None; recorded only |
| F3 | Which countries become `ACTIVE`, and when | All start `TESTNET` |
| F4 | Timelock length | 600 blocks |
| F5 | Whether treasuries can do anything besides providing liquidity | No |
| F6 | Where treasury funds come from (a genesis or bucket allocation, or donations only) | Anyone may send to a treasury; no allocation |

## 8. Rolling out

1. Release a binary with protocol version 5 to every validator (`deploy/gcp-rollout.sh`).
2. Validators signal `{ "version": 5, "activation_height": H }` at least `min_upgrade_lead_blocks`
   ahead. At `H` the pools and the 137 countries are registered.
3. Snapshots move to format 4. A node started with an old snapshot replays its block log instead.
