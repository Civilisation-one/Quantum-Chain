# CIV1 token economics (v0.2 spec)

Status: **decided** items were set by the project owner on 2026-09-24. **Open** items are still to be decided.

## Supply (decided)

| | Value |
|---|---|
| Genesis supply | **1,000,000,000 CIV1**, all created at genesis; **nothing is ever minted** |
| Supply floor | **850,000,000 CIV1**; burning can never take supply below it (at most 150M is ever burned) |
| Base unit | Proposed: 9 decimals (1 CIV1 = 10⁹ units; 10¹⁸ units total fits in `u64`) |

v0.1's mint-on-acceptance DePIN reward is removed. All rewards are paid from a **genesis rewards pool**.

## Genesis allocation (decided; set by the engineering team at the owner's request)

| Bucket | % | CIV1 | Unlock |
|---|---|---|---|
| Rewards pool (DePIN burn-and-release releases + validator emissions) | 40% | 400,000,000 | Never "unlocked": paid out only against verified work or the emission schedule |
| Ecosystem and community treasury | 15% | 150,000,000 | Spent only by governance proposal |
| Developers, 13 × 10,000,000 | 13% | 130,000,000 | 4-year linear vesting, 1-year cliff (matches the 1%-each fee share) |
| Platform maintenance reserve | 10% | 100,000,000 | 25% at genesis, the rest linear over 3 years |
| Liquidity and bridge (wTSRQ markets, bridge float) | 10% | 100,000,000 | Released as liquidity is deployed; governance-controlled |
| Validator bootstrap delegations | 5% | 50,000,000 | Delegated to early independent validators, withdrawn as organic stake grows; never transferable |
| Early DePIN and testnet operators (including the quantum tier) | 5% | 50,000,000 | Earned during testnets; 1-year linear vesting |
| Delegator insurance fund (seed) | 2% | 20,000,000 | Pays only on validated shortfall claims |
| **Total** | **100%** | **1,000,000,000** | |

Reasoning: the largest share backs DePIN work, because burn-and-release needs a deep pool before recycling starts at the 850M floor. Insiders (developers and platform, 23%) vest over years, so fee income and not token dumping is what pays them. Bootstrap delegations let the network launch with a decentralised validator set before organic stake arrives.

## Fee distribution (decided; 21/13/66 from 2026-09-28)

Every transaction fee is split when its block is finalised. The split below takes effect with
**protocol version 3**: new chains start with it, and chains whose genesis has the earlier
30/13/57 switch at the v3 activation height (`State::begin_block`).

| Share | Recipient |
|---|---|
| 21% | Platform maintenance account |
| 13% | 13 developer accounts, **1% each** |
| 66% | Variable pool, split between **burning** and **validators** (below) |

### Variable pool: quadratic burn (decided)

With circulating supply `S`, `F = 850M`, and headroom `H = (S − F) / (1B − F)`:

```
burned     = pool × 66%-share × H²     (clamped so S never drops below F)
validators = pool − burned              (to the block's validators, pro rata by signed power)
```

| Burned so far | Supply | Burn, % of each fee | Validators, % of each fee |
|---|---|---|---|
| 0 | 1.000B | 66.0% | 0% |
| 37.5M | 962.5M | 37.1% | 28.9% |
| 75M | 925M | 16.5% | 49.5% |
| 112.5M | 887.5M | 4.1% | 61.9% |
| 135M | 865M | 0.66% | 65.3% |
| 150M | 850M | 0 (burning over) | 66% |

Before protocol version 3 the split was 30/13/57, with a 57% variable pool (57.0% burned at 1B)
supply, falling to 0 at the floor). Both tables are reproduced by `economics.rs` tests.

The burn is fast early and slows sharply. Validators' share of fees rises as the burn fades, and genesis-pool emissions (below) support validators during the early high-burn period. All arithmetic is integer (`u128` intermediates), and rounding remainders go to validators, so every replica computes the same result.

## Rewards pool (decided: funded at genesis)

DePIN contribution rewards and validator emissions are paid **out of a genesis-allocated pool**, with no minting. Pool size and emission schedule are **open**.

## DePIN burn-and-release (decided)

This is Civ1's DePIN-native burn. It is separate from the fee split above, which applies to ordinary transaction fees.

1. Customers pay for DePIN services (storage, compute, sensor data, quantum jobs) in CIV1. **That payment is burned.**
2. Each burn **releases** an equal value of rewards from the genesis pool to the operators whose **verified work** served the request, pro rata by verified units. Unverified or quarantined work releases nothing.
3. **At the 850M floor**, service payments stop burning and are **recycled into the rewards pool**. Operator rewards then continue indefinitely, funded by real demand instead of a shrinking pool.
4. If the pool is empty before the floor is reached, burns still reduce supply, and releases resume once recycling begins.

