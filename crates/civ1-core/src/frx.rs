//! FRX: Tessarq's native exchange router and factory, and the Civilisation.One country registry
//! (protocol version 5; docs/design/frx.md).
//!
//! - **Factory.** Every pool is registered with an `FrxPool` record: a pool id, a status
//!   (`ACTIVE`, `TESTNET`, `PAUSED`, `DEPRECATED`), its fee, an audit hash and a time-weighted price
//!   oracle. Pools still come into existence only by seeding from the liquidity bucket (a validator
//!   decision, protocol v4); the factory registers them, and v5's activation registers the pools
//!   that already exist.
//! - **Router.** `RouteSwap` trades any token for any other. TSRQ to an asset or back is one pool;
//!   asset to asset goes through TSRQ, one leg per block (every pool keeps one price per block, so
//!   the second leg can't share the first leg's clearing). If the second leg can't fill, the
//!   trader gets the TSRQ from the first.
//! - **Oracle.** Each pool accumulates its price over time (as Uniswap v2 does) and keeps hourly
//!   observations, so readers can take a time-weighted average price over up to a day. The spot
//!   price is never an oracle.
//! - **Countries.** The 137 records of `registry/civ1/country_registry_137.csv`, each with its own
//!   keyless treasury, liquidity and donation accounts. Nobody holds a key to them: validators
//!   decide, with a timelock, to put treasury funds into a pool, and the LP shares can only ever
//!   come back to the treasury. Donations can be sent by anyone and can't be spent (yet).
//! - **Governance.** `VoteFrx` proposals, decided at >2/3 of validator power. Anything that opens
//!   or moves funds waits `TIMELOCK_BLOCKS` after the decision, and can be cancelled meanwhile;
//!   pausing and deprecating take effect at once, and any single validator or bridge committee
//!   member may pause a pool.

use std::collections::BTreeSet;
use std::fmt;

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::amm::PoolReserves;
use crate::bridge::AssetId;
use crate::crypto::{hash_borsh, hash_parts, Address, Hash32};
use crate::economics::protocol_address;
use crate::exchange::HOUR_MS;

/// The protocol version that introduces FRX.
pub const PROTOCOL: u32 = 5;
/// Version of the router and factory rules (the DEX standard's `router_version`).
pub const ROUTER_VERSION: u32 = 1;
/// A decided proposal that opens something or moves funds waits this many blocks, so anyone can
/// see it coming, and validators can cancel it, before it takes effect.
pub const TIMELOCK_BLOCKS: u64 = 600;
/// Hourly oracle observations kept per pool: a time-weighted average over up to a day.
pub const MAX_OBSERVATIONS: usize = 24;
pub const OBSERVATION_PERIOD_MS: u64 = HOUR_MS;
/// Number of countries in the Civilisation.One registry.
pub const COUNTRY_COUNT: usize = 137;

const REGISTRY_CSV: &str = include_str!("../../../registry/civ1/country_registry_137.csv");

/// Identifier of the router. Keyless, and transfers to it are refused: it holds nothing.
pub fn router() -> Address {
    protocol_address("frx-router")
}

/// Identifier of the factory. Keyless, and transfers to it are refused: it holds nothing.
pub fn factory() -> Address {
    protocol_address("frx-factory")
}

/// Id of the TSRQ/`asset` pool (the DEX standard's `pool_address`). Pools are stored by asset.
pub fn pool_id(asset: &AssetId) -> Hash32 {
    hash_parts(b"tessarq/frx-pool/v1", &[&asset.0])
}

/// What can be routed: native TSRQ or a listed asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Token {
    Tsrq,
    Asset(AssetId),
}

impl std::str::FromStr for Token {
    type Err = String;
    /// `tsrq`, or an asset id in hex.
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "tsrq" | "TSRQ" => Ok(Token::Tsrq),
            _ => Ok(Token::Asset(Hash32::from_hex(s)?)),
        }
    }
}

