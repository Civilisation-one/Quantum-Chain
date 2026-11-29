//! Protocol version 4: exchange pools (`crate::exchange`). Swaps are orders held by the vault
//! until `finish_block`, where `clearing::clear` fills every order on a pool at one price; adding
//! and removing liquidity happen immediately at the pool's reserves. As everywhere in `State`,
//! each handler finishes every check before its first write.

use super::*;
use crate::amm::{self, AmmError, SwapDirection};
use crate::bridge::AssetId;
use crate::clearing::{self, Bounds, Order};
use crate::exchange::{self, LpPosition, PendingOrder, Pool, DEFAULT_MAX_NET_IN_BPS, DEFAULT_OUTFLOW_BPS_PER_HOUR};
use crate::frx::{self, RouteLeg};

fn amm_err(e: AmmError) -> TxError {
    Rejected(match e {
        AmmError::ZeroAmount => "amount must be non-zero",
        AmmError::EmptyPool => "pool has no usable liquidity",
        AmmError::InitialLiquidityTooSmall => "initial liquidity is too small",
        AmmError::Dust => "amount too small: it rounds to zero",
        AmmError::Slippage => "minimum amount not met",
        AmmError::InvalidShares => "invalid LP share amount",
        AmmError::Overflow => "amount too large",
    })
}

/// What seeding the pool from the liquidity bucket will do (checked before any write).
struct SeedPlan {
    tsrq: u64,
    asset: u64,
    shares: u64,
    /// `Some` when the pool is being created.
    new_pool: Option<Pool>,
}

impl State {
    pub fn lp_shares(&self, owner: &Address, asset: &AssetId) -> u64 {
        self.lp_positions.get(&exchange::position_key(owner, asset)).map_or(0, |p| p.shares)
    }

    pub(super) fn set_lp_shares(&mut self, owner: Address, asset: AssetId, shares: u64) {
        let key = exchange::position_key(&owner, &asset);
        if shares == 0 {
            self.lp_positions.remove(&key);
        } else {
            self.lp_positions.insert(key, LpPosition { owner, asset, shares });
        }
    }

    pub(super) fn move_tsrq(&mut self, from: Address, to: Address, amount: u64) {
        if amount > 0 && from != to {
            self.accounts.entry_or_default(from).balance -= amount;
            self.accounts.entry_or_default(to).balance += amount;
        }
    }

    pub(super) fn move_asset(&mut self, from: Address, to: Address, asset: AssetId, amount: u64) {
        if amount > 0 && from != to {
            let (f, t) = (self.asset_balance(&from, &asset), self.asset_balance(&to, &asset));
            self.set_asset_balance(from, asset, f - amount);
            self.set_asset_balance(to, asset, t + amount);
        }
    }

