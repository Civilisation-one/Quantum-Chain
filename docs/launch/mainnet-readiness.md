# Mainnet readiness: what's left between Testnet-0 and a mainnet worth holding

**Status:** 2026-09-27, the day Testnet-0 went live (4 validators on Google Cloud, a public RPC,
explorer and faucet). This is a gap list against [ROADMAP-LAUNCH.md](../ROADMAP-LAUNCH.md), which
stays the plan of record. It adds what that plan doesn't cover: **what gives CIV1 value on the day
it launches**, and what Testnet-0 has taught us.

It is not legal or financial advice. Nothing here can make a token valuable; it can only remove
the reasons it wouldn't be.

## What "value at launch" actually needs

A token has lasting value only if people need it and can get it. For CIV1 that means five things,
and each maps to concrete work:

| Driver | Question a buyer asks | What makes the answer "yes" |
|---|---|---|
| **Security** | Will the chain still exist and hold my balance next year? | External audit, independent validators, tested upgrades, published incident process |
| **Demand** | Why would anyone need CIV1? | DePIN customers must pay in CIV1 (burn-and-release), and fees must be real money, not dust |
| **Access** | Can I buy or sell it? | A liquid market at launch: wCIV1 on Ethereum mainnet with a DEX pool, then exchanges |
| **Fair supply** | Who holds it, and when can they sell? | Public allocation, enforced vesting, no insider unlocks at launch, published addresses |
| **Legitimacy** | Is this legal, and who is accountable? | A legal entity, counsel's opinion on the token, clear terms, a trademarked name |

## Gap list

Legend: **✅** done · **◐** partly · **✗** not started. **Who:** C = Claude builds, O = owner.

### A. The chain is safe to run with real value