/// Status of a pool or a country record (the DEX standard's `status_values`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    /// Open.
    Active,
    /// Open, and marked as a trial: not yet presented as production.
    Testnet,
    /// Swaps and deposits refused (orders in the block are refunded); exits stay open.
    Paused,
    /// Wound down: as paused, until validators decide otherwise.
    Deprecated,
}

impl Status {
    pub fn is_open(self) -> bool {
        matches!(self, Status::Active | Status::Testnet)
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Status::Active => "ACTIVE",
            Status::Testnet => "TESTNET",
            Status::Paused => "PAUSED",
            Status::Deprecated => "DEPRECATED",
        })
    }
}

impl std::str::FromStr for Status {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_uppercase().as_str() {
            "ACTIVE" => Ok(Status::Active),
            "TESTNET" => Ok(Status::Testnet),
            "PAUSED" => Ok(Status::Paused),
            "DEPRECATED" => Ok(Status::Deprecated),
            _ => Err(format!("unknown status `{s}` (ACTIVE, TESTNET, PAUSED or DEPRECATED)")),
        }
    }
}

/// `u128` as a decimal string in JSON, so readers in languages without 128-bit numbers keep
/// every digit.
mod u128_string {
    use serde::{de, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &u128, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&v.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u128, D::Error> {
        String::deserialize(d)?.parse().map_err(de::Error::custom)
    }
}

/// The price accumulators at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Observation {
    pub time_ms: u64,
    /// Σ (asset units per TSRQ unit, as Q64.64) · elapsed ms, wrapping at 2¹²⁸.
    #[serde(with = "u128_string")]
    pub asset_per_tsrq_cumulative: u128,
    /// Σ (TSRQ units per asset unit, as Q64.64) · elapsed ms, wrapping at 2¹²⁸.
    #[serde(with = "u128_string")]
    pub tsrq_per_asset_cumulative: u128,
}

/// `numerator / denominator` as Q64.64 (0 for an empty side). Both are u64, so it fits in u128.
fn q64(numerator: u64, denominator: u64) -> u128 {
    ((numerator as u128) << 64).checked_div(denominator as u128).unwrap_or(0)
}

/// The factory's record of a pool.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct FrxPool {
    pub asset: AssetId,
    pub pool_id: Hash32,
    pub status: Status,
    /// Swap fee on the net amount the pool absorbs, all to liquidity providers.
    pub fee_bps: u64,
    pub created_height: u64,
    /// SHA3-256 of the independent audit report that covers this pool, once there is one.
    pub audit_hash: Option<Hash32>,
    /// Raised by every change to the record other than the oracle.
    pub version: u32,
    /// The oracle: accumulators as of `oracle.time_ms`, and hourly observations, oldest first.
    pub oracle: Observation,
    pub observations: Vec<Observation>,
}

impl FrxPool {
    pub fn new(asset: AssetId, height: u64, now_ms: u64) -> FrxPool {
        let start = Observation { time_ms: now_ms, ..Observation::default() };
        FrxPool {
            asset,
            pool_id: pool_id(&asset),
            status: Status::Active,
            fee_bps: crate::amm::SWAP_FEE_BPS,
            created_height: height,
            audit_hash: None,
            version: 1,
            oracle: start,
            observations: vec![start],
        }
    }

    /// The accumulators at `now_ms`, if the pool has held `reserves` since the last update.
    pub fn observe(&self, reserves: PoolReserves, now_ms: u64) -> Observation {
        let dt = now_ms.saturating_sub(self.oracle.time_ms) as u128;
        Observation {
            time_ms: now_ms.max(self.oracle.time_ms),
            asset_per_tsrq_cumulative: self.oracle.asset_per_tsrq_cumulative.wrapping_add(q64(reserves.asset, reserves.tsrq).wrapping_mul(dt)),
            tsrq_per_asset_cumulative: self.oracle.tsrq_per_asset_cumulative.wrapping_add(q64(reserves.tsrq, reserves.asset).wrapping_mul(dt)),
        }
    }

