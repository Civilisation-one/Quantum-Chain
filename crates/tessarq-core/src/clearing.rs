//! One clearing price per block for each pool (docs/design/amm-security.md §4, option B).
//!
//! Swaps in a block are orders. At the end of the block, buys and sells of a pool are matched
//! against each other at one uniform price, and only the net imbalance trades against the curve,
//! through `amm::swap_exact_in` (the 0.30% LP fee applies to that net amount only). Every order in
//! the block gets the same price, so transaction order inside a block is worth nothing.
//!
//! Orders are refunded in full, never filled at a worse price, when they would breach their own
//! `min_out`, the per-block price-impact cap, or the pool's hourly outflow allowance. Refunds
//! repeat until every remaining order is satisfied; each round removes at least one order, so it
//! terminates. All rounding favours the pool, and the result is checked against `x · y` before it
//! is returned.

use crate::amm::{swap_exact_in, PoolReserves, SwapDirection, BPS};
use crate::crypto::Address;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub owner: Address,
    pub direction: SwapDirection,
    pub amount_in: u64,
    pub min_out: u64,
}

/// Per-block bounds on a pool's trade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// The net amount the pool absorbs may be at most this share of its reserve on that side.
    /// 247 bps of net input moves a constant-product price by about 5%.
    pub max_net_in_bps: u64,
    /// How much more TSRQ, and asset, the pool may still pay out this hour.
    pub tsrq_out_allowance: u64,
    pub asset_out_allowance: u64,
}

/// What happens to each order, in the order given: `Some(amount_out)` if filled, `None` if refunded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clearing {
    pub outcomes: Vec<Option<u64>>,
    pub new_reserves: PoolReserves,
    /// Net amounts the pool paid out of its reserves (for the hourly outflow allowance).
    pub tsrq_paid_out: u64,
    pub asset_paid_out: u64,
}

/// `a · b` as a 256-bit value (high, low), for comparisons that could overflow `u128`.
fn mul_wide(a: u128, b: u128) -> (u128, u128) {
    const M: u128 = u64::MAX as u128;
    let (a1, a0, b1, b0) = (a >> 64, a & M, b >> 64, b & M);
    // a · b = hi·2¹²⁸ + (m1 + m2)·2⁶⁴ + lo; every partial product fits in u128.
    let (lo, m1, m2, hi) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
    let mid = (lo >> 64) + (m1 & M) + (m2 & M);
    ((hi + (m1 >> 64) + (m2 >> 64) + (mid >> 64)), (lo & M) | ((mid & M) << 64))
}

/// Output of the pool for a net input, 0 when the pool can't (dust, or would empty a side).
fn curve_out(reserves: PoolReserves, direction: SwapDirection, net_in: u64) -> u64 {
    swap_exact_in(reserves, direction, net_in, 0).map_or(0, |q| q.amount_out)
}

/// The result of one clearing round over the given active orders, before any bound is checked.
struct Round {
    /// Per active order: amount out.
    outs: Vec<u64>,
    new_reserves: PoolReserves,
    tsrq_paid_out: u64,
    asset_paid_out: u64,
    /// Net amount the pool absorbed, and on which side.
    net_in: u64,
    net_direction: SwapDirection,
}