| # | Item | Status | Who | Notes |
|---|---|---|---|---|
| A1 | External audit of `civ1-core`, `civ1-node` P2P, contracts | ✗ | O (book, pay), C (package ready) | **The critical path.** 4–8 week lead time. [audit-outreach.md](audit-outreach.md) is ready to send |
| A2 | Audited ML-DSA implementation | ✗ | C | The `ml-dsa` crate is unaudited. Evaluate `aws-lc-rs` behind `crypto.rs`; differential tests against the current one |
| A3 | Upgrades rehearsed on separate machines | ◐ | O | Code done; rehearse `signal-upgrade` on Testnet-0 |
| A4 | Testnet-1: ≥ 7 validators, independent operators | ✗ | O (recruit), C (kit ready) | [validator-onboarding.md](validator-onboarding.md) |
| A5 | 24-hour soak with node kills, twice, no fork or stall | ✗ | C (harness), O (run) | |
| A6 | Monitoring and alerting | ◐ | C (built), O (run it) | `GET /metrics`, alert rules with tests, and what to do for each alert: [deploy/monitoring](../../deploy/monitoring/README.md). Still to do: a Prometheus and an Alertmanager actually running, with someone receiving the alerts; dashboards |
| A7 | Incident runbook, on-call, rollback-by-upgrade procedure | ◐ | C (written), O (on call) | Written: [deploy/monitoring/README.md](../../deploy/monitoring/README.md#when-an-alert-fires). Not yet rehearsed on a real network; no on-call rota |
| A8 | Public RPC fleet with per-client rate limits | ◐ | C (built), O (machines) | Per-client limits behind Caddy are built and tested (`trust_forwarded_for`); still need ≥ 2 RPC nodes |
| A9 | Checkpoint anchoring to Ethereum (T8) | ✗ | C (relayer), O (fund) | Makes history publicly checkable |
| A10 | Contract admin to a multisig; Etherscan verification (T9) | ✗ | O (multisig), C (scripts) | [DEPLOYMENTS.md](../DEPLOYMENTS.md) pending list |
| A11 | Bug bounty with a scope and payout table | ✗ | C (scope), O (fund) | |
| A12 | Genesis ceremony, rehearsed twice with the real validators | ◐ | C (procedure), O (run) | Tooling works (Testnet-0); procedure document still to write |
| A13 | Key custody | ◐ | O | Encrypted keystores ✅; backups and a signed custody checklist per validator |
| A14 | Source and releases | ◐ | O | Release workflow ✅, **but `Civilisation-one/Quantum-Chain` is unreachable (404)**; nothing can be published until the repo is restored or replaced |

### B. There is real demand for CIV1

| # | Item | Status | Who | Notes |
|---|---|---|---|---|
| B1 | **Fee market** | ◐ | O (decide), C (build) | `min_fee` is 10 base units (10⁻⁸ CIV1) for a ≥ 5 KB transaction. That makes fee income, the 30/13/57 split and the burn effectively zero, and spam nearly free. Needs a size-based fee (per KB) at a level that's cheap for users but not dust |
| B2 | **DePIN burn-and-release** (service payments) | ✗ | C | The main demand sink in TOKENOMICS.md. Needs the job/request model (Developer 8 tasks 8.15–8.17) |
| B3 | At least one paying DePIN service at launch | ✗ | O | Even a small one: real payments, real burns, real operator rewards |
| B4 | Physical DePIN nodes outside the dev environment | ✗ | O | T6 software is done |
| B5 | **Validator income** | ✗ | O (decide), C (build) | At launch the quadratic burn takes **all** of the variable share (66% from protocol 3) (H = 1), so validators earn nothing from fees. Independent operators need an emission schedule from the rewards pool, or paid PoA contracts |

### C. People can get CIV1 and trade it

| # | Item | Status | Who | Notes |
|---|---|---|---|---|
| C1 | **A spending path for the liquidity bucket** | ✗ | O (decide), C (build) | The 100M liquidity-and-bridge bucket is at a keyless address with **no way to move it** until governance (cut from the Beta) exists. Options: a multisig-controlled liquidity account at genesis, or a narrow `LiquidityRelease` transaction signed by a genesis-named committee |
| C2 | **wCIV1 on Ethereum mainnet** | ✗ | C (contracts, relayer), O (audit, committee) | Planned only after the Beta, which means **no market at launch**. To have one, bring it forward: bridge committee, audit of the bridge path, mainnet deploy |
| C3 | DEX pool (e.g. wCIV1/ETH or wCIV1/USDC) seeded from the liquidity bucket | ✗ | O | Size and price-discovery method are owner decisions |
| C4 | Wallet | ◐ | C | CLI only. A minimal wallet (desktop or browser extension) with ML-DSA keys |
| C5 | Exchange listings, market maker | ✗ | O | After a liquid DEX market and legal sign-off |

### D. The supply is fair and visible

| # | Item | Status | Who | Notes |
|---|---|---|---|---|
| D1 | Final platform and 13 developer addresses | ✗ | O | Placeholders must be replaced. With a two-person team, **who the 13 developer accounts belong to** is also a legal and credibility question |
| D2 | Key rotation for the fee recipients | ✗ | O (decide), C (build) | A lost developer key loses its fee share forever today |
| D3 | Distribution plan | ✗ | O | Who holds liquid CIV1 on day one (testnet operators? validators? a public sale?) and how |
| D4 | Public allocation page | ✗ | C | Every genesis bucket, address, vesting schedule and live balance, served from chain state |
| D5 | Validator emissions schedule | ✗ | O | See B5 |

### E. Legitimacy

| # | Item | Status | Who | Notes |
|---|---|---|---|---|
| E1 | Legal entity to hold the platform reserve and sign contracts | ✗ | O | |
| E2 | Counsel's review of the token | ✗ | O | Questions ready: [legal-questions.md](legal-questions.md). Ask specifically about the developer fee shares, any sale, and the bridge |
| E3 | Trademark, domain, ticker checks for "CIV1" / CIV1 | ✗ | O | |
| E4 | Terms of use, privacy notice (RPC, faucet, explorer) | ✗ | O (counsel), C (draft) | |
| E5 | Public docs: whitepaper-level overview, honest limits | ◐ | C | ARCHITECTURE.md exists; needs a public-facing version |

## Decisions (owner, 2026-09-27)

| Item | Decision | Still needed |
|---|---|---|
| B1 Fee model | **Size-based**, built as protocol version 2: fee = per-KB price × transaction size, price adjustable only inside hard bounds | Starting price (proposed 0.001 CIV1/KB, ≈ 0.005 CIV1 per transfer) |
| B5 Validator income | **Emissions from the rewards pool** to signing validators, tapering as their fee share grows | Year-1 size (proposed ~2% of the pool) and taper |
| D1 Recipients | **Shrink the developer seats** to match the real team; reopens TOKENOMICS.md | Number of seats, what happens to the freed share, final addresses |
| C1–C2 Market | **A native exchange on CIV1** (option 2): an AMM built into the chain, CIV1 against assets bridged in | Design in [native-exchange.md](../design/native-exchange.md) |

## Recommended order

1. **This week (owner):** book the audit (A1), start counsel (E2), fix the repo (A14), start recruiting validators (A4). None of these depend on code, and all of them take weeks to come back.
2. **Decide (owner, this week):** the fee level (B1), validator income (B5), market at launch or not (C1–C2), and the final recipients (D1). These change genesis, so they must be settled before the audit freezes the code.
3. **Build (Claude, in order):** fee market → liquidity spending path → validator emissions → monitoring → RPC forwarded-for → anchoring relayer → audited ML-DSA → burn-and-release → mainnet bridge → allocation page → wallet.
4. **Testnet-1** with the recruited validators, running the mainnet genesis configuration; soak twice; bug bounty.
5. **Genesis rehearsals ×2**, go/no-go against ROADMAP-LAUNCH.md's gates plus B1, B5 and C1 from this list.

The date in ROADMAP-LAUNCH.md (Mainnet Beta around 2026-12-21) holds only if the audit is booked
this week. If market access at launch (C2) is required, add the bridge audit to the same booking.
