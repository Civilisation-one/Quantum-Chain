//! Protocol version 5: FRX, the native router and factory, pool oracles, and the Civilisation.One
//! country registry. Activation registers every pool and the 137 countries; routes between two
//! assets fill one leg per block; pools pause at once and reopen only after a timelocked validator
//! decision; country treasuries reach pools only through timelocked decisions, and their LP shares
//! only ever come back to them. Between blocks, the vault holds exactly what it owes.

mod common;
use common::*;

use tessarq_core::amm::{self, SwapDirection, MINIMUM_LIQUIDITY};
use tessarq_core::bridge::{self, AssetId, BridgeAction, BridgeCommittee, BridgeProposal, EthAddress};
use tessarq_core::crypto::{Hash32, Keypair};
use tessarq_core::economics::{self, UNIT};
use tessarq_core::exchange::{self, HOUR_MS};
use tessarq_core::frx::{self, Decision, FrxAction, FrxProposal, Status, Token};
use tessarq_core::genesis::{Genesis, GenesisAccount};
use tessarq_core::state::{State, TxError};
use tessarq_core::types::{Transaction, TxPayload, UpgradePlan};

use SwapDirection::*;

const T: u64 = GENESIS_TIME + 10_000;
const SEPOLIA: u64 = 11155111;
const USDC_TOKEN: EthAddress = EthAddress([0x1c; 20]);
const EURC_TOKEN: EthAddress = EthAddress([0x2e; 20]);
const U: u64 = 1_000_000; // 6 decimals, both assets
const US: u16 = 1;

fn member(i: usize) -> Keypair {
    Keypair::from_seed([150 + i as u8; 32])
}

fn usdc() -> AssetId {
    bridge::asset_id(SEPOLIA, &USDC_TOKEN)
}

fn eurc() -> AssetId {
    bridge::asset_id(SEPOLIA, &EURC_TOKEN)
}

