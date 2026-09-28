//! Protocol version 4: exchange pools. Pools are created only by seeding from the liquidity
//! bucket; swaps in a block fill at one price at the end of the block; limits refund orders in
//! full; paused pools refund orders but always let liquidity providers exit. Between blocks, the
//! vault holds exactly the pools' reserves, LP shares add up, and supply is conserved.

mod common;
use common::*;

use tessarq_core::amm::{SwapDirection, MINIMUM_LIQUIDITY};
use tessarq_core::bridge::{self, AssetId, BridgeAction, BridgeCommittee, BridgeProposal, EthAddress};
use tessarq_core::crypto::Keypair;
use tessarq_core::economics::{self, UNIT};
use tessarq_core::exchange::{self, HOUR_MS};
use tessarq_core::genesis::{Genesis, GenesisAccount};
use tessarq_core::state::{State, TxError};
use tessarq_core::types::{Transaction, TxPayload};

use SwapDirection::*;

const T: u64 = GENESIS_TIME + 10_000;
const USDC_TOKEN: EthAddress = EthAddress([0x1c; 20]);
const SEPOLIA: u64 = 11155111;
const USDC: u64 = 1_000_000; // 6 decimals

fn member(i: usize) -> Keypair {
    Keypair::from_seed([150 + i as u8; 32])
}

fn usdc() -> AssetId {
    bridge::asset_id(SEPOLIA, &USDC_TOKEN)
}

/// Validators, users and committee members with 10 TSRQ each.
fn funded_genesis() -> Genesis {
    let mut g = genesis(4);
    let funded: Vec<_> = (0..4).map(|i| validator_key(i).address()).chain((0..4).map(|i| user_key(i).address())).collect();
    for a in g.accounts.iter_mut().filter(|a| funded.contains(&a.address)) {
        a.balance += 10 * UNIT;
    }
    g.accounts.iter_mut().find(|a| a.address == economics::early_operators()).unwrap().balance -= 13 * 10 * UNIT;
    for i in 0..5 {
        g.accounts.push(GenesisAccount { address: member(i).address(), balance: 10 * UNIT, vesting: None });
    }
    g
}

struct Ex {
    s: State,
    now: u64,
}

impl Ex {
    fn send(&mut self, key: &Keypair, payload: TxPayload) -> Result<(), TxError> {
        let s = &mut self.s;
        let tx = Transaction { chain_id: CHAIN_ID.into(), sender_public_key: key.public().clone(), nonce: s.account(&key.address()).nonce, fee: 0, payload }
            .sign_with_min_fee(key, s.params.min_fee, s.protocol_version);
        s.apply_tx(&tx, self.now, s.height + 1)
    }

    fn ok(&mut self, key: &Keypair, payload: TxPayload) {
        self.send(key, payload).unwrap();
    }

    fn reject(&mut self, key: &Keypair, payload: TxPayload, why: &str) {
        let before = self.s.clone();
        let r = self.send(key, payload);
        assert!(matches!(&r, Err(TxError::Rejected(m)) if m.contains(why)) || (why == "balance" && r == Err(TxError::Balance)), "expected '{why}', got {r:?}");
        assert_eq!(self.s, before, "a rejected transaction changed the state ({why})");
    }

    fn decide(&mut self, action: BridgeAction, nonce: u64) {
        let proposal = BridgeProposal { action, nonce };
        for v in 0..3 {
            self.ok(&validator_key(v), TxPayload::VoteBridge { proposal: proposal.clone() });
        }
    }

    /// End the block (clearing its orders) and check every invariant.
    fn end_block(&mut self) {
        let h = self.s.height + 1;
        self.s.finish_block(h, self.now, validator_key(0).address(), None);
        self.now += 1_000;
        check_invariants(&self.s);
    }

    fn usdc_of(&self, who: &Keypair) -> u64 {
        self.s.asset_balance(&who.address(), &usdc())
    }

    fn tsrq_of(&self, who: &Keypair) -> u64 {
        self.s.account(&who.address()).balance
    }

    fn pool(&self) -> exchange::Pool {
        self.s.pools[&usdc()].clone()
    }
}