    /// Accumulate the price the pool held since the last update, before its reserves change, and
    /// record an observation when an hour has passed since the last one.
    pub fn accumulate(&mut self, reserves: PoolReserves, now_ms: u64) {
        if now_ms <= self.oracle.time_ms {
            return;
        }
        self.oracle = self.observe(reserves, now_ms);
        if self.observations.last().is_none_or(|o| now_ms >= o.time_ms + OBSERVATION_PERIOD_MS) {
            self.observations.push(self.oracle);
            if self.observations.len() > MAX_OBSERVATIONS {
                self.observations.remove(0);
            }
        }
    }

    /// Time-weighted average prices since the oldest observation at least `window_ms` old (or the
    /// oldest kept), as Q64.64 `(asset per TSRQ, TSRQ per asset)` with the window actually used.
    /// `None` when no time has passed.
    pub fn twap(&self, reserves: PoolReserves, now_ms: u64, window_ms: u64) -> Option<(u128, u128, u64)> {
        let now = self.observe(reserves, now_ms);
        let from = self.observations.iter().rev().find(|o| now.time_ms.saturating_sub(o.time_ms) >= window_ms).or(self.observations.first())?;
        let dt = now.time_ms.checked_sub(from.time_ms).filter(|d| *d > 0)?;
        let avg = |a: u128, b: u128| a.wrapping_sub(b) / dt as u128;
        Some((avg(now.asset_per_tsrq_cumulative, from.asset_per_tsrq_cumulative), avg(now.tsrq_per_asset_cumulative, from.tsrq_per_asset_cumulative), dt))
    }
}

/// The second leg of an asset-to-asset route, waiting for the next block. Its TSRQ is held by the
/// exchange vault.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct RouteLeg {
    pub owner: Address,
    /// The pool the leg buys from.
    pub asset: AssetId,
    pub tsrq_in: u64,
    pub min_out: u64,
    pub created_height: u64,
}

pub fn route_leg_key(height: u64, n: u64) -> Hash32 {
    hash_borsh(b"tessarq/frx-route-leg/v1", &(height, n))
}

/// A Civilisation.One country (CIV1-COUNTRY-REGISTRY-1.0), with Tessarq-native accounts in place
/// of the registry's placeholder addresses.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Country {
    /// 1..=137, the registry's `country_index`.
    pub index: u16,
    /// ISO 3166-1 alpha-2 (`XK`, Kosovo, is a user-assigned code).
    pub iso: String,
    pub name: String,
    /// The registry's `bank_account_address`: an on-chain treasury, not a bank account.
    pub treasury: Address,
    /// The registry's `pools_address`: holds the LP shares the treasury has put into pools.
    pub liquidity: Address,
    pub donation_pool: Address,
    /// The registry's `ai_president_qid`: the Tessarq address of the country's AI-President
    /// identity, once validators set one. It grants no permission by itself.
    pub ai_president: Option<Address>,
    pub status: Status,
    pub version: u32,
    pub updated_height: u64,
}

pub fn country_key(index: u16) -> Hash32 {
    hash_parts(b"tessarq/civ1-country/v1", &[&index.to_le_bytes()])
}

/// The country accounts, derived from the ISO code: keyless, so only protocol rules move them.
pub fn country_account(iso: &str, role: &str) -> Address {
    protocol_address(&format!("civ1/{iso}/{role}"))
}

impl Country {
    pub fn new(index: u16, iso: &str, name: &str, height: u64) -> Country {
        Country {
            index,
            iso: iso.to_string(),
            name: name.to_string(),
            treasury: country_account(iso, "treasury"),
            liquidity: country_account(iso, "liquidity"),
            donation_pool: country_account(iso, "donations"),
            ai_president: None,
            status: Status::Testnet,
            version: 1,
            updated_height: height,
        }
    }
}

