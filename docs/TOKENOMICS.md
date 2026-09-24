# QMC token economics (v0.2 spec)

Status: **decided** items were set by the project owner on 2026-09-24. **Open** items are still to be decided.

## Supply (decided)

| | Value |
|---|---|
| Genesis supply | **1,000,000,000 QMC**, all created at genesis; **nothing is ever minted** |
| Supply floor | **850,000,000 QMC**; burning can never take supply below it (at most 150M is ever burned) |
| Base unit | Proposed: 9 decimals (1 QMC = 10⁹ units; 10¹⁸ units total fits in `u64`) |

v0.1's mint-on-acceptance DePIN reward is removed. All rewards are paid from a **genesis rewards pool**.

## Fee distribution (decided)

Every transaction fee is split when its block is finalised:

| Share | Recipient |
|---|---|
| 30% | Platform maintenance account |
| 13% | 13 developer accounts, **1% each** |
| 57% | Variable pool, split between **burning** and **validators** (below) |

### Variable pool: quadratic burn (decided)

With circulating supply `S`, `F = 850M`, and headroom `H = (S − F) / (1B − F)`:

```
burned     = pool × 57%-share × H²     (clamped so S never drops below F)
validators = pool − burned              (to the block's validators, pro rata by signed power)
```

| Burned so far | Supply | Burn, % of each fee | Validators, % of each fee |
|---|---|---|---|
| 0 | 1.000B | 57.0% | 0% |
| 37.5M | 962.5M | 32.1% | 24.9% |
| 75M | 925M | 14.3% | 42.7% |
| 112.5M | 887.5M | 3.6% | 53.4% |
| 135M | 865M | 0.57% | 56.4% |
| 150M | 850M | 0 (burning over) | 57% |

The burn is fast early and slows sharply. Validators' share of fees rises as the burn fades, and genesis-pool emissions (below) support validators during the early high-burn period. All arithmetic is integer (`u128` intermediates), and rounding remainders go to validators, so every replica computes the same result.

## Rewards pool (decided: funded at genesis)

DePIN contribution rewards and validator emissions are paid **out of a genesis-allocated pool** on a schedule, with no minting. When the pool is empty, rewards stop. Pool size and emission schedule are **open**.

## Open

1. **Genesis allocation of the 1B:** rewards pool, platform, developers, validators/early operators, community or treasury, and any vesting.
2. **The 13 developer accounts and the platform account:** addresses, and whether governance can rotate a lost or compromised key.
3. **Slashing ("slow" by design):** mechanics to be decided; see the brainstorm in the conversation and `ROADMAP-v0.2.md` §A.
4. **Where slashed stake goes:** burn (within the 150M burn limit), the rewards pool, or a reporter bounty.
5. **Fee market:** minimum fee and whether fees scale with transaction size (post-quantum signatures make every transaction ≥ 5 KB).

## Implementation notes

- These are governance-controlled parameters with hard bounds in code. The recipient split must total 100%, and the floor can never be lowered below 850M or the supply raised above 1B.
- Invariant tests: for every block, `Σ balances + Σ bonded + pools = supply`, `supply ≥ 850M`, `supply ≤ 1B`, and `supply` never increases.
