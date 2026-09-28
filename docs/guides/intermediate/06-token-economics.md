# 6. Token economics

**Level:** intermediate · **Time:** 15 minutes · **Canonical spec:** [TOKENOMICS.md](../../TOKENOMICS.md)

This guide explains the reasoning behind the TSRQ token design. Read it with one caveat in mind:
**some of this is a decided v0.2 spec that isn't built yet.** The table below shows what's what.

## Implemented today vs specified for v0.2

| Topic | In the code today (`0.2.0-dev`) | Still to come |
|---|---|---|
| Supply | ✅ **1,000,000,000 TSRQ**, fixed at genesis, never minted (genesis must allocate exactly this) | — |
| Units | ✅ 9 decimals: 1 TSRQ = 10⁹ base units. CLI amounts and fees are in base units. | — |
| Allocation and vesting | ✅ The table below; developer and platform vesting is enforced on spending | — |
| Fees | ✅ Size-based (protocol 2), split at the end of each block: 21% platform, 13% developers, 66% burn/validator pool (protocol 3; 30/13/57 before) | Governance-adjustable fee price |
| Floor | ✅ Burning stops at **850,000,000 TSRQ** | — |
| DePIN rewards | ✅ Paid from the **genesis rewards pool** on acceptance | Burn-and-release for service payments; validator emissions |
| Staking and slashing | None; the validator set is fixed in genesis | Bonded stake, 7% maximum slash dripped over 23 hours |

## Supply: fixed and only ever shrinking

All 1B TSRQ are created at genesis, and nothing can ever create more. Supply can only go **down**,
through burning, and never below the **850M floor**. So at most 150M TSRQ can ever be burned.

Where the 1B goes:

| Bucket | Share | Why |
|---|---|---|
| Rewards pool | 40% | Pays DePIN operators and validators. It's the biggest bucket because the whole system pays for verified work from it. |
| Ecosystem treasury | 15% | Spent only by governance proposal |
| Developers (13 × 1%) | 13% | 4-year vesting with a 1-year cliff |
| Platform reserve | 10% | 25% at genesis, the rest over 3 years |
| Liquidity and bridge | 10% | wTSRQ markets and bridge float |
| Validator bootstrap | 5% | Delegated to early independent validators so the network starts decentralised |
| Early operators | 5% | Earned during testnets |
| Insurance fund | 2% | Covers delegators if a slashing shortfall is ever validated |

## Where a fee goes

Every transaction fee is split when its block is finalised:

```
fee ─┬─ 21% ─► platform maintenance
     ├─ 13% ─► 13 developer accounts (1% each)
     └─ 66% ─► variable pool ─┬─ burned      = 66% × H²
                              └─ validators  = the rest
```

`H` is the **headroom**: how far supply still is above the floor, from 1 (nothing burned yet)
down to 0 (at the floor):

```
H = (supply − 850M) / (1B − 850M)
```

Because `H` is squared, burning is **fast at first and then tails off**:

| Burned so far | Burn share of each fee | Validator share of each fee |
|---|---|---|
| 0 | 66.0% | 0% |
| 37.5M | 37.1% | 28.9% |
| 75M | 16.5% | 49.5% |
| 150M (floor) | 0% | 66% |

Early on, validators earn little from fees. The rewards pool's emissions support them until the
burn fades.

Here's the arithmetic for a 100-unit fee when 75M has been burned: supply = 925M, H = 75/150 = 0.5,
H² = 0.25. The platform gets 21, developers 13 (1 each), burned = 66 × 0.25 = 16.5, and
validators get 49.5. In the real implementation all maths is integer, and rounding remainders go
to validators.

## DePIN burn-and-release

This is separate from ordinary fees. It's how customers pay for real infrastructure:

1. A customer pays in TSRQ for a DePIN service: storage, compute, sensor data or a quantum job. **That payment is burned.**
2. The same value is **released from the rewards pool** to the operators whose *verified* work served the request, split pro rata by verified units. Quarantined or rejected work gets nothing.
3. **At the 850M floor**, payments stop being burned and are **recycled into the pool** instead, so operator rewards can continue indefinitely, funded by real demand.

Supply falls only when real infrastructure is used, and rewards go only to proven work.

## "Mining" on Tessarq

There's no hash-puzzle proof of work. "Mining" means **earning pool releases by doing verified
physical work**. The **quantum** resource class is a premium tier: an operator must bond at least
**0.0009 wTSRQ** in the `QuantumJobStake` contract (see [guide 7](07-evm-contracts-on-sepolia.md)).

## Slashing and protecting delegators (planned)

If a validator misbehaves (for example by double-signing):

- The penalty is **at most 7%** of its stake per offence.
- It's **dripped over 23 one-hour epochs**. The validator leaves the active set immediately and its self-bond is frozen until the drip completes.
- Slashed tokens go to the **rewards pool**. They aren't burned and aren't paid to whoever reported the offence.

Delegators (people who lend their stake to a validator) are protected by four layers:

1. **First-loss self-bond.** Each validator must self-bond at least 7% of its total stake, so the validator's own funds cover even the maximum penalty.
2. **Insurance fund.** 3% of all validator income flows into it.
3. **Instant exit.** Delegators can leave immediately when a penalty starts.
4. **Public reliability scores.** Each validator's uptime, missed votes and penalty history are queryable.

## Still open

- The actual addresses of the 13 developer accounts and the platform account, and whether a lost key can be rotated.
- The fee market: the minimum fee, and whether fees should scale with transaction size. Post-quantum signatures make every transaction at least ~5 KB, so size matters more than on classical chains.