fn check_invariants(s: &State) {
    assert!(s.pending_orders.is_empty());
    let vault = exchange::vault();
    assert_eq!(s.account(&vault).balance, s.pools.values().map(|p| p.tsrq_reserve).sum::<u64>(), "vault TSRQ = reserves");
    for p in s.pools.values() {
        assert_eq!(s.asset_balance(&vault, &p.asset), p.asset_reserve, "vault asset = reserve");
        let lp: u64 = s.lp_positions.values().filter(|l| l.asset == p.asset).map(|l| l.shares).sum();
        assert_eq!(lp + MINIMUM_LIQUIDITY, p.total_shares, "LP shares add up");
    }
    for (id, a) in s.assets.iter() {
        assert_eq!(s.asset_balances.values().filter(|b| b.asset == *id).map(|b| b.amount).sum::<u64>(), a.supply);
    }
    assert_eq!(s.accounts.values().map(|a| a.balance).sum::<u64>(), s.total_supply, "TSRQ conserved");
    assert_eq!(s.state_root(), s.state_root_from_scratch());
}

/// Protocol 4 with a 3-of-5 committee, USDC listed, 1M USDC minted to user 0, and `bucket_usdc`
/// of it moved into the liquidity bucket.
fn ready(bucket_usdc: u64) -> Ex {
    let mut s = State::from_genesis(&funded_genesis()).unwrap();
    s.protocol_version = 4;
    let mut ex = Ex { s, now: T };
    let committee = BridgeCommittee {
        members: (0..5).map(|i| member(i).public().clone()).collect(),
        eth_signers: (0..5).map(|i| EthAddress([0x40 + i as u8; 20])).collect(),
        threshold: 3,
        eth_chain_id: SEPOLIA,
        vault: EthAddress([0xaa; 20]),
    };
    ex.decide(BridgeAction::SetCommittee { committee }, 0);
    ex.decide(BridgeAction::ListAsset { symbol: "USDC".into(), decimals: 6, origin_token: USDC_TOKEN, supply_cap: u64::MAX, daily_limit: u64::MAX }, 0);
    for m in 0..3 {
        ex.ok(&member(m), TxPayload::ConfirmDeposit { asset: usdc(), deposit_id: 0, to: user_key(0).address(), amount: 1_000_000 * USDC });
    }
    ex.ok(&user_key(0), TxPayload::TransferAsset { asset: usdc(), to: economics::liquidity_bridge(), amount: bucket_usdc });
    for u in 1..4 {
        ex.ok(&user_key(0), TxPayload::TransferAsset { asset: usdc(), to: user_key(u).address(), amount: 1_000 * USDC });
    }
    ex.end_block();
    ex
}

/// A pool seeded 1 TSRQ : 1 USDC with `size` of each, capped at `cap` USDC.
fn with_pool(size: u64, cap: u64) -> Ex {
    let mut ex = ready(size * USDC);
    ex.decide(BridgeAction::SeedPool { asset: usdc(), tsrq: size * UNIT, asset_amount: size * USDC, max_asset_reserve: cap * USDC }, 0);
    ex.end_block();
    ex
}

fn swap(direction: SwapDirection, amount_in: u64, min_out: u64) -> TxPayload {
    TxPayload::Swap { asset: usdc(), direction, amount_in, min_out, expires_at_height: u64::MAX }
}

#[test]
fn pool_transactions_need_protocol_4() {
    let mut ex = ready(1_000 * USDC);
    ex.s.protocol_version = 3;
    ex.reject(&user_key(0), swap(TsrqForAsset, UNIT, 0), "later protocol version");
    ex.reject(&user_key(0), TxPayload::AddLiquidity { asset: usdc(), tsrq: UNIT, asset_amount: USDC, min_shares: 0 }, "later protocol version");
    ex.reject(&user_key(0), TxPayload::RemoveLiquidity { asset: usdc(), shares: 1, min_tsrq: 0, min_asset: 0 }, "later protocol version");
    let seed = BridgeAction::SeedPool { asset: usdc(), tsrq: UNIT, asset_amount: USDC, max_asset_reserve: USDC };
    ex.reject(&validator_key(0), TxPayload::VoteBridge { proposal: BridgeProposal { action: seed, nonce: 0 } }, "later protocol version");
}