/// The registry compiled into this binary: `(index, iso, name)` in index order.
pub fn civ1_registry() -> Vec<(u16, &'static str, &'static str)> {
    REGISTRY_CSV
        .lines()
        .skip(1)
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            (f[0].parse().expect("registry index"), f[2], f[1])
        })
        .collect()
}

/// What validators can decide about FRX and the country registry.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FrxAction {
    SetPoolStatus {
        asset: AssetId,
        status: Status,
    },
    SetAuditHash {
        asset: AssetId,
        audit_hash: Option<Hash32>,
    },
    SetCountryStatus {
        country: u16,
        status: Status,
    },
    SetAiPresident {
        country: u16,
        qid: Option<Address>,
    },
    /// Move TSRQ and the asset from the country's treasury into the pool, at the pool's ratio. The
    /// LP shares go to the country's liquidity account.
    TreasuryProvide {
        country: u16,
        asset: AssetId,
        tsrq: u64,
        asset_amount: u64,
    },
    /// Burn LP shares of the country's liquidity account; both sides go to its treasury. Allowed
    /// whatever the pool's or country's status.
    TreasuryWithdraw {
        country: u16,
        asset: AssetId,
        shares: u64,
    },
    /// Cancel a decided proposal still waiting out its timelock.
    Cancel {
        proposal: Hash32,
    },
}

impl FrxAction {
    /// Blocks between the decision and the effect: none for anything that only stops things.
    pub fn delay(&self) -> u64 {
        match self {
            FrxAction::SetPoolStatus { status, .. } | FrxAction::SetCountryStatus { status, .. } if !status.is_open() => 0,
            FrxAction::Cancel { .. } => 0,
            _ => TIMELOCK_BLOCKS,
        }
    }
}

/// `nonce` makes otherwise identical proposals distinct, so an action can be decided again later.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct FrxProposal {
    pub action: FrxAction,
    pub nonce: u64,
}