fn round(reserves: PoolReserves, orders: &[&Order]) -> Round {
    let sum = |d: SwapDirection| orders.iter().filter(|o| o.direction == d).map(|o| o.amount_in as u128).sum::<u128>();
    let (a, b) = (sum(SwapDirection::TsrqForAsset), sum(SwapDirection::AssetForTsrq));
    // The dominant side is the one worth more at the pool price after the fee:
    // TSRQ dominates iff a · y · (1 − fee) > b · x.
    let tsrq_side = mul_wide(a * (BPS - crate::amm::SWAP_FEE_BPS) as u128, reserves.asset as u128) > mul_wide(b * BPS as u128, reserves.tsrq as u128);
    let (dir, x_total, y_total) = if tsrq_side { (SwapDirection::TsrqForAsset, a, b) } else { (SwapDirection::AssetForTsrq, b, a) };
    // Each side sums amounts already debited from balances, so it's bounded by a u64 supply.
    let (x_total, y_total) = (u64::try_from(x_total).expect("bounded by supply"), u64::try_from(y_total).expect("bounded by supply"));
    let (x, y) = match dir {
        SwapDirection::TsrqForAsset => (reserves.tsrq as u128, reserves.asset as u128),
        SwapDirection::AssetForTsrq => (reserves.asset as u128, reserves.tsrq as u128),
    };

    // Net input d: all of the dominant side if nothing opposes it. Otherwise the largest d at which
    // the curve's price for d still pays the opposing side at least the same rate:
    //     out(d) · (X − d) ≥ Y · d,   with out(d) = y · φd / (x + φd),  φ = (BPS − fee) / BPS,
    // which simplifies to (BPS − fee) · y · (X − d) ≥ Y · (x · BPS + (BPS − fee) · d). Written this
    // way (without the floor inside `swap_exact_in`) it's strictly decreasing in d, so binary search
    // is exact at every size, including assets whose base units differ in value by orders of
    // magnitude (TSRQ has 9 decimals, USDC 6).
    let phi = (BPS - crate::amm::SWAP_FEE_BPS) as u128;
    let net_in = if y_total == 0 {
        x_total
    } else {
        let ok = |d: u64| mul_wide(phi * y, (x_total - d) as u128) >= mul_wide(y_total as u128, x * BPS as u128 + phi * d as u128);
        let (mut lo, mut hi) = (0u64, x_total);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if ok(mid) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    };
    let pool_out = if net_in == 0 { 0 } else { curve_out(reserves, dir, net_in) };

    // What each side receives in total. The opposing (Y) side receives the X side's input less
    // what the pool absorbed; the X side receives at the same price, never more than the Y side's
    // input plus what the pool paid out.
    let (x_payout, y_payout) = if y_total == 0 {
        (pool_out as u128, 0u128)
    } else {
        let y_payout = (x_total - net_in) as u128;
        let x_payout = if y_payout == 0 { 0 } else { (x_total as u128 * y_total as u128 / y_payout).min(y_total as u128 + pool_out as u128) };
        (x_payout, y_payout)
    };
    let (x_sum, y_sum) = (x_total as u128, y_total as u128);
    let outs: Vec<u64> = orders
        .iter()
        .map(|o| match (o.direction == dir, x_sum, y_sum) {
            (true, s, _) if s > 0 => (o.amount_in as u128 * x_payout / s) as u64,
            (false, _, s) if s > 0 => (o.amount_in as u128 * y_payout / s) as u64,
            _ => 0,
        })
        .collect();

    // Reserves: the pool keeps every input and pays every output; rounding dust stays in it.
    let paid = |d: SwapDirection| orders.iter().zip(&outs).filter(|(o, _)| o.direction != d).map(|(_, out)| *out as u128).sum::<u128>();
    let tsrq_paid = paid(SwapDirection::TsrqForAsset); // TSRQ paid to asset sellers
    let asset_paid = paid(SwapDirection::AssetForTsrq); // asset paid to TSRQ sellers
    let new_tsrq = reserves.tsrq as u128 + a - tsrq_paid;
    let new_asset = reserves.asset as u128 + b - asset_paid;
    Round {
        outs,
        new_reserves: PoolReserves { tsrq: new_tsrq as u64, asset: new_asset as u64 },
        tsrq_paid_out: tsrq_paid.saturating_sub(a) as u64,
        asset_paid_out: asset_paid.saturating_sub(b) as u64,
        net_in,
        net_direction: dir,
    }
}

