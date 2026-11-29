//! TSRQ token economics (docs/TOKENOMICS.md): fixed supply, genesis allocation with vesting,
//! keyless protocol accounts, and the per-block fee split with a quadratic burn to the floor.
//!
//! Nothing here can increase supply: every TSRQ exists from genesis, rewards are paid out of the
//! rewards pool, and the only supply change is burning, which stops at the floor.

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::crypto::{hash, Address};
use crate::genesis::GenesisAccount;

/// Base units per TSRQ (9 decimals).
pub const UNIT: u64 = 1_000_000_000;
/// Every TSRQ that will ever exist, all created at genesis.
pub const TOTAL_SUPPLY: u64 = 1_000_000_000 * UNIT;
/// Burning can never take supply below this.
pub const SUPPLY_FLOOR: u64 = 850_000_000 * UNIT;
pub const DEVELOPER_COUNT: usize = 13;
pub const YEAR_MS: u64 = 365 * 24 * 60 * 60 * 1000;
pub const BPS: u64 = 10_000;
/// Platform share of fees from protocol version 3 (21%; TOKENOMICS.md, decided 2026-09-28).
/// With the developers' 13%, the variable pool (burn and validators) is 66%. Chains whose genesis
/// set the earlier 30% switch at the v3 activation height (`State::begin_block`).
pub const PLATFORM_FEE_BPS_V3: u64 = 2100;
/// From protocol version 2, fees scale with size: base units per KiB of the signed transaction
/// (0.001 TSRQ; a ~5.3 KB transfer pays ~0.0052 TSRQ). Post-quantum signatures make every
/// transaction at least 5 KB, so a flat dust minimum would make fee income, the burn and spam
/// resistance all negligible.
pub const FEE_PER_KIB_V2: u64 = UNIT / 1000;

/// Minimum fee for a signed transaction of `tx_bytes` (its borsh encoding) under
/// `protocol_version`. Version 1 keeps the flat `min_fee`.
pub fn min_fee(flat_min: u64, protocol_version: u32, tx_bytes: usize) -> u64 {
    if protocol_version < 2 {
        return flat_min;
    }
    let sized = (tx_bytes as u128 * FEE_PER_KIB_V2 as u128).div_ceil(1024);
    flat_min.max(sized.min(u64::MAX as u128) as u64)
}

/// Address with no private key: funds there move only through protocol rules.
/// (An address is SHA3 of a public key under a different domain, so no key can match it.)
pub fn protocol_address(name: &str) -> Address {
    hash(b"tessarq/protocol-account/v1", name.as_bytes())
}

pub fn rewards_pool() -> Address {
    protocol_address("rewards-pool")
}
pub fn insurance_fund() -> Address {
    protocol_address("insurance-fund")
}
pub fn ecosystem_treasury() -> Address {
    protocol_address("ecosystem-treasury")
}
pub fn liquidity_bridge() -> Address {
    protocol_address("liquidity-bridge")
}
pub fn validator_bootstrap() -> Address {
    protocol_address("validator-bootstrap")
}
pub fn early_operators() -> Address {
    protocol_address("early-operators")
}

/// Linear vesting of `locked` units from `start_ms` over `duration_ms`, nothing before the cliff.
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Vesting {
    pub locked: u64,
    pub start_ms: u64,
    pub cliff_ms: u64,
    pub duration_ms: u64,
}

impl Vesting {
    /// Units still locked at `now_ms`.
    pub fn unvested(&self, now_ms: u64) -> u64 {
        let elapsed = now_ms.saturating_sub(self.start_ms);
        if elapsed < self.cliff_ms {
            self.locked
        } else if elapsed >= self.duration_ms {
            0
        } else {
            self.locked - (self.locked as u128 * elapsed as u128 / self.duration_ms as u128) as u64
        }
    }
}

/// Fee recipients and split, fixed at genesis (governance-adjustable within bounds later).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Economics {
    pub platform: Address,
    pub developers: Vec<Address>,
    /// Share of each block's fees to the platform account (2100 = 21%).
    pub platform_fee_bps: u64,
    /// Share to the developers, split equally (1300 = 13%, 1% each).
    pub developer_fee_bps: u64,
    /// Share of validators' fee income paid into the insurance fund (300 = 3%).
    pub insurance_bps: u64,
    pub supply_floor: u64,
}