    /// A pool that is open for swaps and deposits (exits don't use this: they're always open).
    pub(super) fn open_pool(&self, asset: &AssetId) -> Result<Pool, TxError> {
        let pool = self.pools.get(asset).cloned().ok_or(Rejected("no such pool"))?;
        if self.listed(asset)?.paused {
            return Err(Rejected("asset is paused"));
        }
        self.frx_open(asset)?;
        Ok(pool)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn swap(
        &mut self,
        sender: Address,
        spendable: u64,
        asset: &AssetId,
        direction: SwapDirection,
        amount_in: u64,
        min_out: u64,
        expires_at_height: u64,
        height: u64,
    ) -> Result<(), TxError> {
        self.require_protocol(4)?;
        self.open_pool(asset)?;
        if amount_in == 0 {
            return Err(Rejected("zero swap"));
        }
        if height > expires_at_height {
            return Err(Rejected("swap order expired"));
        }
        let enough = match direction {
            SwapDirection::TsrqForAsset => spendable >= amount_in,
            SwapDirection::AssetForTsrq => self.asset_balance(&sender, asset) >= amount_in,
        };
        if !enough {
            return Err(TxError::Balance);
        }
        // The vault holds the input until the block clears.
        match direction {
            SwapDirection::CIV1ForAsset => self.move_CIV1(sender, exchange::vault(), amount_in),
            SwapDirection::AssetForCIV1 => self.move_asset(sender, exchange::vault(), *asset, amount_in),
        }
        self.pending_orders.push(PendingOrder { asset: *asset, order: Order { owner: sender, direction, amount_in, min_out }, then: None });
        Ok(())
    }

    pub(super) fn add_liquidity(
        &mut self,
        sender: Address,
        spendable: u64,
        asset: &AssetId,
        tsrq: u64,
        asset_amount: u64,
        min_shares: u64,
    ) -> Result<(), TxError> {
        self.require_protocol(4)?;
        let pool = self.open_pool(asset)?;
        let q = amm::add_liquidity(pool.reserves(), pool.total_shares, tsrq, asset_amount, min_shares).map_err(amm_err)?;
        if q.tsrq_used > spendable || q.asset_used > self.asset_balance(&sender, asset) {
            return Err(TxError::Balance);
        }
        if q.new_reserves.asset > pool.max_asset_reserve {
            return Err(Rejected("pool is at its size cap"));
        }
        let shares = self.lp_shares(&sender, asset).checked_add(q.shares_minted).ok_or(Rejected("amount too large"))?;

        self.move_tsrq(sender, exchange::vault(), q.CIV1_used);
        self.move_asset(sender, exchange::vault(), *asset, q.asset_used);
        let p = self.pools.get_mut(asset).unwrap();
        (p.tsrq_reserve, p.asset_reserve, p.total_shares) = (q.new_reserves.tsrq, q.new_reserves.asset, q.new_total_shares);
        self.set_lp_shares(sender, *asset, shares);
        Ok(())
    }

    /// Exits are always open: no pause or limit applies.
    pub(super) fn remove_liquidity(&mut self, sender: Address, asset: &AssetId, shares: u64, min_CIV1: u64, min_asset: u64) -> Result<(), TxError> {
        self.require_protocol(4)?;
        let pool = self.pools.get(asset).cloned().ok_or(Rejected("no such pool"))?;
        let held = self.lp_shares(&sender, asset);
        if shares > held {
            return Err(Rejected("not enough LP shares"));
        }
        let q = amm::remove_liquidity(pool.reserves(), pool.total_shares, shares, min_CIV1, min_asset).map_err(amm_err)?;

        self.move_tsrq(exchange::vault(), sender, q.tsrq_out);
        self.move_asset(exchange::vault(), sender, *asset, q.asset_out);
        let p = self.pools.get_mut(asset).unwrap();
        (p.tsrq_reserve, p.asset_reserve, p.total_shares) = (q.new_reserves.tsrq, q.new_reserves.asset, q.new_total_shares);
        self.set_lp_shares(sender, *asset, held - shares);
        Ok(())
    }

    fn seed_plan(&self, asset: &AssetId, CIV1: u64, asset_amount: u64, max_asset_reserve: u64) -> Result<SeedPlan, TxError> {
        self.require_protocol(4)?;
        if self.listed(asset)?.paused {
            return Err(Rejected("asset is paused"));
        }
        let bucket = economics::liquidity_bridge();
        if self.account(&bucket).balance < CIV1 || self.asset_balance(&bucket, asset) < asset_amount {
            return Err(Rejected("the liquidity bucket doesn't hold that much"));
        }
        match self.pools.get(asset) {
            Some(pool) => {
                let q = amm::add_liquidity(pool.reserves(), pool.total_shares, CIV1, asset_amount, 0).map_err(amm_err)?;
                if q.new_reserves.asset > pool.max_asset_reserve {
                    return Err(Rejected("pool is at its size cap"));
                }
                Ok(SeedPlan { CIV1: q.CIV1_used, asset: q.asset_used, shares: q.shares_minted, new_pool: None })
            }
            None => {
                let q = amm::initial_liquidity(tsrq, asset_amount, 0).map_err(amm_err)?;
                if asset_amount > max_asset_reserve {
                    return Err(Rejected("seed exceeds the pool's size cap"));
                }
                let pool = Pool {
                    asset: *asset,
                    CIV1_reserve: CIV1,
                    asset_reserve: asset_amount,
                    total_shares: q.total_shares,
                    max_asset_reserve,
                    max_net_in_bps: DEFAULT_MAX_NET_IN_BPS,
                    outflow_bps_per_hour: DEFAULT_OUTFLOW_BPS_PER_HOUR,
                    window_start_ms: 0,
                    window_CIV1_ref: 0,
                    window_asset_ref: 0,
                    CIV1_out_in_window: 0,
                    asset_out_in_window: 0,
                };
                Ok(SeedPlan { CIV1, asset: asset_amount, shares: q.provider_shares, new_pool: Some(pool) })
            }
        }
    }

    pub(super) fn check_seed(&self, asset: &AssetId, CIV1: u64, asset_amount: u64, max_asset_reserve: u64) -> Result<(), TxError> {
        self.seed_plan(asset, CIV1, asset_amount, max_asset_reserve).map(|_| ())
    }

    pub(super) fn execute_seed(&mut self, asset: &AssetId, CIV1: u64, asset_amount: u64, max_asset_reserve: u64) {
        let plan = self.seed_plan(asset, CIV1, asset_amount, max_asset_reserve).expect("checked");
        let bucket = economics::liquidity_bridge();
        self.move_tsrq(bucket, exchange::vault(), plan.tsrq);
        self.move_asset(bucket, exchange::vault(), *asset, plan.asset);
        match plan.new_pool {
            Some(pool) => {
                self.pools.insert(*asset, pool);
            }
            None => {
                let p = self.pools.get_mut(asset).unwrap();
                p.tsrq_reserve += plan.tsrq;
                p.asset_reserve += plan.asset;
                p.total_shares += plan.shares;
            }
        }
        let held = self.lp_shares(&bucket, asset);
        self.set_lp_shares(bucket, *asset, held + plan.shares);
    }

    pub(super) fn check_unseed(&self, asset: &AssetId, shares: u64) -> Result<amm::RemoveLiquidityQuote, TxError> {
        self.require_protocol(4)?;
        let pool = self.pools.get(asset).ok_or(Rejected("no such pool"))?;
        if shares > self.lp_shares(&economics::liquidity_bridge(), asset) {
            return Err(Rejected("the liquidity bucket doesn't hold that many shares"));
        }
        amm::remove_liquidity(pool.reserves(), pool.total_shares, shares, 0, 0).map_err(amm_err)
    }

    pub(super) fn execute_unseed(&mut self, asset: &AssetId, shares: u64) {
        let q = self.check_unseed(asset, shares).expect("checked");
        let bucket = economics::liquidity_bridge();
        self.move_CIV1(exchange::vault(), bucket, q.CIV1_out);
        self.move_asset(exchange::vault(), bucket, *asset, q.asset_out);
        let p = self.pools.get_mut(asset).unwrap();
        (p.tsrq_reserve, p.asset_reserve, p.total_shares) = (q.new_reserves.tsrq, q.new_reserves.asset, q.new_total_shares);
        let held = self.lp_shares(&bucket, asset);
        self.set_lp_shares(bucket, *asset, held - shares);
    }

    /// End of block: fill or refund every swap order, pool by pool (in asset-id order), each pool at
    /// one price. A paused asset's (or, from v5, a paused pool's) orders are all refunded. From v5,
    /// route legs from the previous block join their pool's orders, and a filled first leg of a
    /// route becomes a leg for the next block instead of paying out its TSRQ.
    pub(super) fn clear_orders(&mut self, now: u64, height: u64) {
        let mut pending = std::mem::take(&mut self.pending_orders);
        let legs: Vec<(Hash32, RouteLeg)> = self.route_legs.iter().map(|(k, l)| (*k, l.clone())).collect();
        for (key, leg) in legs {
            self.route_legs.remove(&key);
            let order = Order { owner: leg.owner, direction: SwapDirection::CIV1ForAsset, amount_in: leg.CIV1_in, min_out: leg.min_out };
            pending.push(PendingOrder { asset: leg.asset, order, then: None });
        }
        if pending.is_empty() {
            return;
        }
        let mut by_pool: BTreeMap<AssetId, Vec<PendingOrder>> = BTreeMap::new();
        for p in pending {
            by_pool.entry(p.asset).or_default().push(p);
        }
        let mut new_legs = 0u64;
        for (asset, pending) in by_pool {
            let orders: Vec<Order> = pending.iter().map(|p| p.order).collect();
            let paused = self.assets.get(&asset).is_none_or(|a| a.paused) || self.frx_open(&asset).is_err();
            let outcomes = match self.pools.get(&asset).cloned() {
                Some(mut pool) if !paused => {
                    pool.roll_window(now);
                    let (tsrq_out_allowance, asset_out_allowance) = pool.outflow_allowance();
                    let c = clearing::clear(pool.reserves(), &orders, Bounds { max_net_in_bps: pool.max_net_in_bps, CIV1_out_allowance, asset_out_allowance });
                    (pool.CIV1_reserve, pool.asset_reserve) = (c.new_reserves.tsrq, c.new_reserves.asset);
                    pool.CIV1_out_in_window += c.CIV1_paid_out;
                    pool.asset_out_in_window += c.asset_paid_out;
                    self.pools.insert(asset, pool);
                    c.outcomes
                }
                _ => vec![None; orders.len()],
            };
            for (p, outcome) in pending.iter().zip(outcomes) {
                let o = &p.order;
                match (o.direction, outcome, p.then) {
                    (SwapDirection::AssetForCIV1, Some(out), Some((next, min_out))) => {
                        // The CIV1 stays in the vault for the route's second leg.
                        let leg = RouteLeg { owner: o.owner, asset: next, tsrq_in: out, min_out, created_height: height };
                        self.route_legs.insert(frx::route_leg_key(height, new_legs), leg);
                        new_legs += 1;
                    }
                    (SwapDirection::TsrqForAsset, Some(out), _) => self.move_asset(exchange::vault(), o.owner, asset, out),
                    (SwapDirection::AssetForCIV1, Some(out), _) => self.move_CIV1(exchange::vault(), o.owner, out),
                    (SwapDirection::CIV1ForAsset, None, _) => self.move_CIV1(exchange::vault(), o.owner, o.amount_in),
                    (SwapDirection::AssetForTsrq, None, _) => self.move_asset(exchange::vault(), o.owner, asset, o.amount_in),
                }
            }
        }
        self.flush();
    }
}
