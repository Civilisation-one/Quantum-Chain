//! Deterministic constant-product AMM arithmetic for protocol v4.
//!
//! This module deliberately contains no state transitions yet. Protocol v3's multi-asset ledger
//! must land before pools can be wired into `State`. Keeping the arithmetic pure lets us test the
//! LP-share and swap invariants without pretending a live exchange already exists.

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const BPS: u64 = 10_000;
/// 0.30% swap fee, retained in the pool for LPs.
pub const SWAP_FEE_BPS: u64 = 30;
/// Locked forever on the first deposit to prevent empty-pool share-inflation attacks.
pub const MINIMUM_LIQUIDITY: u64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct PoolReserves {
    pub tsrq: u64,
    pub asset: u64,
}

impl PoolReserves {
    pub fn product(self) -> u128 {
        self.tsrq as u128 * self.asset as u128
    }

    pub fn is_empty(self) -> bool {
        self.tsrq == 0 || self.asset == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwapDirection {
    TsrqForAsset,
    AssetForTsrq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InitialLiquidity {
    pub provider_shares: u64,
    pub locked_shares: u64,
    pub total_shares: u64,
    pub reserves: PoolReserves,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddLiquidityQuote {
    pub tsrq_used: u64,
    pub asset_used: u64,
    pub tsrq_refund: u64,
    pub asset_refund: u64,
    pub shares_minted: u64,
    pub new_total_shares: u64,
    pub new_reserves: PoolReserves,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemoveLiquidityQuote {
    pub tsrq_out: u64,
    pub asset_out: u64,
    pub new_total_shares: u64,
    pub new_reserves: PoolReserves,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwapQuote {
    pub amount_in: u64,
    /// Input amount used by the pricing curve after the 0.30% fee and pool-favouring rounding.
    pub effective_amount_in: u64,
    /// Difference between `amount_in` and `effective_amount_in`; remains in the pool.
    pub fee_amount: u64,
    pub amount_out: u64,
    pub new_reserves: PoolReserves,
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum AmmError {
    #[error("amount must be non-zero")]
    ZeroAmount,
    #[error("pool has no usable liquidity")]
    EmptyPool,
    #[error("initial liquidity is too small to lock the minimum LP shares")]
    InitialLiquidityTooSmall,
    #[error("operation rounds to zero")]
    Dust,
    #[error("minimum output or LP-share bound not met")]
    Slippage,
    #[error("invalid LP-share amount")]
    InvalidShares,
    #[error("arithmetic overflow")]
    Overflow,
}

fn to_u64(value: u128) -> Result<u64, AmmError> {
    u64::try_from(value).map_err(|_| AmmError::Overflow)
}

/// Integer floor square root without floating point and without multiplication overflow.
fn integer_sqrt(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut low = 1u128;
    let mut high = n.min(u64::MAX as u128);
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        if mid <= n / mid {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
}

/// Quote the first deposit into a new pool.
///
/// Total shares are `floor(sqrt(tsrq * asset))`. The first `MINIMUM_LIQUIDITY` shares are
/// permanently locked; only the remainder belongs to the provider.
pub fn initial_liquidity(tsrq: u64, asset: u64, min_provider_shares: u64) -> Result<InitialLiquidity, AmmError> {
    if tsrq == 0 || asset == 0 {
        return Err(AmmError::ZeroAmount);
    }
    let root = integer_sqrt(tsrq as u128 * asset as u128);
    if root <= MINIMUM_LIQUIDITY as u128 {
        return Err(AmmError::InitialLiquidityTooSmall);
    }

    let total_shares = to_u64(root)?;
    let provider_shares = total_shares - MINIMUM_LIQUIDITY;
    if provider_shares < min_provider_shares {
        return Err(AmmError::Slippage);
    }

    Ok(InitialLiquidity {
        provider_shares,
        locked_shares: MINIMUM_LIQUIDITY,
        total_shares,
        reserves: PoolReserves { tsrq, asset },
    })
}

/// Quote a proportional deposit into an existing pool.
///
/// The quote consumes at most the desired amounts and returns the excess instead of silently
/// donating it to existing LPs. LP shares are rounded down, always in the pool's favour.
pub fn add_liquidity(
    reserves: PoolReserves,
    total_shares: u64,
    tsrq_desired: u64,
    asset_desired: u64,
    min_shares: u64,
) -> Result<AddLiquidityQuote, AmmError> {
    if reserves.is_empty() || total_shares <= MINIMUM_LIQUIDITY {
        return Err(AmmError::EmptyPool);
    }
    if tsrq_desired == 0 || asset_desired == 0 {
        return Err(AmmError::ZeroAmount);
    }

    let asset_optimal = tsrq_desired as u128 * reserves.asset as u128 / reserves.tsrq as u128;
    let (tsrq_used, asset_used) = if asset_optimal > 0 && asset_optimal <= asset_desired as u128 {
        (tsrq_desired, to_u64(asset_optimal)?)
    } else {
        let tsrq_optimal = asset_desired as u128 * reserves.tsrq as u128 / reserves.asset as u128;
        if tsrq_optimal == 0 || tsrq_optimal > tsrq_desired as u128 {
            return Err(AmmError::Dust);
        }
        (to_u64(tsrq_optimal)?, asset_desired)
    };

    let by_tsrq = tsrq_used as u128 * total_shares as u128 / reserves.tsrq as u128;
    let by_asset = asset_used as u128 * total_shares as u128 / reserves.asset as u128;
    let shares_minted = to_u64(by_tsrq.min(by_asset))?;
    if shares_minted == 0 {
        return Err(AmmError::Dust);
    }
    if shares_minted < min_shares {
        return Err(AmmError::Slippage);
    }

    let new_total_shares = total_shares.checked_add(shares_minted).ok_or(AmmError::Overflow)?;
    let new_reserves = PoolReserves {
        tsrq: reserves.tsrq.checked_add(tsrq_used).ok_or(AmmError::Overflow)?,
        asset: reserves.asset.checked_add(asset_used).ok_or(AmmError::Overflow)?,
    };

    Ok(AddLiquidityQuote {
        tsrq_used,
        asset_used,
        tsrq_refund: tsrq_desired - tsrq_used,
        asset_refund: asset_desired - asset_used,
        shares_minted,
        new_total_shares,
        new_reserves,
    })
}

/// Quote burning LP shares for the corresponding fraction of both reserves.
///
/// The permanently locked minimum shares can never be removed through this function.
pub fn remove_liquidity(
    reserves: PoolReserves,
    total_shares: u64,
    shares: u64,
    min_tsrq: u64,
    min_asset: u64,
) -> Result<RemoveLiquidityQuote, AmmError> {
    if reserves.is_empty() || total_shares <= MINIMUM_LIQUIDITY {
        return Err(AmmError::EmptyPool);
    }
    if shares == 0 {
        return Err(AmmError::ZeroAmount);
    }
    if shares > total_shares || total_shares - shares < MINIMUM_LIQUIDITY {
        return Err(AmmError::InvalidShares);
    }

    let tsrq_out = to_u64(reserves.tsrq as u128 * shares as u128 / total_shares as u128)?;
    let asset_out = to_u64(reserves.asset as u128 * shares as u128 / total_shares as u128)?;
    if tsrq_out == 0 || asset_out == 0 {
        return Err(AmmError::Dust);
    }
    if tsrq_out < min_tsrq || asset_out < min_asset {
        return Err(AmmError::Slippage);
    }

    Ok(RemoveLiquidityQuote {
        tsrq_out,
        asset_out,
        new_total_shares: total_shares - shares,
        new_reserves: PoolReserves {
            tsrq: reserves.tsrq - tsrq_out,
            asset: reserves.asset - asset_out,
        },
    })
}

/// Quote an exact-input swap with the protocol's 0.30% LP fee.
///
/// Pricing uses the input amount after the fee, rounded down. The full input is added to reserves,
/// so the fee remains in the pool and the constant product cannot decrease.
pub fn swap_exact_in(
    reserves: PoolReserves,
    direction: SwapDirection,
    amount_in: u64,
    min_out: u64,
) -> Result<SwapQuote, AmmError> {
    if reserves.is_empty() {
        return Err(AmmError::EmptyPool);
    }
    if amount_in == 0 {
        return Err(AmmError::ZeroAmount);
    }

    let effective = amount_in as u128 * (BPS - SWAP_FEE_BPS) as u128 / BPS as u128;
    if effective == 0 {
        return Err(AmmError::Dust);
    }

    let (reserve_in, reserve_out) = match direction {
        SwapDirection::TsrqForAsset => (reserves.tsrq, reserves.asset),
        SwapDirection::AssetForTsrq => (reserves.asset, reserves.tsrq),
    };

    let numerator = reserve_out as u128 * effective;
    let denominator = reserve_in as u128 + effective;
    let amount_out = to_u64(numerator / denominator)?;
    if amount_out == 0 || amount_out >= reserve_out {
        return Err(AmmError::Dust);
    }
    if amount_out < min_out {
        return Err(AmmError::Slippage);
    }

    let new_reserves = match direction {
        SwapDirection::TsrqForAsset => PoolReserves {
            tsrq: reserves.tsrq.checked_add(amount_in).ok_or(AmmError::Overflow)?,
            asset: reserves.asset - amount_out,
        },
        SwapDirection::AssetForTsrq => PoolReserves {
            tsrq: reserves.tsrq - amount_out,
            asset: reserves.asset.checked_add(amount_in).ok_or(AmmError::Overflow)?,
        },
    };

    let effective_amount_in = to_u64(effective)?;
    Ok(SwapQuote {
        amount_in,
        effective_amount_in,
        fee_amount: amount_in - effective_amount_in,
        amount_out,
        new_reserves,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_sqrt_is_floor_and_handles_u128_range() {
        assert_eq!(integer_sqrt(0), 0);
        assert_eq!(integer_sqrt(1), 1);
        assert_eq!(integer_sqrt(15), 3);
        assert_eq!(integer_sqrt(16), 4);
        assert_eq!(integer_sqrt(u128::MAX), u64::MAX as u128);
    }
}
