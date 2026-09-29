//! Native exchange pools (protocol version 4; docs/design/native-exchange.md §3–4 and
//! docs/design/amm-security.md). Pricing and LP-share arithmetic are `crate::amm`; the per-block
//! uniform price is `crate::clearing`.
//!
//! Every pool's tokens are held by one keyless account, the exchange vault, and each pool's
//! reserves are tracked in its `Pool` record. Reserves change only through pool transactions, so
//! tokens sent to the vault by other means can never move a pool's price (no donation attack),
//! and the vault always holds at least the sum of the reserves (plus, from protocol v5, the TSRQ of
//! route legs waiting for the next block).

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::amm::PoolReserves;
use crate::bridge::AssetId;
use crate::crypto::{hash_parts, Address, Hash32};

pub const HOUR_MS: u64 = 60 * 60 * 1000;
/// A block's net trade may take in at most 2.47% of a reserve, which moves a constant-product
/// price by about 5% (amm-security.md, S3).
pub const DEFAULT_MAX_NET_IN_BPS: u64 = 247;
/// A pool may pay out at most 10% of each reserve (as it stood at the start of the hour) per
/// hour, net of what it takes in (S2).
pub const DEFAULT_OUTFLOW_BPS_PER_HOUR: u64 = 1_000;

/// The keyless account holding every pool's reserves and the swap orders of the current block.
pub fn vault() -> Address {
    crate::economics::protocol_address("exchange-vault")
}

pub fn position_key(owner: &Address, asset: &AssetId) -> Hash32 {
    hash_parts(b"tessarq/lp-position/v1", &[&owner.0, &asset.0])
}

/// A TSRQ/asset pool, keyed by the asset.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Pool {
    pub asset: AssetId,
    pub tsrq_reserve: u64,
    pub asset_reserve: u64,
    /// LP shares in existence, including `amm::MINIMUM_LIQUIDITY` locked forever at creation.
    pub total_shares: u64,
    /// Deposits may not take the asset reserve above this (the launch size cap, S4).
    pub max_asset_reserve: u64,
    pub max_net_in_bps: u64,
    pub outflow_bps_per_hour: u64,
    /// Hourly outflow window: its start, the reserves at its start, and what was paid out since.
    pub window_start_ms: u64,
    pub window_tsrq_ref: u64,
    pub window_asset_ref: u64,
    pub tsrq_out_in_window: u64,
    pub asset_out_in_window: u64,
}

impl Pool {
    pub fn reserves(&self) -> PoolReserves {
        PoolReserves { tsrq: self.tsrq_reserve, asset: self.asset_reserve }
    }

    /// Roll the hourly window forward to `now` if a new hour has started.
    pub fn roll_window(&mut self, now_ms: u64) {
        let start = now_ms - now_ms % HOUR_MS;
        if start != self.window_start_ms {
            self.window_start_ms = start;
            self.window_tsrq_ref = self.tsrq_reserve;
            self.window_asset_ref = self.asset_reserve;
            self.tsrq_out_in_window = 0;
            self.asset_out_in_window = 0;
        }
    }

    /// How much more TSRQ and asset the pool may pay out this hour (after `roll_window`).
    pub fn outflow_allowance(&self) -> (u64, u64) {
        let cap = |r: u64| (r as u128 * self.outflow_bps_per_hour as u128 / crate::amm::BPS as u128) as u64;
        (cap(self.window_tsrq_ref).saturating_sub(self.tsrq_out_in_window), cap(self.window_asset_ref).saturating_sub(self.asset_out_in_window))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct LpPosition {
    pub owner: Address,
    pub asset: AssetId,
    pub shares: u64,
}

/// A swap waiting for the end of its block. Its input is already held by the vault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingOrder {
    pub asset: AssetId,
    pub order: crate::clearing::Order,
    /// The first leg of an FRX route (protocol v5): the TSRQ it buys stays in the vault and buys
    /// from this pool in the next block, for at least this much.
    pub then: Option<(AssetId, u64)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outflow_allowance_resets_each_hour() {
        let mut p = Pool {
            asset: Hash32::ZERO,
            tsrq_reserve: 1_000,
            asset_reserve: 2_000,
            total_shares: 0,
            max_asset_reserve: u64::MAX,
            max_net_in_bps: DEFAULT_MAX_NET_IN_BPS,
            outflow_bps_per_hour: DEFAULT_OUTFLOW_BPS_PER_HOUR,
            window_start_ms: 0,
            window_tsrq_ref: 0,
            window_asset_ref: 0,
            tsrq_out_in_window: 0,
            asset_out_in_window: 0,
        };
        p.roll_window(5 * HOUR_MS + 1);
        assert_eq!(p.outflow_allowance(), (100, 200));
        p.asset_out_in_window = 150;
        p.asset_reserve = 1_850;
        p.roll_window(5 * HOUR_MS + 999);
        assert_eq!(p.outflow_allowance(), (100, 50), "same hour");
        p.roll_window(6 * HOUR_MS);
        assert_eq!(p.outflow_allowance(), (100, 185), "new hour, from the current reserves");
    }
}
