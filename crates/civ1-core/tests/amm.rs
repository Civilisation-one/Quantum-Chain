use civ1_core::amm::{add_liquidity, initial_liquidity, remove_liquidity, swap_exact_in, AmmError, PoolReserves, SwapDirection, MINIMUM_LIQUIDITY};

#[test]
fn first_deposit_mints_geometric_mean_and_locks_minimum() {
    let q = initial_liquidity(1_000_000, 4_000_000, 1_900_000).unwrap();
    assert_eq!(q.total_shares, 2_000_000);
    assert_eq!(q.locked_shares, MINIMUM_LIQUIDITY);
    assert_eq!(q.provider_shares, 1_999_000);
    assert_eq!(q.provider_shares + q.locked_shares, q.total_shares);
}

#[test]
fn first_deposit_rejects_tiny_or_slippage_bound() {
    assert_eq!(initial_liquidity(1_000, 1_000, 0), Err(AmmError::InitialLiquidityTooSmall));
    assert_eq!(initial_liquidity(1_000_000, 4_000_000, 2_000_000), Err(AmmError::Slippage));
}

#[test]
fn proportional_add_uses_only_needed_counter_asset() {
    let q = add_liquidity(PoolReserves { civ1: 1_000_000, asset: 4_000_000 }, 2_000_000, 100_000, 500_000, 200_000).unwrap();

    assert_eq!(q.civ1_used, 100_000);
    assert_eq!(q.asset_used, 400_000);
    assert_eq!(q.asset_refund, 100_000);
    assert_eq!(q.civ1_refund, 0);
    assert_eq!(q.shares_minted, 200_000);
    assert_eq!(q.new_total_shares, 2_200_000);
    assert_eq!(q.new_reserves, PoolReserves { civ1: 1_100_000, asset: 4_400_000 });
}

#[test]
fn remove_liquidity_returns_pro_rata_assets_and_preserves_locked_floor() {
    let q = remove_liquidity(PoolReserves { civ1: 1_100_000, asset: 4_400_000 }, 2_200_000, 200_000, 100_000, 400_000).unwrap();

    assert_eq!(q.civ1_out, 100_000);
    assert_eq!(q.asset_out, 400_000);
    assert_eq!(q.new_total_shares, 2_000_000);

    assert_eq!(remove_liquidity(PoolReserves { civ1: 10_000, asset: 10_000 }, 2_000, 1_001, 0, 0), Err(AmmError::InvalidShares));
}

#[test]
fn swaps_keep_fee_in_pool_and_constant_product_never_decreases() {
    let before = PoolReserves { civ1: 1_000_000, asset: 1_000_000 };
    let q = swap_exact_in(before, SwapDirection::Civ1ForAsset, 100_000, 0).unwrap();

    assert!(q.amount_out > 0);
    assert!(q.fee_amount > 0);
    assert_eq!(q.new_reserves.civ1, 1_100_000);
    assert_eq!(q.new_reserves.asset, 1_000_000 - q.amount_out);
    assert!(q.new_reserves.product() >= before.product());
}

#[test]
fn both_swap_directions_work_and_round_trip_cannot_create_value() {
    let start = PoolReserves { civ1: 1_000_000, asset: 1_000_000 };
    let first = swap_exact_in(start, SwapDirection::Civ1ForAsset, 100_000, 0).unwrap();
    let second = swap_exact_in(first.new_reserves, SwapDirection::AssetForCiv1, first.amount_out, 0).unwrap();

    assert!(second.amount_out < 100_000);
    assert!(second.new_reserves.product() >= start.product());
}

#[test]
fn min_out_and_min_shares_are_enforced() {
    let reserves = PoolReserves { civ1: 1_000_000, asset: 1_000_000 };
    let quote = swap_exact_in(reserves, SwapDirection::Civ1ForAsset, 10_000, 0).unwrap();
    assert_eq!(swap_exact_in(reserves, SwapDirection::Civ1ForAsset, 10_000, quote.amount_out + 1), Err(AmmError::Slippage));

    assert_eq!(add_liquidity(reserves, 1_000_000, 10_000, 10_000, 10_001), Err(AmmError::Slippage));
}

#[test]
fn zero_dust_and_overflow_cases_fail_closed() {
    let reserves = PoolReserves { civ1: 1_000_000, asset: 1_000_000 };
    assert_eq!(swap_exact_in(reserves, SwapDirection::Civ1ForAsset, 0, 0), Err(AmmError::ZeroAmount));
    assert_eq!(swap_exact_in(reserves, SwapDirection::Civ1ForAsset, 1, 0), Err(AmmError::Dust));

    assert_eq!(swap_exact_in(PoolReserves { civ1: u64::MAX, asset: u64::MAX }, SwapDirection::Civ1ForAsset, 10_000, 0), Err(AmmError::Overflow));
}

#[test]
fn deterministic_sweep_preserves_swap_invariant() {
    for reserve_civ1 in [10_000u64, 1_000_000, 10_000_000_000] {
        for reserve_asset in [20_000u64, 2_000_000, 5_000_000_000] {
            let before = PoolReserves { civ1: reserve_civ1, asset: reserve_asset };
            let mut successes = 0;
            for amount_in in [10u64, 100, 1_000, reserve_civ1 / 10] {
                match swap_exact_in(before, SwapDirection::Civ1ForAsset, amount_in, 0) {
                    Ok(q) => {
                        successes += 1;
                        assert!(q.new_reserves.product() >= before.product());
                        assert!(q.amount_out < reserve_asset);
                    }
                    Err(AmmError::Dust) => {}
                    Err(err) => panic!("unexpected AMM error for deterministic sweep: {err:?}"),
                }
            }
            assert!(successes > 0);
        }
    }
}