fn funded_genesis() -> Genesis {
    let mut g = genesis(4);
    let funded: Vec<_> = (0..4).map(|i| validator_key(i).address()).chain((0..4).map(|i| user_key(i).address())).collect();
    for a in g.accounts.iter_mut().filter(|a| funded.contains(&a.address)) {
        a.balance += 100 * UNIT;
    }
    g.accounts.iter_mut().find(|a| a.address == economics::early_operators()).unwrap().balance -= 13 * 100 * UNIT;
    for i in 0..5 {
        g.accounts.push(GenesisAccount { address: member(i).address(), balance: 100 * UNIT, vesting: None });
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

    fn decide_bridge(&mut self, action: BridgeAction) {
        let proposal = BridgeProposal { action, nonce: 0 };
        for v in 0..3 {
            self.ok(&validator_key(v), TxPayload::VoteBridge { proposal: proposal.clone() });
        }
    }

    /// Three of four validators vote for `action`; returns the proposal id.
    fn decide(&mut self, action: FrxAction, nonce: u64) -> Hash32 {
        let proposal = FrxProposal { action, nonce };
        for v in 0..3 {
            self.ok(&validator_key(v), TxPayload::VoteFrx { proposal: proposal.clone() });
        }
        proposal.id()
    }

    /// End this block (clearing its orders) and begin the next one `blocks` heights later, checking
    /// every invariant in between.
    fn advance(&mut self, blocks: u64) {
        let h = self.s.height + blocks;
        self.s.finish_block(h, self.now, validator_key(0).address(), None);
        check_invariants(&self.s);
        self.now += 1_000 * blocks;
        self.s.begin_block(h + 1);
    }

    fn end_block(&mut self) {
        self.advance(1);
    }

    fn bal(&self, who: &Keypair, asset: AssetId) -> u64 {
        self.s.asset_balance(&who.address(), &asset)
    }

    fn tsrq(&self, who: &Keypair) -> u64 {
        self.s.account(&who.address()).balance
    }

    fn status(&self, asset: AssetId) -> Status {
        self.s.frx_pools[&asset].status
    }
}

fn check_invariants(s: &State) {
    assert!(s.pending_orders.is_empty());
    let vault = exchange::vault();
    let legs: u64 = s.route_legs.values().map(|l| l.tsrq_in).sum();
    assert_eq!(s.account(&vault).balance, s.pools.values().map(|p| p.tsrq_reserve).sum::<u64>() + legs, "vault TSRQ = reserves + route legs");
    for p in s.pools.values() {
        assert_eq!(s.asset_balance(&vault, &p.asset), p.asset_reserve, "vault asset = reserve");
        let lp: u64 = s.lp_positions.values().filter(|l| l.asset == p.asset).map(|l| l.shares).sum();
        assert_eq!(lp + MINIMUM_LIQUIDITY, p.total_shares, "LP shares add up");
        if s.protocol_version >= frx::PROTOCOL {
            assert!(s.frx_pools.contains_key(&p.asset), "every pool is registered with the factory");
        }
    }
    for (id, a) in s.assets.iter() {
        assert_eq!(s.asset_balances.values().filter(|b| b.asset == *id).map(|b| b.amount).sum::<u64>(), a.supply);
    }
    assert_eq!(s.accounts.values().map(|a| a.balance).sum::<u64>(), s.total_supply, "TSRQ conserved");
    assert_eq!(s.state_root(), s.state_root_from_scratch());
}

fn swap(asset: AssetId, direction: SwapDirection, amount_in: u64, min_out: u64) -> TxPayload {
    TxPayload::Swap { asset, direction, amount_in, min_out, expires_at_height: u64::MAX }
}

fn route(input: Token, output: Token, amount_in: u64, min_out: u64) -> TxPayload {
    TxPayload::RouteSwap { input, output, amount_in, min_out, expires_at_height: u64::MAX }
}

fn usdc_t() -> Token {
    Token::Asset(usdc())
}

fn eurc_t() -> Token {
    Token::Asset(eurc())
}

/// Protocol 4 with USDC and EURC listed, 10,000 : 10,000 pools of each, and 1,000 of each asset
/// with users 1 to 3. `upgrade` then activates protocol 5.
fn v4_with_pools() -> Ex {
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
    ex.decide_bridge(BridgeAction::SetCommittee { committee });
    for (symbol, token, asset) in [("USDC", USDC_TOKEN, usdc()), ("EURC", EURC_TOKEN, eurc())] {
        ex.decide_bridge(BridgeAction::ListAsset { symbol: symbol.into(), decimals: 6, origin_token: token, supply_cap: u64::MAX, daily_limit: u64::MAX });
        for m in 0..3 {
            ex.ok(&member(m), TxPayload::ConfirmDeposit { asset, deposit_id: 0, to: user_key(0).address(), amount: 1_000_000 * U });
        }
        ex.ok(&user_key(0), TxPayload::TransferAsset { asset, to: economics::liquidity_bridge(), amount: 10_000 * U });
        for u in 1..4 {
            ex.ok(&user_key(0), TxPayload::TransferAsset { asset, to: user_key(u).address(), amount: 1_000 * U });
        }
        ex.decide_bridge(BridgeAction::SeedPool { asset, tsrq: 10_000 * UNIT, asset_amount: 10_000 * U, max_asset_reserve: 1_000_000 * U });
    }
    ex.end_block();
    ex
}

fn upgrade(ex: &mut Ex) {
    let h = ex.s.height + 1;
    ex.s.scheduled_upgrade = Some(UpgradePlan { version: frx::PROTOCOL, activation_height: h });
    ex.s.begin_block(h);
    assert_eq!(ex.s.protocol_version, frx::PROTOCOL);
}

fn ready() -> Ex {
    let mut ex = v4_with_pools();
    upgrade(&mut ex);
    ex
}

#[test]
fn activation_registers_every_pool_and_the_137_countries() {
    let mut ex = v4_with_pools();
    assert!(ex.s.frx_pools.is_empty() && ex.s.countries.is_empty(), "nothing FRX exists before version 5");
    let h = ex.s.height + 1;
    upgrade(&mut ex);

    for asset in [usdc(), eurc()] {
        let p = &ex.s.frx_pools[&asset];
        assert_eq!((p.status, p.fee_bps, p.created_height, p.pool_id), (Status::Active, amm::SWAP_FEE_BPS, h, frx::pool_id(&asset)));
    }
    assert_eq!(ex.s.countries.len(), frx::COUNTRY_COUNT);
    let us = ex.s.country(US).unwrap();
    assert_eq!((us.iso.as_str(), us.name.as_str(), us.status, us.ai_president), ("US", "United States", Status::Testnet, None));
    assert_eq!(us.treasury, frx::country_account("US", "treasury"));
    assert_eq!(ex.s.country_by_iso("xk").unwrap().name, "Kosovo");
    let r = us.civ1_record();
    assert_eq!((r.country_index.as_str(), r.iso_alpha2.as_str(), r.bank_account_address, r.pools_address), ("001", "US", us.treasury, us.liquidity));

    ex.end_block();
    let restored = State::decode_snapshot(&ex.s.encode_snapshot()).unwrap();
    assert_eq!(restored, ex.s);
}

#[test]
fn frx_transactions_need_protocol_5() {
    let mut ex = v4_with_pools();
    ex.reject(&user_key(1), route(Token::Tsrq, usdc_t(), UNIT, 0), "later protocol version");
    ex.reject(&validator_key(0), TxPayload::PausePool { asset: usdc() }, "later protocol version");
    let p = FrxProposal { action: FrxAction::SetAuditHash { asset: usdc(), audit_hash: None }, nonce: 0 };
    ex.reject(&validator_key(0), TxPayload::VoteFrx { proposal: p }, "later protocol version");
}

#[test]
fn single_hop_routes_are_ordinary_swaps() {
    let mut a = ready();
    let mut b = ready();
    a.ok(&user_key(1), route(Token::Tsrq, usdc_t(), 3 * UNIT, 1));
    b.ok(&user_key(1), swap(usdc(), TsrqForAsset, 3 * UNIT, 1));
    a.end_block();
    b.end_block();
    assert_eq!(a.bal(&user_key(1), usdc()), b.bal(&user_key(1), usdc()));
    assert_eq!(a.s.pools[&usdc()], b.s.pools[&usdc()]);

    a.ok(&user_key(1), route(usdc_t(), Token::Tsrq, 2 * U, 1));
    a.end_block();
    a.reject(&user_key(1), route(usdc_t(), usdc_t(), U, 0), "two different tokens");
    a.reject(&user_key(1), route(Token::Tsrq, Token::Tsrq, U, 0), "two different tokens");
    a.reject(&user_key(1), route(usdc_t(), Token::Asset(Hash32([7; 32])), U, 0), "no such pool");
}

#[test]
fn an_asset_to_asset_route_fills_one_leg_per_block() {
    let mut ex = ready();
    let trader = user_key(1);
    let (usdc0, eurc0) = (ex.bal(&trader, usdc()), ex.bal(&trader, eurc()));
    // What two separate swaps would get, as the only trades in their blocks.
    let tsrq_mid = amm::swap_exact_in(ex.s.pools[&usdc()].reserves(), AssetForTsrq, 5 * U, 0).unwrap().amount_out;
    let expected = amm::swap_exact_in(ex.s.pools[&eurc()].reserves(), TsrqForAsset, tsrq_mid, 0).unwrap().amount_out;

    let quote = ex.s.route_quote(usdc_t(), eurc_t(), 5 * U).unwrap();
    assert_eq!((quote.amount_out, quote.blocks, quote.legs[0].amount_out), (expected, 2, tsrq_mid));
    ex.ok(&trader, route(usdc_t(), eurc_t(), 5 * U, expected));
    let tsrq0 = ex.tsrq(&trader);
    ex.end_block();
    assert_eq!(ex.bal(&trader, usdc()), usdc0 - 5 * U);
    assert_eq!(ex.bal(&trader, eurc()), eurc0, "the second leg waits for the next block");
    let leg = ex.s.route_legs.values().next().unwrap().clone();
    assert_eq!((leg.owner, leg.asset, leg.tsrq_in, leg.min_out), (trader.address(), eurc(), tsrq_mid, expected));

    ex.end_block();
    assert!(ex.s.route_legs.is_empty());
    assert_eq!(ex.bal(&trader, eurc()), eurc0 + expected);
    assert_eq!(ex.tsrq(&trader), tsrq0, "the TSRQ in between never reached the trader");
}

#[test]
fn a_second_leg_that_cannot_fill_pays_out_its_tsrq() {
    let mut ex = ready();
    let trader = user_key(2);
    let eurc0 = ex.bal(&trader, eurc());
    ex.ok(&trader, route(usdc_t(), eurc_t(), 5 * U, 1_000 * U)); // an impossible minimum
    let tsrq0 = ex.tsrq(&trader);
    ex.end_block();
    let mid = ex.s.route_legs.values().next().unwrap().tsrq_in;
    ex.end_block();
    assert_eq!(ex.bal(&trader, eurc()), eurc0);
    assert_eq!(ex.tsrq(&trader), tsrq0 + mid, "refunded as the TSRQ the first leg bought");

    // A pool paused between the legs refunds the same way.
    ex.ok(&trader, route(usdc_t(), eurc_t(), 5 * U, 0));
    ex.end_block();
    let mid = ex.s.route_legs.values().next().unwrap().tsrq_in;
    let before = ex.tsrq(&trader);
    ex.ok(&validator_key(3), TxPayload::PausePool { asset: eurc() });
    ex.end_block();
    assert_eq!(ex.tsrq(&trader), before + mid);
}

#[test]
fn one_signer_pauses_a_pool_and_only_a_timelocked_decision_reopens_it() {
    let mut ex = ready();
    let (trader, lp) = (user_key(1), user_key(2));
    ex.ok(&lp, TxPayload::AddLiquidity { asset: usdc(), tsrq: 10 * UNIT, asset_amount: 10 * U, min_shares: 1 });
    ex.end_block();

    ex.reject(&trader, TxPayload::PausePool { asset: usdc() }, "only validators and bridge committee members");
    // An order placed before the pause, in the same block, is refunded in full.
    let before = ex.tsrq(&trader);
    ex.ok(&trader, swap(usdc(), TsrqForAsset, UNIT, 0));
    let fee = before - UNIT - ex.tsrq(&trader);
    ex.ok(&member(4), TxPayload::PausePool { asset: usdc() });
    ex.end_block();
    assert_eq!(ex.tsrq(&trader), before - fee);
    assert_eq!(ex.status(usdc()), Status::Paused);

    ex.reject(&validator_key(0), TxPayload::PausePool { asset: usdc() }, "already paused");
    ex.reject(&trader, swap(usdc(), TsrqForAsset, UNIT, 0), "paused");
    ex.reject(&trader, route(eurc_t(), usdc_t(), U, 0), "paused");
    ex.reject(&lp, TxPayload::AddLiquidity { asset: usdc(), tsrq: UNIT, asset_amount: U, min_shares: 0 }, "paused");
    let shares = ex.s.lp_shares(&lp.address(), &usdc());
    ex.ok(&lp, TxPayload::RemoveLiquidity { asset: usdc(), shares: shares / 2, min_tsrq: 1, min_asset: 1 });

    // Reopening waits out the timelock, and can be cancelled meanwhile.
    let reopen = ex.decide(FrxAction::SetPoolStatus { asset: usdc(), status: Status::Active }, 0);
    let h = ex.s.height + 1;
    assert_eq!(ex.s.frx_decided[&reopen], Decision::Queued { decided_height: h, execute_at: h + frx::TIMELOCK_BLOCKS });
    ex.decide(FrxAction::Cancel { proposal: reopen }, 0);
    assert!(matches!(ex.s.frx_decided[&reopen], Decision::Cancelled { .. }));
    ex.advance(frx::TIMELOCK_BLOCKS);
    assert_eq!(ex.status(usdc()), Status::Paused, "cancelled");

    let reopen = ex.decide(FrxAction::SetPoolStatus { asset: usdc(), status: Status::Active }, 1);
    ex.reject(
        &validator_key(3),
        TxPayload::VoteFrx { proposal: FrxProposal { action: FrxAction::SetPoolStatus { asset: usdc(), status: Status::Active }, nonce: 1 } },
        "already decided",
    );
    ex.advance(frx::TIMELOCK_BLOCKS - 1);
    assert_eq!(ex.status(usdc()), Status::Paused, "still inside the timelock");
    ex.advance(1);
    assert_eq!(ex.status(usdc()), Status::Active);
    assert!(matches!(ex.s.frx_decided[&reopen], Decision::Executed { .. }));
    ex.ok(&trader, swap(usdc(), TsrqForAsset, UNIT, 1));
    ex.end_block();
}

#[test]
fn governance_is_for_validators_only_and_counts_each_once() {
    let mut ex = ready();
    let p = FrxProposal { action: FrxAction::SetAuditHash { asset: usdc(), audit_hash: Some(Hash32([9; 32])) }, nonce: 0 };
    ex.reject(&user_key(0), TxPayload::VoteFrx { proposal: p.clone() }, "only validators");
    ex.ok(&validator_key(0), TxPayload::VoteFrx { proposal: p.clone() });
    ex.reject(&validator_key(0), TxPayload::VoteFrx { proposal: p.clone() }, "already voted");
    ex.reject(
        &validator_key(0),
        TxPayload::VoteFrx { proposal: FrxProposal { action: FrxAction::Cancel { proposal: p.id() }, nonce: 0 } },
        "no queued proposal",
    );
    ex.reject(
        &validator_key(0),
        TxPayload::VoteFrx { proposal: FrxProposal { action: FrxAction::SetCountryStatus { country: 138, status: Status::Active }, nonce: 0 } },
        "no such country",
    );
    for v in 1..3 {
        ex.ok(&validator_key(v), TxPayload::VoteFrx { proposal: p.clone() });
    }
    ex.advance(frx::TIMELOCK_BLOCKS);
    assert_eq!(ex.s.frx_pools[&usdc()].audit_hash, Some(Hash32([9; 32])));
    assert_eq!(ex.s.frx_pools[&usdc()].version, 2);
}

/// Country treasuries: anyone can fund them; only timelocked validator decisions put the funds in
/// a pool; the LP shares sit in the country's liquidity account and only ever return to the
/// treasury. Keyless accounts that could only trap funds refuse transfers.
#[test]
fn treasuries_reach_pools_only_by_decision_and_their_shares_only_come_back() {
    let mut ex = ready();
    let us = ex.s.country(US).unwrap().clone();
    let donor = user_key(0);
    ex.ok(&donor, TxPayload::Transfer { to: us.treasury, amount: 50 * UNIT });
    ex.ok(&donor, TxPayload::TransferAsset { asset: usdc(), to: us.treasury, amount: 50 * U });
    ex.ok(&donor, TxPayload::Transfer { to: us.donation_pool, amount: UNIT });
    for to in [us.liquidity, frx::router(), frx::factory()] {
        ex.reject(&donor, TxPayload::Transfer { to, amount: UNIT }, "");
        ex.reject(&donor, TxPayload::TransferAsset { asset: usdc(), to, amount: U }, "");
    }
    ex.end_block();
    assert!(ex.s.dex_listings().is_empty(), "a country record implies no pool");

    let too_much = FrxProposal { action: FrxAction::TreasuryProvide { country: US, asset: usdc(), tsrq: 500 * UNIT, asset_amount: 500 * U }, nonce: 0 };
    ex.reject(&validator_key(0), TxPayload::VoteFrx { proposal: too_much }, "treasury doesn't hold");
    let provide = ex.decide(FrxAction::TreasuryProvide { country: US, asset: usdc(), tsrq: 40 * UNIT, asset_amount: 40 * U }, 0);
    assert_eq!(ex.s.account(&us.treasury).balance, 50 * UNIT, "nothing moves before the timelock ends");
    ex.advance(frx::TIMELOCK_BLOCKS);
    assert!(matches!(ex.s.frx_decided[&provide], Decision::Executed { .. }));
    let shares = ex.s.lp_shares(&us.liquidity, &usdc());
    assert!(shares > 0);
    assert!(ex.s.account(&us.treasury).balance <= 10 * UNIT + 1);

    let listings = ex.s.dex_listings();
    assert_eq!(listings.len(), 1);
    let l = &listings[0];
    assert_eq!((l.country_id.as_str(), l.iso.as_str(), l.chain_id.as_str()), ("001", "US", CHAIN_ID));
    assert_eq!((l.dex_router, l.factory, l.router_version), (frx::router(), frx::factory(), frx::ROUTER_VERSION));
    assert_eq!((l.quote_asset, l.pool_address, l.treasury_address, l.donation_pool), (usdc(), frx::pool_id(&usdc()), us.treasury, us.donation_pool));
    assert_eq!((l.fee_bps, l.chain_status), (amm::SWAP_FEE_BPS, Status::Testnet));

    // Withdrawing always works, even with the pool paused, and pays the treasury.
    ex.ok(&validator_key(1), TxPayload::PausePool { asset: usdc() });
    assert_eq!(ex.s.dex_listings()[0].chain_status, Status::Paused);
    let withdraw = ex.decide(FrxAction::TreasuryWithdraw { country: US, asset: usdc(), shares }, 0);
    ex.advance(frx::TIMELOCK_BLOCKS);
    assert!(matches!(ex.s.frx_decided[&withdraw], Decision::Executed { .. }), "{:?}", ex.s.frx_decided[&withdraw]);
    assert_eq!(ex.s.lp_shares(&us.liquidity, &usdc()), 0);
    // Everything back but a few base units of rounding, which always favours the pool.
    assert!(ex.s.account(&us.treasury).balance >= 50 * UNIT - 10 && ex.s.asset_balance(&us.treasury, &usdc()) >= 50 * U - 10);
    assert_eq!(ex.s.account(&us.donation_pool).balance, UNIT, "donations stay where they were sent");
}

#[test]
fn a_decision_that_no_longer_applies_when_its_timelock_ends_changes_nothing() {
    let mut ex = ready();
    let us = ex.s.country(US).unwrap().clone();
    ex.ok(&user_key(0), TxPayload::Transfer { to: us.treasury, amount: 50 * UNIT });
    ex.ok(&user_key(0), TxPayload::TransferAsset { asset: usdc(), to: us.treasury, amount: 50 * U });
    let provide = ex.decide(FrxAction::TreasuryProvide { country: US, asset: usdc(), tsrq: 40 * UNIT, asset_amount: 40 * U }, 0);
    ex.decide(FrxAction::SetCountryStatus { country: US, status: Status::Paused }, 0);
    assert_eq!(ex.s.country(US).unwrap().status, Status::Paused, "pausing takes effect at once");
    ex.advance(frx::TIMELOCK_BLOCKS);
    assert!(matches!(&ex.s.frx_decided[&provide], Decision::Failed { reason, .. } if reason.contains("country is paused")));
    assert_eq!(ex.s.account(&us.treasury).balance, 50 * UNIT);
    assert_eq!(ex.s.lp_shares(&us.liquidity, &usdc()), 0);
}

#[test]
fn the_ai_president_is_recorded_by_decision_and_grants_nothing() {
    let mut ex = ready();
    let qid = user_key(3).address();
    ex.decide(FrxAction::SetAiPresident { country: 3, qid: Some(qid) }, 0);
    ex.advance(frx::TIMELOCK_BLOCKS);
    let de = ex.s.country(3).unwrap().clone();
    assert_eq!((de.iso.as_str(), de.ai_president, de.version), ("DE", Some(qid), 2));
    assert_eq!(de.civ1_record().ai_president_qid, Some(qid));
    // The identity can't pause pools or vote.
    ex.reject(&user_key(3), TxPayload::PausePool { asset: usdc() }, "only validators");
    let p = FrxProposal { action: FrxAction::SetCountryStatus { country: 3, status: Status::Active }, nonce: 0 };
    ex.reject(&user_key(3), TxPayload::VoteFrx { proposal: p }, "only validators");
}

#[test]
fn the_oracle_tracks_the_time_weighted_price() {
    let mut ex = ready();
    let p0 = ex.s.frx_pools[&usdc()].clone();
    ex.ok(&user_key(1), swap(usdc(), TsrqForAsset, 50 * UNIT, 1));
    ex.end_block();
    ex.now += HOUR_MS;
    ex.end_block();
    let p = ex.s.frx_pools[&usdc()].clone();
    assert!(p.oracle.time_ms > p0.oracle.time_ms);
    assert!(p.observations.len() >= 2, "an hourly observation was recorded");
    let reserves = ex.s.pools[&usdc()].reserves();
    let (asset_per_tsrq, _, window) = p.twap(reserves, ex.now, HOUR_MS).unwrap();
    let spot = reserves.asset as f64 / reserves.tsrq as f64;
    let avg = asset_per_tsrq as f64 / (1u128 << 64) as f64;
    assert!(window >= HOUR_MS);
    assert!((avg - spot).abs() / spot < 0.01, "an hour at the new price: avg {avg}, spot {spot}");
}

#[test]
fn a_vault_shortfall_pauses_the_pool_it_affects() {
    let mut ex = ready();
    // Simulate a bug that lets a pool's books claim more than the vault holds.
    ex.s.pools.get_mut(&eurc()).unwrap().asset_reserve += 1;
    let h = ex.s.height + 1;
    ex.s.finish_block(h, ex.now, validator_key(0).address(), None);
    assert_eq!(ex.status(eurc()), Status::Paused);
    assert_eq!(ex.status(usdc()), Status::Active, "other pools keep trading");
}

/// Randomised blocks of swaps, routes, deposits and withdrawals from several users, with pauses and
/// reopenings: every rejected transaction leaves the state untouched, and every invariant holds
/// after every block.
#[test]
fn randomised_routing_keeps_every_invariant() {
    let mut ex = ready();
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let assets = [usdc(), eurc()];
    let (mut nonce, mut filled, mut rejected, mut routes) = (0, 0, 0, 0);
    for _ in 0..150 {
        routes += ex.s.route_legs.len();
        for _ in 0..1 + next(6) {
            let who = user_key(1 + next(3) as usize);
            let a = assets[next(2) as usize];
            let b = assets[1 - (a == eurc()) as usize];
            let before = ex.s.clone();
            let r = match next(8) {
                0 => ex.send(&who, swap(a, TsrqForAsset, 1 + next(3 * UNIT), 0)),
                1 => ex.send(&who, swap(a, AssetForTsrq, 1 + next(3 * U), 0)),
                2 | 3 => ex.send(&who, route(Token::Asset(a), Token::Asset(b), 1 + next(3 * U), next(2) * next(3 * U))),
                4 => ex.send(&who, route(Token::Tsrq, Token::Asset(a), 1 + next(UNIT), 0)),
                5 => ex.send(&who, TxPayload::AddLiquidity { asset: a, tsrq: next(UNIT), asset_amount: next(U), min_shares: 0 }),
                6 => {
                    let held = ex.s.lp_shares(&who.address(), &a);
                    ex.send(&who, TxPayload::RemoveLiquidity { asset: a, shares: next(held + 2), min_tsrq: 0, min_asset: 0 })
                }
                _ if next(4) == 0 => ex.send(&validator_key(next(4) as usize), TxPayload::PausePool { asset: a }),
                _ => Ok(()),
            };
            match r {
                Ok(()) => filled += 1,
                Err(e) => {
                    assert_eq!(ex.s, before, "a rejected transaction ({e}) changed the state");
                    rejected += 1;
                }
            }
        }
        // Reopen paused pools now and then, straight through the timelock.
        if next(5) == 0 {
            for a in assets {
                if ex.status(a) == Status::Paused {
                    nonce += 1;
                    ex.decide(FrxAction::SetPoolStatus { asset: a, status: Status::Active }, nonce);
                }
            }
            ex.advance(frx::TIMELOCK_BLOCKS);
        } else {
            ex.end_block();
        }
        if next(10) == 0 {
            ex.now += HOUR_MS;
        }
    }
    assert!(filled >= 200 && rejected >= 20 && routes >= 20, "accepted {filled}, rejected {rejected}, route legs {routes}");
    let restored = State::decode_snapshot(&ex.s.encode_snapshot()).unwrap();
    assert_eq!(restored, ex.s, "route legs waiting between blocks survive a snapshot");
}