#[test]
fn pools_are_created_only_by_seeding_from_the_bucket() {
    let mut ex = ready(1_000 * USDC);
    ex.reject(&user_key(0), TxPayload::AddLiquidity { asset: usdc(), tsrq: UNIT, asset_amount: USDC, min_shares: 0 }, "no such pool");
    ex.reject(&user_key(0), swap(TsrqForAsset, UNIT, 0), "no such pool");
    let too_much = BridgeAction::SeedPool { asset: usdc(), tsrq: UNIT, asset_amount: 2_000 * USDC, max_asset_reserve: u64::MAX };
    ex.reject(&validator_key(0), TxPayload::VoteBridge { proposal: BridgeProposal { action: too_much, nonce: 0 } }, "bucket doesn't hold");

    let bucket = economics::liquidity_bridge();
    let bucket_tsrq = ex.s.account(&bucket).balance;
    ex.decide(BridgeAction::SeedPool { asset: usdc(), tsrq: 1_000 * UNIT, asset_amount: 1_000 * USDC, max_asset_reserve: 250_000 * USDC }, 0);
    ex.end_block();
    let p = ex.pool();
    assert_eq!((p.tsrq_reserve, p.asset_reserve, p.max_asset_reserve), (1_000 * UNIT, 1_000 * USDC, 250_000 * USDC));
    assert_eq!(ex.s.account(&bucket).balance, bucket_tsrq - 1_000 * UNIT);
    assert_eq!(ex.s.lp_shares(&bucket, &usdc()), p.total_shares - MINIMUM_LIQUIDITY, "the bucket owns the protocol's liquidity");

    // The bucket's shares only ever go back to the bucket.
    let half = ex.s.lp_shares(&bucket, &usdc()) / 2;
    ex.decide(BridgeAction::UnseedPool { asset: usdc(), shares: half }, 0);
    ex.end_block();
    assert!(ex.s.account(&bucket).balance > bucket_tsrq - 1_000 * UNIT);
    let back = ex.s.asset_balance(&bucket, &usdc());
    assert!(back <= 500 * USDC && back > 499 * USDC, "about half back, rounded in the pool's favour: {back}");
}

/// The fee a transaction with this payload pays (fees depend only on size, and every field of a
/// payload is fixed-width, so the amounts don't matter).
fn fee_of(ex: &Ex, who: &Keypair, payload: TxPayload) -> u64 {
    Transaction { chain_id: CHAIN_ID.into(), sender_public_key: who.public().clone(), nonce: 0, fee: 0, payload }
        .sign_with_min_fee(who, ex.s.params.min_fee, ex.s.protocol_version)
        .tx
        .fee
}

#[test]
fn every_swap_in_a_block_fills_at_one_price() {
    let mut ex = with_pool(10_000, 250_000);
    let reserves = ex.pool().reserves();
    let (buyer, seller) = (user_key(1), user_key(2));
    let (buyer_usdc, seller_tsrq, seller_usdc) = (ex.usdc_of(&buyer), ex.tsrq_of(&seller), ex.usdc_of(&seller));

    ex.ok(&buyer, swap(TsrqForAsset, 2 * UNIT, 0));
    ex.ok(&seller, swap(AssetForTsrq, USDC, 0));
    assert_eq!(ex.usdc_of(&seller), seller_usdc - USDC, "inputs are held by the vault during the block");
    assert_eq!(ex.s.pending_orders.len(), 2);
    ex.end_block();

    let bought = ex.usdc_of(&buyer) - buyer_usdc; // USDC the buyer got for 2 TSRQ
    let sold_for = ex.tsrq_of(&seller) + fee_of(&ex, &seller, swap(AssetForTsrq, 0, 0)) - seller_tsrq; // TSRQ for 1 USDC
    let buyer_rate = bought as f64 / (2 * UNIT) as f64; // USDC units per TSRQ unit
    let seller_rate = USDC as f64 / sold_for as f64;
    assert!((buyer_rate - seller_rate).abs() / seller_rate < 1e-6, "buyer {buyer_rate} vs seller {seller_rate}");
    // Nobody does worse than trading alone against the pool: the clearing price is the curve's
    // price for the net imbalance only, and the opposing side gets that same price.
    let alone = |d, amount| tessarq_core::amm::swap_exact_in(reserves, d, amount, 0).unwrap().amount_out;
    assert!(bought >= alone(TsrqForAsset, 2 * UNIT), "buyer {bought} vs alone {}", alone(TsrqForAsset, 2 * UNIT));
    assert!(sold_for > alone(AssetForTsrq, USDC), "seller {sold_for} vs alone {}", alone(AssetForTsrq, USDC));
}