Supply falls only through real infrastructure usage, and rewards go only to proven work. Together with the fixed 1B cap, nothing in this system can increase supply.

## Mining (decided)

"Mining" means earning pool releases through **verified physical work** (DePIN resource classes). There is no hash-puzzle proof of work. The **quantum resource class** is a premium tier limited by **stake**: an operator must bond at least **0.0009 wCIV1** (`QuantumJobStake.minStake`, adjustable by governance). That bond is slashable (within the 7% cap) for fraudulent quantum-execution claims. See `ROADMAP-v0.2.md` §Q.

## Slashing (decided)

| | Value |
|---|---|
| Maximum penalty | **7%** of the offending validator's stake, for any single offence |
| Destination | **Rewards pool**, for both native CIV1 and wCIV1 slashes (recycled into DePIN rewards; never burned, never paid to the slasher) |
| Application | **Dripped over 23 epochs** (1/23 of the penalty per epoch). The validator is removed from the active set immediately and its self-bond is frozen until the drip completes. |
| Epoch length | **1 hour**, so a full penalty drip takes 23 hours; unbonding is 24 hours so exiting stake stays slashable for a full drip |

### Delegator protection (decided: all four layers)

1. **First-loss self-bond.** Penalties are taken from the validator's self-bond first. Each validator must keep self-bond >= **7%** of its total bonded stake, so even the maximum penalty is covered entirely by the validator. A validator below the ratio can't receive new delegations and leaves the active set until it tops up.
2. **Delegator insurance fund.** **3% of all validator income** (fee share and emissions) is paid into the insurance fund. It covers any shortfall, e.g. if governance changes parameters.
3. **Instant exit during a drip.** When a penalty drip starts, delegators may redelegate or unbond immediately with no unbonding wait, because the penalty was already assigned to the validator's self-bond.
4. **On-chain reliability scores.** Uptime, missed-precommit rate, penalty history and self-bond ratio per validator, queryable over RPC.

## Implementation status (2027-01-27)

| Item | Status |
|---|---|
| 1B fixed supply, 9 decimals, 850M floor | **Implemented** (`economics.rs`). Genesis must allocate exactly 1B CIV1 or the chain refuses to start. |
| Genesis allocation and vesting | **Implemented.** The table above, with developer (4 y, 1 y cliff) and platform (25% + 3 y linear) vesting enforced on spending. Pools and reserves sit at keyless protocol addresses `SHA3("civ1/protocol-account/v1", name)`: no private key exists, so only protocol rules move them. The treasury, liquidity and bootstrap buckets stay locked until governance adds a spending path. |
| Size-based minimum fee | **Implemented** as protocol version 2 (activate with `signal-upgrade`). |
| Fee distribution with quadratic burn | **Implemented**, split at the end of each block, reproducing the table above exactly (tested). Validator share to the signers of the parent block's certificate; 3% of it to the insurance fund. |
| DePIN rewards from the pool | **Implemented** (acceptance rewards; never minted). |
| Validator emissions from the pool | Not yet: the schedule is still open. |
| DePIN burn-and-release (service payments) | Not yet: needs the job/request model (Developer 8 tasks 8.15–8.17). |
| Staking, slashing, delegator protection | Not yet (launch track Sprint 4). |
| Local testnets | Use the same allocation; the early-operators bucket funds the validators' fee balances and the faucet, unlocked. |

**Recipients at genesis:** a testnet genesis generates keys for the platform account and the 13
developer accounts (`civ1 genesis --generate-recipients DIR`). A genesis that matters takes each
recipient's exported public key (`--economics FILE`) and derives the address from it, so that no
allocation can go to an address without a key. The placeholder file used for Testnet-0 is gone:
its addresses were derived before the rename to CIV1 and belong to no key now.

## Open

1. **The 13 developer accounts and the platform account:** final addresses (placeholders exist for testnets), and whether governance can rotate a lost or compromised key.
2. ~~**Fee market**~~ **Decided 2026-26-12: size-based.** From protocol version 2 the minimum fee is `max(min_fee, ⌈size × 0.001 CIV1 / 1024⌉)` over the signed transaction's encoding, so a ~5.3 KB transfer pays ~0.0052 CIV1 (`economics::min_fee`). Clients price it automatically. Still open: the governance-adjustable price and its bounds (needs F2).

## Implementation notes

- These are governance-controlled parameters with hard bounds in code. The recipient split must total 100%, and the floor can never be lowered below 850M or the supply raised above 1B.
- Invariant tests: for every block, `Σ balances + Σ bonded + pools = supply`, `supply ≥ 850M`, `supply ≤ 1B`, and `supply` never increases.