/// Clear one pool's orders for a block.
pub fn clear(reserves: PoolReserves, orders: &[Order], bounds: Bounds) -> Clearing {
    let mut active: Vec<bool> = orders.iter().map(|o| o.amount_in > 0).collect();
    loop {
        let idx: Vec<usize> = (0..orders.len()).filter(|&i| active[i]).collect();
        if idx.is_empty() {
            return Clearing { outcomes: vec![None; orders.len()], new_reserves: reserves, tsrq_paid_out: 0, asset_paid_out: 0 };
        }
        let refs: Vec<&Order> = idx.iter().map(|&i| &orders[i]).collect();
        let r = round(reserves, &refs);

        // 1. Every order must get at least its min_out (and something at all).
        let unmet: Vec<usize> = idx.iter().zip(&r.outs).filter(|(&i, &out)| out == 0 || out < orders[i].min_out).map(|(&i, _)| i).collect();
        if !unmet.is_empty() {
            unmet.iter().for_each(|&i| active[i] = false);
            continue;
        }
        // 2. Price impact and hourly outflow: refund the largest order on the dominant side.
        let reserve_in = match r.net_direction {
            SwapDirection::TsrqForAsset => reserves.tsrq,
            SwapDirection::AssetForTsrq => reserves.asset,
        };
        let too_big = r.net_in as u128 * BPS as u128 > reserve_in as u128 * bounds.max_net_in_bps as u128
            || r.tsrq_paid_out > bounds.tsrq_out_allowance
            || r.asset_paid_out > bounds.asset_out_allowance;
        if too_big {
            let largest = idx.iter().copied().filter(|&i| orders[i].direction == r.net_direction).max_by_key(|&i| (orders[i].amount_in, i));
            match largest {
                Some(i) => active[i] = false,
                None => idx.iter().for_each(|&i| active[i] = false),
            }
            continue;
        }
        // 3. Defence in depth: the pool's x · y never decreases.
        assert!(
            mul_wide(r.new_reserves.tsrq as u128, r.new_reserves.asset as u128) >= mul_wide(reserves.tsrq as u128, reserves.asset as u128),
            "clearing would decrease the constant product"
        );
        let mut outcomes = vec![None; orders.len()];
        for (&i, &out) in idx.iter().zip(&r.outs) {
            outcomes[i] = Some(out);
        }
        return Clearing { outcomes, new_reserves: r.new_reserves, tsrq_paid_out: r.tsrq_paid_out, asset_paid_out: r.asset_paid_out };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Hash32;
    use SwapDirection::*;

    const OPEN: Bounds = Bounds { max_net_in_bps: BPS, tsrq_out_allowance: u64::MAX, asset_out_allowance: u64::MAX };

    fn order(direction: SwapDirection, amount_in: u64, min_out: u64) -> Order {
        Order { owner: Hash32([amount_in as u8; 32]), direction, amount_in, min_out }
    }

    #[test]
    fn mul_wide_matches_u128_where_it_fits_and_orders_large_products() {
        for (a, b) in [(0u128, 5u128), (7, 9), (u64::MAX as u128, u64::MAX as u128), (1 << 100, 3)] {
            assert_eq!(mul_wide(a, b), (0, a * b));
        }
        assert_eq!(mul_wide(u128::MAX, 2), (1, u128::MAX - 1));
        assert_eq!(mul_wide(1 << 127, 1 << 127), (1 << 126, 0));
        assert!(mul_wide(u128::MAX, u128::MAX) > mul_wide(u128::MAX, u128::MAX - 1));
    }

    #[test]
    fn a_lone_order_is_an_ordinary_swap() {
        let pool = PoolReserves { tsrq: 1_000_000_000, asset: 2_000_000_000 };
        let c = clear(pool, &[order(TsrqForAsset, 1_000_000, 0)], OPEN);
        let q = swap_exact_in(pool, TsrqForAsset, 1_000_000, 0).unwrap();
        assert_eq!(c.outcomes, vec![Some(q.amount_out)]);
        assert_eq!(c.new_reserves, q.new_reserves);
    }

    #[test]
    fn opposite_orders_match_at_one_price_and_only_the_net_touches_the_pool() {
        let pool = PoolReserves { tsrq: 1_000_000_000, asset: 1_000_000_000 };
        // 100 TSRQ-units in, 60 asset-units in, at a 1:1 pool.
        let c = clear(pool, &[order(TsrqForAsset, 100_000, 0), order(AssetForTsrq, 60_000, 0)], OPEN);
        let (buy, sell) = (c.outcomes[0].unwrap(), c.outcomes[1].unwrap());
        // Same price both ways: the buyer's asset per TSRQ equals the seller's asset per TSRQ.
        let buyer_rate = buy as f64 / 100_000.0;
        let seller_rate = 60_000.0 / sell as f64;
        assert!((buyer_rate - seller_rate).abs() < 1e-4, "{buyer_rate} vs {seller_rate}");
        // Only ~40k net went through the curve, so the price is far better than two separate swaps.
        assert!(buy > 99_000 && sell > 59_000, "buy {buy}, sell {sell}");
        assert!(c.new_reserves.tsrq as u128 * c.new_reserves.asset as u128 >= pool.product());
    }

    #[test]
    fn order_within_a_block_doesnt_matter() {
        let pool = PoolReserves { tsrq: 5_000_000_000, asset: 3_000_000_000 };
        let orders =
            [order(TsrqForAsset, 7_000_000, 0), order(AssetForTsrq, 2_000_000, 0), order(TsrqForAsset, 1_000_000, 0), order(AssetForTsrq, 9_000_000, 0)];
        let c = clear(pool, &orders, OPEN);
        let mut rev = orders;
        rev.reverse();
        let r = clear(pool, &rev, OPEN);
        let mut back = r.outcomes.clone();
        back.reverse();
        assert_eq!(c.outcomes, back);
        assert_eq!(c.new_reserves, r.new_reserves);
    }

    #[test]
    fn min_out_is_a_hard_limit_and_refunds_in_full() {
        let pool = PoolReserves { tsrq: 1_000_000_000, asset: 1_000_000_000 };
        let fair = swap_exact_in(pool, TsrqForAsset, 1_000_000, 0).unwrap().amount_out;
        let c = clear(pool, &[order(TsrqForAsset, 1_000_000, fair + 1), order(TsrqForAsset, 1_000_000, 0)], OPEN);
        assert_eq!(c.outcomes[0], None, "refunded, not filled at a worse price");
        assert_eq!(c.outcomes[1], Some(fair));
    }

    #[test]
    fn price_impact_cap_refunds_the_largest_order() {
        let pool = PoolReserves { tsrq: 1_000_000_000, asset: 1_000_000_000 };
        let bounds = Bounds { max_net_in_bps: 247, ..OPEN };
        // 2.47% of the TSRQ reserve is the most the pool may absorb in one block.
        let c = clear(pool, &[order(TsrqForAsset, 30_000_000, 0), order(TsrqForAsset, 10_000_000, 0)], bounds);
        assert_eq!(c.outcomes[0], None);
        assert!(c.outcomes[1].is_some());
    }

    #[test]
    fn hourly_outflow_allowance_is_respected() {
        let pool = PoolReserves { tsrq: 1_000_000_000, asset: 1_000_000_000 };
        let bounds = Bounds { asset_out_allowance: 5_000_000, ..OPEN };
        let c = clear(pool, &[order(TsrqForAsset, 4_000_000, 0), order(TsrqForAsset, 3_000_000, 0)], bounds);
        assert_eq!(c.outcomes[0], None, "the pair would pay out ~7M; the larger order is refunded");
        assert!(c.asset_paid_out <= 5_000_000 && c.outcomes[1].is_some());
    }

    /// Randomised: value is conserved, the pool never pays out more than it takes in at the curve,
    /// x · y never falls, and each filled order meets its min_out.
    #[test]
    fn randomised_clearing_conserves_value_and_never_hurts_the_pool() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..3_000 {
            let pool = PoolReserves { tsrq: 1_000 + next(1 << 50), asset: 1_000 + next(1 << 50) };
            let n = 1 + next(8) as usize;
            let orders: Vec<Order> = (0..n)
                .map(|_| {
                    let dir = if next(2) == 0 { TsrqForAsset } else { AssetForTsrq };
                    let side = if dir == TsrqForAsset { pool.tsrq } else { pool.asset };
                    order(dir, 1 + next(side / 20 + 1), next(4) * next(side / 40 + 1))
                })
                .collect();
            let bounds = Bounds { max_net_in_bps: [247, BPS][next(2) as usize], tsrq_out_allowance: next(pool.tsrq), asset_out_allowance: next(pool.asset) };
            let c = clear(pool, &orders, bounds);

            let (mut tsrq_in, mut asset_in, mut tsrq_out, mut asset_out) = (0u128, 0u128, 0u128, 0u128);
            for (o, out) in orders.iter().zip(&c.outcomes) {
                if let Some(out) = out {
                    assert!(*out > 0 && *out >= o.min_out);
                    match o.direction {
                        TsrqForAsset => (tsrq_in += o.amount_in as u128, asset_out += *out as u128),
                        AssetForTsrq => (asset_in += o.amount_in as u128, tsrq_out += *out as u128),
                    };
                }
            }
            assert_eq!(c.new_reserves.tsrq as u128, pool.tsrq as u128 + tsrq_in - tsrq_out, "TSRQ conserved");
            assert_eq!(c.new_reserves.asset as u128, pool.asset as u128 + asset_in - asset_out, "asset conserved");
            assert!(mul_wide(c.new_reserves.tsrq as u128, c.new_reserves.asset as u128) >= mul_wide(pool.tsrq as u128, pool.asset as u128));
            assert!(c.tsrq_paid_out <= bounds.tsrq_out_allowance && c.asset_paid_out <= bounds.asset_out_allowance);
        }
    }
}