#[test]
fn an_order_is_refunded_in_full_rather_than_filled_below_its_minimum() {
    let mut ex = with_pool(10_000, 250_000);
    let buyer = user_key(1);
    let before = ex.tsrq_of(&buyer);
    ex.ok(&buyer, swap(TsrqForAsset, UNIT, USDC)); // asks for 1 USDC per TSRQ: impossible after the fee
    let fee = before - UNIT - ex.tsrq_of(&buyer);
    ex.end_block();
    assert_eq!(ex.tsrq_of(&buyer), before - fee, "refunded in full; only the transaction fee is spent");
    assert_eq!(ex.usdc_of(&buyer), 1_000 * USDC);
}

#[test]
fn a_paused_pool_refunds_orders_but_liquidity_providers_can_always_exit() {
    let mut ex = with_pool(10_000, 250_000);
    let lp = user_key(1);
    ex.ok(&lp, TxPayload::AddLiquidity { asset: usdc(), tsrq: 5 * UNIT, asset_amount: 5 * USDC, min_shares: 1 });
    let shares = ex.s.lp_shares(&lp.address(), &usdc());
    assert!(shares > 0);
    ex.end_block();

    // An order placed before the pause in the same block is refunded at the end of the block.
    let trader = user_key(2);
    let before = ex.tsrq_of(&trader);
    ex.ok(&trader, swap(TsrqForAsset, UNIT, 0));
    let fee = before - UNIT - ex.tsrq_of(&trader);
    ex.ok(&member(0), TxPayload::PauseAsset { asset: usdc() });
    ex.end_block();
    assert_eq!(ex.tsrq_of(&trader), before - fee);

    ex.reject(&trader, swap(TsrqForAsset, UNIT, 0), "paused");
    ex.reject(&lp, TxPayload::AddLiquidity { asset: usdc(), tsrq: UNIT, asset_amount: USDC, min_shares: 0 }, "paused");
    ex.ok(&lp, TxPayload::RemoveLiquidity { asset: usdc(), shares, min_tsrq: 1, min_asset: 1 });
    ex.end_block();
    assert_eq!(ex.s.lp_shares(&lp.address(), &usdc()), 0);
    assert!(ex.usdc_of(&lp) >= 1_000 * USDC - 1, "got the USDC back (rounding favours the pool)");
}

#[test]
fn the_size_cap_limits_deposits_until_validators_raise_it() {
    let mut ex = with_pool(1_000, 1_002);
    let lp = user_key(1);
    ex.reject(&lp, TxPayload::AddLiquidity { asset: usdc(), tsrq: 5 * UNIT, asset_amount: 5 * USDC, min_shares: 0 }, "size cap");
    ex.ok(&lp, TxPayload::AddLiquidity { asset: usdc(), tsrq: 2 * UNIT, asset_amount: 2 * USDC, min_shares: 0 });
    ex.decide(BridgeAction::SetPoolLimits { asset: usdc(), max_asset_reserve: 10_000 * USDC, max_net_in_bps: 247, outflow_bps_per_hour: 1_000 }, 0);
    ex.ok(&lp, TxPayload::AddLiquidity { asset: usdc(), tsrq: 5 * UNIT, asset_amount: 5 * USDC, min_shares: 0 });
    ex.end_block();
}

