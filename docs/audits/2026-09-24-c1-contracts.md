# Security review: C1 contract system, 2026-09-24

| | |
|---|---|
| **Scope** | `contracts/src/CivilisationOneD10.sol`, `WrappedQMC.sol`, `QuantumJobStake.sol` (Solidity 0.8.28, OpenZeppelin v5.7.0), plus a dependency scan of the Rust workspace |
| **Baseline** | commit `31f68b8`; fixes land in the commit that adds this report |
| **Method** | Line-by-line manual review; Slither 0.11.6 (102 detectors); Foundry unit tests, fuzz tests (2,000 runs) and a stateful invariant test (256 runs × 64 calls with random stake, unstake, withdraw, slash, time-warp and settle); `forge coverage`; `cargo audit` (RustSec) |
| **Reviewer** | Internal engineering review (Claude Code). **This is not an independent third-party audit.** An external audit is still required before mainnet or before real value is bridged. |

## Summary

| Severity | Found | Fixed | Acknowledged |
|---|---|---|---|
| High | 2 | 1 | 1 (architectural) |
| Medium | 3 | 3 | 0 |
| Low | 3 | 3 | 0 |
| Informational / centralisation | 7 | 3 | 4 |

After the fixes: **33/33 tests pass**; coverage is **99.3% of lines, 98.9% of statements, 94.4% of branches, 100% of functions**; the conservation invariant holds over 16,384 random calls, including 2,748 slashes; Slither shows only the three accepted patterns below; `cargo audit` finds **0 advisories** in 173 Rust crates.

## Findings

### C-01 · High · Fixed: the same evidence could slash an account repeatedly
`QuantumJobStake.slash` only checked that the D10 commitment existed. The slasher role could cite one offence any number of times, taking 7% each time and draining the stake. That violates the "7% at worst" rule.
**Fix:** `evidenceUsed[evidence]` makes each commitment usable once (`EvidenceAlreadyUsed`). Test: `test_evidenceCannotBeReused`.

### C-02 · Medium · Fixed: more than 7% could be taken within one drip window
A slash during an active drip was folded into it and restarted the clock, so stacked penalties could exceed 7% within 23 hours.
**Fix:** a jailed account can't be slashed again (`AlreadyJailed`). A later, separate offence can be punished only after the current drip completes, and the finished drip is settled first, so nothing carries over. Test: `test_noSecondSlashDuringDrip`.

### C-03 · Low · Fixed: any commitment type could justify a slash
An ordinary `OBSERVATION` or `UPTIME_PROOF` commitment was accepted as evidence.
**Fix:** only `MessageType.DISPUTE` commitments are accepted (`WrongEvidenceType`). Test: `test_evidenceMustBeDispute`.

### C-04 · Low · Fixed: eligibility stayed blocked until someone called `settle`
`isJailed` returned true while any penalty was unapplied, so an operator whose drip had fully elapsed stayed ineligible until someone settled it.
**Fix:** the jail lasts exactly the 23-epoch window; the due penalty is still deducted lazily and reflected in `isEligible`. Test: `test_eligibleAfterDripWithoutSettle`.

### W-01 · Medium · Fixed: a compromised bridge could mint the whole cap at once
Any `BRIDGE_ROLE` key could mint up to 1B wQMC in one transaction.
**Fix:** a per-day circuit breaker (`mintLimitPerWindow`, default 10M wQMC = 1% of supply per day, adjustable by the admin). Test: `test_mintRateLimitPerWindow`.

### W-02 · Medium · Fixed: no emergency stop
There was no way to halt minting during a bridge incident.
**Fix:** `PAUSER_ROLE` can pause **minting only**; `bridgeBurn` redemptions always stay open, so holders can never be locked in. Only the admin can unpause. Test: `test_pauseStopsMintButNotRedeem`.

### W-03 · High · Acknowledged (architectural): the bridge is not post-quantum
The EVM can't verify QMC's ML-DSA commit certificates economically, so wQMC minting relies on a `BRIDGE_ROLE` committee with classical ECDSA keys. A committee compromise, or a future quantum break of ECDSA, would let an attacker mint unbacked wQMC, limited by W-01's rate limit and stoppable by W-02's pause.
**Recommendation:** a threshold committee (e.g. a multisig) whose membership is attested by QMC validators; a proof-of-reserve monitor comparing wQMC supply with QMC locked on the native chain; and, longer term, a zero-knowledge proof of ML-DSA commit certificates.

### D-02 · Low · Fixed: renouncing ownership would permanently freeze D10
`Ownable.renounceOwnership` would have left D10 with no way to add or revoke relayers.
**Fix:** renounce is disabled (`RenounceDisabled`); rotate through `transferOwnership` + `acceptOwnership` instead. Test: `test_renounceIsDisabled`.

### Informational and centralisation

| ID | Status | Note |
|---|---|---|
| D-01 | Fixed (pre-audit) | Hash chain enforcement, monotonic timestamps and two-step admin, relative to the provided D10 draft; see `docs/CONTRACTS.md`. |
| D-03 | Fixed | The constructor parameter shadowed `administrator()`; renamed to `initialAdministrator`. |
| C-05 | Fixed | Constructor zero-address checks for `wqmc`, `d10` and the slash sink; `SlashSinkChanged` is now indexed. |
| C-06 | Acknowledged | `requestUnstake` resets the unbonding timer for the whole unbonding balance. This only affects the caller, not other users. |
| C-07 | Acknowledged | Centralisation: the admin can raise `minStake`, which makes existing stakers ineligible, and can change the slash sink. The slasher chooses the target and the bps, bounded by the 7% cap, one use per evidence and one drip at a time. Both roles should be multisig or governance-controlled; admin transfer already has a 3-day delay. |
| D-04 | Acknowledged | Authorised D10 submitters are trusted to register for any `nodeId`. D10 proves that a record existed, not that it was true. |
| W-04 | Acknowledged | `MAX_SUPPLY` is fixed at 1B while native supply can fall to 850M. Backing (wQMC ≤ locked QMC) is enforced by the bridge, not by this contract; see W-03. |

### Slither results accepted by design

| Detector | Location | Why it is safe |
|---|---|---|
| divide-before-multiply | `duePenalty`: `epochs = elapsed / EPOCH` then `total * epochs / 23` | Intentional: the drip moves in whole one-hour epochs. Flooring can only **under**-charge part-way through, and at epoch 23 the due amount is exactly `total - applied`. The fuzz test checks the exact amount for random stakes, bps and elapsed times. |
| incorrect-equality | `_settle`: `due == 0` | An early return when nothing is due; not a balance-equality check an attacker can influence. |
| timestamp | drip, jail, unbonding, D10 drift checks | Granularity is hours (drip and unbonding) or minutes (D10 drift). Block-producer timestamp skew of seconds has no material effect. |

## Out of scope and remaining work

- The Rust chain (`qmc-core`, `qmc-node`) had only a dependency scan here; its logic is covered by its own adversarial test suites, not by this review.
- The bridge relayer and the D10 anchor relayer are not built yet; they need their own review.
- An **independent external audit** is required before mainnet or before any real value is bridged.