impl FrxProposal {
    pub fn id(&self) -> Hash32 {
        hash_borsh(b"tessarq/frx-proposal/v1", self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct FrxVotes {
    pub proposal: FrxProposal,
    pub voters: BTreeSet<Address>,
}

/// A decided proposal waiting out its timelock.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Queued {
    pub proposal: FrxProposal,
    pub decided_height: u64,
    pub execute_at: u64,
}

/// What became of a decided proposal.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Decision {
    Queued {
        decided_height: u64,
        execute_at: u64,
    },
    Executed {
        decided_height: u64,
        height: u64,
    },
    /// The action no longer applied when its timelock ended (for example, the treasury no longer
    /// held enough); nothing changed.
    Failed {
        decided_height: u64,
        height: u64,
        reason: String,
    },
    Cancelled {
        decided_height: u64,
        height: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_compiled_registry_has_137_unique_countries_in_index_order() {
        let r = civ1_registry();
        assert_eq!(r.len(), COUNTRY_COUNT);
        for (i, (index, iso, name)) in r.iter().enumerate() {
            assert_eq!(*index as usize, i + 1);
            assert!(iso.len() == 2 && iso.bytes().all(|b| b.is_ascii_uppercase()), "{iso}");
            assert!(!name.is_empty());
        }
        assert_eq!(r.iter().map(|c| c.1).collect::<BTreeSet<_>>().len(), COUNTRY_COUNT);
        assert_eq!(r.iter().map(|c| c.2).collect::<BTreeSet<_>>().len(), COUNTRY_COUNT);
        assert_eq!(r[0], (1, "US", "United States"));
        assert!(r.contains(&(99, "CI", "Côte d'Ivoire")));
    }

    #[test]
    fn country_accounts_are_distinct_and_keyless() {
        let accounts: BTreeSet<Address> = civ1_registry()
            .iter()
            .flat_map(|(i, iso, name)| {
                let c = Country::new(*i, iso, name, 0);
                [c.treasury, c.liquidity, c.donation_pool]
            })
            .collect();
        assert_eq!(accounts.len(), 3 * COUNTRY_COUNT);
        assert!(!accounts.contains(&router()) && !accounts.contains(&factory()));
    }

    #[test]
    fn the_oracle_averages_the_price_over_time() {
        let mut p = FrxPool::new(Hash32::ZERO, 1, 0);
        let one_to_two = PoolReserves { tsrq: 1_000, asset: 2_000 };
        p.accumulate(one_to_two, HOUR_MS); // 2 asset per TSRQ for the first hour
        let one_to_four = PoolReserves { tsrq: 1_000, asset: 4_000 };
        p.accumulate(one_to_four, 2 * HOUR_MS); // then 4 for the second
        assert_eq!(p.observations.len(), 3);
        let (asset_per_tsrq, _, window) = p.twap(one_to_four, 2 * HOUR_MS, 2 * HOUR_MS).unwrap();
        assert_eq!(window, 2 * HOUR_MS);
        assert_eq!(asset_per_tsrq, 3u128 << 64, "the average of 2 and 4");
        let (last_hour, _, _) = p.twap(one_to_four, 2 * HOUR_MS, HOUR_MS).unwrap();
        assert_eq!(last_hour, 4u128 << 64);
    }

    #[test]
    fn a_one_block_price_spike_barely_moves_the_hourly_average() {
        let mut p = FrxPool::new(Hash32::ZERO, 1, 0);
        let fair = PoolReserves { tsrq: 1_000_000, asset: 1_000_000 };
        p.accumulate(fair, HOUR_MS - 1_000);
        let spiked = PoolReserves { tsrq: 500_000, asset: 2_000_000 }; // 4x for one second
        p.accumulate(spiked, HOUR_MS);
        let (avg, _, _) = p.twap(fair, HOUR_MS, HOUR_MS).unwrap();
        let avg = avg as f64 / (1u128 << 64) as f64;
        assert!((avg - 1.0).abs() < 0.001, "{avg}");
    }

    #[test]
    fn observations_are_kept_for_a_day() {
        let mut p = FrxPool::new(Hash32::ZERO, 1, 0);
        for h in 1..=40 {
            p.accumulate(PoolReserves { tsrq: 1, asset: 1 }, h * HOUR_MS);
        }
        assert_eq!(p.observations.len(), MAX_OBSERVATIONS);
        assert_eq!(p.observations[0].time_ms, 17 * HOUR_MS);
    }

    #[test]
    fn only_restrictive_actions_skip_the_timelock() {
        let a = Hash32::ZERO;
        assert_eq!(FrxAction::SetPoolStatus { asset: a, status: Status::Paused }.delay(), 0);
        assert_eq!(FrxAction::SetPoolStatus { asset: a, status: Status::Deprecated }.delay(), 0);
        assert_eq!(FrxAction::SetPoolStatus { asset: a, status: Status::Active }.delay(), TIMELOCK_BLOCKS);
        assert_eq!(FrxAction::TreasuryProvide { country: 1, asset: a, tsrq: 1, asset_amount: 1 }.delay(), TIMELOCK_BLOCKS);
        assert_eq!(FrxAction::TreasuryWithdraw { country: 1, asset: a, shares: 1 }.delay(), TIMELOCK_BLOCKS);
        assert_eq!(FrxAction::Cancel { proposal: a }.delay(), 0);
    }

    #[test]
    fn tokens_and_statuses_parse() {
        assert_eq!("tsrq".parse::<Token>().unwrap(), Token::Tsrq);
        assert_eq!(Hash32::ZERO.to_hex().parse::<Token>().unwrap(), Token::Asset(Hash32::ZERO));
        assert_eq!("paused".parse::<Status>().unwrap(), Status::Paused);
        assert_eq!(serde_json::to_string(&Status::Testnet).unwrap(), "\"TESTNET\"");
    }
}