impl Default for Economics {
    /// Keyless placeholders: fees sent here are locked until real recipients are configured.
    fn default() -> Self {
        Economics {
            platform: protocol_address("placeholder/platform"),
            developers: (1..=DEVELOPER_COUNT).map(|i| protocol_address(&format!("placeholder/developer-{i:02}"))).collect(),
            platform_fee_bps: PLATFORM_FEE_BPS_V3,
            developer_fee_bps: 1300,
            insurance_bps: 300,
            supply_floor: SUPPLY_FLOOR,
        }
    }
}

impl Economics {
    /// Hard bounds that no configuration (or future governance) may cross.
    pub fn validate(&self) -> Result<(), String> {
        if self.developers.len() != DEVELOPER_COUNT {
            return Err(format!("economics needs exactly {DEVELOPER_COUNT} developer accounts"));
        }
        let mut all: Vec<Address> = self.developers.clone();
        all.push(self.platform);
        all.sort();
        if all.windows(2).any(|w| w[0] == w[1]) {
            return Err("platform and developer accounts must be distinct".into());
        }
        if self.platform_fee_bps + self.developer_fee_bps > BPS || self.insurance_bps > BPS {
            return Err("fee shares exceed 100%".into());
        }
        if self.supply_floor < SUPPLY_FLOOR || self.supply_floor > TOTAL_SUPPLY {
            return Err("supply floor must stay within 850M..=1B TSRQ".into());
        }
        Ok(())
    }
}

/// How one block's collected fees are distributed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FeeSplit {
    pub platform: u64,
    pub per_developer: u64,
    pub burned: u64,
    pub insurance: u64,
    /// To the block's validators; includes every rounding remainder.
    pub validators: u64,
}

/// Split `fees` at circulating `supply`: platform and developer shares, then the variable pool,
/// of which `pool × H²` is burned, with headroom `H = (supply − floor) / (TOTAL − floor)`. All
/// integer arithmetic; rounding remainders go to validators, so the parts always sum to `fees`.
pub fn split_fees(fees: u64, supply: u64, e: &Economics) -> FeeSplit {
    let share = |bps: u64| (fees as u128 * bps as u128 / BPS as u128) as u64;
    let platform = share(e.platform_fee_bps);
    let per_developer = share(e.developer_fee_bps) / e.developers.len().max(1) as u64;
    let variable = share(BPS - e.platform_fee_bps - e.developer_fee_bps);
    let headroom = supply.saturating_sub(e.supply_floor) as u128;
    let range = (TOTAL_SUPPLY - e.supply_floor).max(1) as u128;
    let burned = ((variable as u128 * headroom / range * headroom / range) as u64).min(headroom as u64);
    let validator_income = fees - platform - per_developer * e.developers.len() as u64 - burned;
    let insurance = (validator_income as u128 * e.insurance_bps as u128 / BPS as u128) as u64;
    FeeSplit { platform, per_developer, burned, insurance, validators: validator_income - insurance }
}

/// The canonical genesis allocation (TOKENOMICS.md). Sums to exactly `TOTAL_SUPPLY`.
pub fn genesis_allocation(genesis_time_ms: u64, platform: Address, developers: &[Address]) -> Vec<GenesisAccount> {
    assert_eq!(developers.len(), DEVELOPER_COUNT);
    let tsrq = |n: u64| n * UNIT;
    let plain = |address, balance| GenesisAccount { address, balance, vesting: None };
    let mut accounts = vec![
        plain(rewards_pool(), tsrq(400_000_000)),
        plain(ecosystem_treasury(), tsrq(150_000_000)),
        // 25% liquid at genesis, the remaining 75M linear over 3 years.
        GenesisAccount {
            address: platform,
            balance: tsrq(100_000_000),
            vesting: Some(Vesting { locked: tsrq(75_000_000), start_ms: genesis_time_ms, cliff_ms: 0, duration_ms: 3 * YEAR_MS }),
        },
        plain(liquidity_bridge(), tsrq(100_000_000)),
        plain(validator_bootstrap(), tsrq(50_000_000)),
        plain(early_operators(), tsrq(50_000_000)),
        plain(insurance_fund(), tsrq(20_000_000)),
    ];
    // 13 × 10M, 4-year linear vesting with a 1-year cliff.
    accounts.extend(developers.iter().map(|&address| GenesisAccount {
        address,
        balance: tsrq(10_000_000),
        vesting: Some(Vesting { locked: tsrq(10_000_000), start_ms: genesis_time_ms, cliff_ms: YEAR_MS, duration_ms: 4 * YEAR_MS }),
    }));
    accounts
}