#[test]
fn price_impact_and_hourly_outflow_bounds_refund_large_orders() {
    // A 50 : 50 pool: one block may absorb at most ~1.23 TSRQ, and pay out at most 5 USDC an hour.
    let mut ex = with_pool(50, 1_000);
    let trader = user_key(1);
    let before = ex.tsrq_of(&trader);
    ex.ok(&trader, swap(TsrqForAsset, 2 * UNIT, 0));
    let fee = before - 2 * UNIT - ex.tsrq_of(&trader);
    ex.end_block();
    assert_eq!(ex.tsrq_of(&trader), before - fee, "over the per-block impact cap: refunded");

    // 1 TSRQ per block pays out just under 1 USDC; the hourly 5 USDC runs out within 7 blocks.
    let (mut filled, mut refused) = (0, 0);
    for _ in 0..7 {
        let usdc_before = ex.usdc_of(&trader);
        ex.ok(&trader, swap(TsrqForAsset, UNIT, 0));
        ex.end_block();
        if ex.usdc_of(&trader) > usdc_before {
            filled += 1;
        } else {
            refused += 1;
        }
    }
    assert!(filled >= 4 && refused >= 1, "filled {filled}, refused {refused}");
    assert!(ex.pool().asset_out_in_window <= 5 * USDC);

    // A new hour, a new allowance.
    ex.now += HOUR_MS;
    let usdc_before = ex.usdc_of(&trader);
    ex.ok(&trader, swap(TsrqForAsset, UNIT / 2, 0));
    ex.end_block();
    assert!(ex.usdc_of(&trader) > usdc_before);
}

#[test]
fn nothing_can_be_sent_straight_to_the_vault() {
    let mut ex = with_pool(1_000, 10_000);
    ex.reject(&user_key(0), TxPayload::Transfer { to: exchange::vault(), amount: UNIT }, "exchange vault");
    ex.reject(&user_key(0), TxPayload::TransferAsset { asset: usdc(), to: exchange::vault(), amount: USDC }, "exchange vault");
    ex.reject(&user_key(0), TxPayload::Swap { asset: usdc(), direction: TsrqForAsset, amount_in: UNIT, min_out: 0, expires_at_height: 0 }, "expired");
}

/// Randomised blocks of swaps, deposits and withdrawals from several users: every invariant holds
/// after every block, and x · y never falls in a block without deposits or withdrawals.
#[test]
fn randomised_trading_keeps_every_invariant() {
    let mut ex = with_pool(5_000, 1_000_000);
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for _ in 0..120 {
        let before = ex.pool();
        let mut lp_activity = false;
        for _ in 0..1 + next(5) {
            let who = user_key(1 + next(3) as usize);
            let r = match next(6) {
                0 | 1 => ex.send(&who, swap(TsrqForAsset, 1 + next(UNIT), next(2) * next(UNIT / 2))),
                2 | 3 => ex.send(&who, swap(AssetForTsrq, 1 + next(2 * USDC), next(2) * next(USDC))),
                4 => {
                    lp_activity = true;
                    ex.send(&who, TxPayload::AddLiquidity { asset: usdc(), tsrq: next(UNIT), asset_amount: next(USDC), min_shares: 0 })
                }
                _ => {
                    lp_activity = true;
                    let held = ex.s.lp_shares(&who.address(), &usdc());
                    ex.send(&who, TxPayload::RemoveLiquidity { asset: usdc(), shares: next(held + 2), min_tsrq: 0, min_asset: 0 })
                }
            };
            let _ = r; // rejections are expected (dust, balances); state checks run at block end
        }
        ex.end_block();
        let after = ex.pool();
        if !lp_activity {
            assert!(after.tsrq_reserve as u128 * after.asset_reserve as u128 >= before.tsrq_reserve as u128 * before.asset_reserve as u128);
        }
        if next(10) == 0 {
            ex.now += HOUR_MS;
        }
    }
}

#[test]
fn pools_survive_a_snapshot() {
    let mut ex = with_pool(1_000, 10_000);
    ex.ok(&user_key(1), TxPayload::AddLiquidity { asset: usdc(), tsrq: UNIT, asset_amount: USDC, min_shares: 0 });
    ex.ok(&user_key(2), swap(TsrqForAsset, UNIT, 0));
    ex.end_block();
    let restored = State::decode_snapshot(&ex.s.encode_snapshot()).unwrap();
    assert_eq!(restored, ex.s);
    assert_eq!(restored.state_root(), ex.s.state_root());
}