/// Move `amount` of an unvested genesis balance from `from` to a new plain account (for example,
/// testnet faucets and validator fee balances carved out of the early-operators bucket).
pub fn carve(accounts: &mut Vec<GenesisAccount>, from: Address, to: Address, amount: u64) -> Result<(), String> {
    let src = accounts.iter_mut().find(|a| a.address == from && a.vesting.is_none()).ok_or("carve source must be a plain genesis account")?;
    src.balance = src.balance.checked_sub(amount).ok_or("carve exceeds source balance")?;
    accounts.push(GenesisAccount { address: to, balance: amount, vesting: None });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocation_is_exactly_the_supply() {
        let devs: Vec<Address> = (0..13).map(|i| protocol_address(&format!("d{i}"))).collect();
        let a = genesis_allocation(0, protocol_address("p"), &devs);
        assert_eq!(a.iter().map(|x| x.balance).sum::<u64>(), TOTAL_SUPPLY);
    }

    /// (burned so far in M TSRQ, burn %, validator % of each fee before insurance) for a platform
    /// share, as in TOKENOMICS.md.
    fn check_table(platform_bps: u64, rows: &[(f64, f64, f64)]) {
        let e = Economics { platform_fee_bps: platform_bps, ..Economics::default() };
        let fees = 1_000_000 * UNIT; // large enough that rounding is negligible
        for &(burned_m, burn_pct, validator_pct) in rows {
            let supply = TOTAL_SUPPLY - (burned_m * 1e6) as u64 * UNIT;
            let s = split_fees(fees, supply, &e);
            let pct = |x: u64| x as f64 * 100.0 / fees as f64;
            assert!((pct(s.burned) - burn_pct).abs() < 0.06, "burned {burned_m}M: {:.2}%", pct(s.burned));
            assert!((pct(s.validators + s.insurance) - validator_pct).abs() < 0.06, "burned {burned_m}M: validators {:.2}%", pct(s.validators + s.insurance));
            assert_eq!(pct(s.platform), platform_bps as f64 / 100.0);
            assert_eq!(pct(s.per_developer * 13), 13.0);
            assert_eq!(s.platform + s.per_developer * 13 + s.burned + s.insurance + s.validators, fees, "parts sum to the fees");
        }
    }

    #[test]
    fn fee_split_reproduces_the_tokenomics_table() {
        assert_eq!(Economics::default().platform_fee_bps, 2100);
        check_table(2100, &[(0.0, 66.0, 0.0), (37.5, 37.1, 28.9), (75.0, 16.5, 49.5), (112.5, 4.1, 61.9), (135.0, 0.66, 65.3), (150.0, 0.0, 66.0)]);
    }

    #[test]
    fn fee_split_before_protocol_3_used_30_percent() {
        check_table(3000, &[(0.0, 57.0, 0.0), (37.5, 32.1, 24.9), (75.0, 14.3, 42.7), (112.5, 3.6, 53.4), (135.0, 0.57, 56.4), (150.0, 0.0, 57.0)]);
    }

    #[test]
    fn split_never_burns_below_the_floor_and_conserves_small_fees() {
        let e = Economics::default();
        for fees in [0, 1, 7, 10, 13, 99, 1000, 12_345] {
            for supply in [TOTAL_SUPPLY, SUPPLY_FLOOR + 3, SUPPLY_FLOOR] {
                let s = split_fees(fees, supply, &e);
                assert_eq!(s.platform + s.per_developer * 13 + s.burned + s.insurance + s.validators, fees);
                assert!(supply - s.burned >= SUPPLY_FLOOR);
            }
        }
        assert_eq!(split_fees(10_000, SUPPLY_FLOOR, &e).burned, 0, "no burning at the floor");
    }

    #[test]
    fn vesting_schedule() {
        let v = Vesting { locked: 1000, start_ms: 100, cliff_ms: 250, duration_ms: 1000 };
        assert_eq!(v.unvested(0), 1000);
        assert_eq!(v.unvested(349), 1000, "before the cliff");
        assert_eq!(v.unvested(350), 750, "at the cliff, a quarter has vested");
        assert_eq!(v.unvested(600), 500);
        assert_eq!(v.unvested(1100), 0);
    }

    #[test]
    fn bounds() {
        let mut e = Economics::default();
        assert!(e.validate().is_ok());
        e.supply_floor = SUPPLY_FLOOR - 1;
        assert!(e.validate().is_err());
        let mut e = Economics::default();
        e.developers.pop();
        assert!(e.validate().is_err());
        let mut e = Economics::default();
        e.developers[1] = e.developers[0];
        assert!(e.validate().is_err());
    }
}
