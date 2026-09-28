//! Protocol version 3: bridged assets and the committee bridge. Validator governance of the
//! committee and listings, deposits minted exactly once at the committee threshold, supply caps
//! and daily limits, withdrawals, pause and resume. After every step, each asset's supply must
//! equal the sum of its balances, and the incremental state root must equal a rebuild.

mod common;
use common::*;

use tessarq_core::bridge::{self, AssetId, BridgeAction, BridgeCommittee, BridgeProposal, EthAddress, DAY_MS};
use tessarq_core::crypto::Keypair;
use tessarq_core::economics::{self, UNIT};
use tessarq_core::genesis::Genesis;
use tessarq_core::state::{State, TxError};
use tessarq_core::types::{Transaction, TxPayload};

const T: u64 = GENESIS_TIME + 10_000;
const USDC_TOKEN: EthAddress = EthAddress([0x1c; 20]);
const SEPOLIA: u64 = 11155111;

fn member(i: usize) -> Keypair {
    Keypair::from_seed([150 + i as u8; 32])
}

/// Validators, users and five committee members, each with 10 TSRQ for size-based fees.
fn funded_genesis() -> Genesis {
    let mut g = genesis(4);
    let funded: Vec<_> = (0..4).map(|i| validator_key(i).address()).chain((0..4).map(|i| user_key(i).address())).collect();
    for a in g.accounts.iter_mut().filter(|a| funded.contains(&a.address)) {
        a.balance += 10 * UNIT;
    }
    let bucket = g.accounts.iter_mut().find(|a| a.address == economics::early_operators()).unwrap();
    bucket.balance -= 8 * 10 * UNIT + 5 * 10 * UNIT;
    for i in 0..5 {
        g.accounts.push(tessarq_core::genesis::GenesisAccount { address: member(i).address(), balance: 10 * UNIT, vesting: None });
    }
    g
}

fn v3() -> State {
    let mut s = State::from_genesis(&funded_genesis()).unwrap();
    s.protocol_version = 3;
    s
}

fn committee(members: &[usize], threshold: u16) -> BridgeCommittee {
    BridgeCommittee {
        members: members.iter().map(|&i| member(i).public().clone()).collect(),
        eth_signers: members.iter().map(|&i| EthAddress([0x40 + i as u8; 20])).collect(),
        threshold,
        eth_chain_id: SEPOLIA,
        vault: EthAddress([0xaa; 20]),
    }
}

fn usdc() -> AssetId {
    bridge::asset_id(SEPOLIA, &USDC_TOKEN)
}

/// Sign at the chain's minimum fee and apply at time `now`.
fn send(s: &mut State, key: &Keypair, payload: TxPayload, now: u64) -> Result<(), TxError> {
    let tx = Transaction { chain_id: CHAIN_ID.into(), sender_public_key: key.public().clone(), nonce: s.account(&key.address()).nonce, fee: 0, payload }
        .sign_with_min_fee(key, s.params.min_fee, s.protocol_version);
    let r = s.apply_tx(&tx, now, s.height + 1);
    check_invariants(s);
    r
}

fn ok(s: &mut State, key: &Keypair, payload: TxPayload) {
    send(s, key, payload, T).unwrap();
}

/// A rejected transaction must leave the state exactly as it was.
fn reject(s: &mut State, key: &Keypair, payload: TxPayload, now: u64, why: &str) {
    let before = s.clone();
    let r = send(s, key, payload, now);
    assert!(matches!(&r, Err(TxError::Rejected(m)) if m.contains(why)) || (why == "balance" && r == Err(TxError::Balance)), "expected '{why}', got {r:?}");
    assert_eq!(*s, before, "a rejected transaction changed the state ({why})");
}

fn check_invariants(s: &State) {
    for (id, a) in s.assets.iter() {
        let sum: u64 = s.asset_balances.values().filter(|b| b.asset == *id).map(|b| b.amount).sum();
        assert_eq!(sum, a.supply, "supply of {} doesn't match its balances", a.symbol);
        assert!(a.supply <= a.supply_cap);
    }
    assert!(s.asset_balances.values().all(|b| b.amount > 0), "zero balances are removed");
    assert_eq!(s.state_root(), s.state_root_from_scratch());
}

fn decide(s: &mut State, action: BridgeAction, nonce: u64) {
    let proposal = BridgeProposal { action, nonce };
    for v in 0..3 {
        ok(s, &validator_key(v), TxPayload::VoteBridge { proposal: proposal.clone() });
    }
    assert!(s.bridge_decided.contains_key(&proposal.id()));
}

fn list_usdc(s: &mut State, cap: u64, daily: u64) {
    decide(s, BridgeAction::ListAsset { symbol: "USDC".into(), decimals: 6, origin_token: USDC_TOKEN, supply_cap: cap, daily_limit: daily }, 0);
}

/// A bridge with members 0..5 (3 of 5) and USDC listed.
fn bridge_ready(cap: u64, daily: u64) -> State {
    let mut s = v3();
    decide(&mut s, BridgeAction::SetCommittee { committee: committee(&[0, 1, 2, 3, 4], 3) }, 0);
    list_usdc(&mut s, cap, daily);
    s
}

fn confirm(deposit_id: u64, to: &Keypair, amount: u64) -> TxPayload {
    TxPayload::ConfirmDeposit { asset: usdc(), deposit_id, to: to.address(), amount }
}

fn mint(s: &mut State, deposit_id: u64, to: &Keypair, amount: u64) {
    for m in 0..3 {
        ok(s, &member(m), confirm(deposit_id, to, amount));
    }
}

#[test]
fn bridge_transactions_need_protocol_3() {
    let mut s = State::from_genesis(&funded_genesis()).unwrap();
    s.protocol_version = 2;
    let later = "later protocol version";
    reject(&mut s, &user_key(0), TxPayload::TransferAsset { asset: usdc(), to: user_key(1).address(), amount: 1 }, T, later);
    reject(&mut s, &member(0), confirm(0, &user_key(0), 1), T, later);
    reject(&mut s, &user_key(0), TxPayload::Withdraw { asset: usdc(), amount: 1, eth_recipient: EthAddress([1; 20]) }, T, later);
    reject(&mut s, &member(0), TxPayload::PauseAsset { asset: usdc() }, T, later);
    let proposal = BridgeProposal { action: BridgeAction::SetCommittee { committee: committee(&[0, 1, 2], 2) }, nonce: 0 };
    reject(&mut s, &validator_key(0), TxPayload::VoteBridge { proposal }, T, later);
}

#[test]
fn validators_name_the_committee_and_list_assets() {
    let mut s = v3();
    let set = BridgeProposal { action: BridgeAction::SetCommittee { committee: committee(&[0, 1, 2, 3, 4], 3) }, nonce: 0 };
    reject(&mut s, &user_key(0), TxPayload::VoteBridge { proposal: set.clone() }, T, "only validators");
    let weak = BridgeProposal { action: BridgeAction::SetCommittee { committee: committee(&[0, 1, 2, 3, 4], 2) }, nonce: 0 };
    reject(&mut s, &validator_key(0), TxPayload::VoteBridge { proposal: weak }, T, "strict majority");
    let listing = BridgeAction::ListAsset { symbol: "USDC".into(), decimals: 6, origin_token: USDC_TOKEN, supply_cap: 1, daily_limit: 1 };
    reject(&mut s, &validator_key(0), TxPayload::VoteBridge { proposal: BridgeProposal { action: listing, nonce: 0 } }, T, "committee before listing");

    // 2 of 4 equal validators isn't >2/3; the third vote decides.
    ok(&mut s, &validator_key(0), TxPayload::VoteBridge { proposal: set.clone() });
    reject(&mut s, &validator_key(0), TxPayload::VoteBridge { proposal: set.clone() }, T, "already voted");
    ok(&mut s, &validator_key(1), TxPayload::VoteBridge { proposal: set.clone() });
    assert!(s.committee().is_none());
    ok(&mut s, &validator_key(2), TxPayload::VoteBridge { proposal: set.clone() });
    assert_eq!(s.committee(), Some(&committee(&[0, 1, 2, 3, 4], 3)));
    assert!(s.bridge_proposals.is_empty(), "votes are cleared once decided");
    reject(&mut s, &validator_key(3), TxPayload::VoteBridge { proposal: set }, T, "already decided");

    list_usdc(&mut s, 1_000_000, 500_000);
    let a = &s.assets[&usdc()];
    assert_eq!((a.symbol.as_str(), a.decimals, a.origin_chain_id, a.supply), ("USDC", 6, SEPOLIA, 0));
    let again = BridgeAction::ListAsset { symbol: "USDC".into(), decimals: 6, origin_token: USDC_TOKEN, supply_cap: 1, daily_limit: 1 };
    reject(&mut s, &validator_key(0), TxPayload::VoteBridge { proposal: BridgeProposal { action: again, nonce: 1 } }, T, "already listed");
    let bad_symbol = BridgeAction::ListAsset { symbol: "US DC".into(), decimals: 6, origin_token: EthAddress([2; 20]), supply_cap: 1, daily_limit: 1 };
    reject(&mut s, &validator_key(0), TxPayload::VoteBridge { proposal: BridgeProposal { action: bad_symbol, nonce: 0 } }, T, "symbol");
}

#[test]
fn a_deposit_mints_once_when_the_threshold_confirms_it() {
    let mut s = bridge_ready(1_000_000_000, 1_000_000_000);
    let alice = user_key(0);
    reject(&mut s, &user_key(1), confirm(7, &alice, 250), T, "only bridge committee members");

    ok(&mut s, &member(0), confirm(7, &alice, 250));
    reject(&mut s, &member(0), confirm(7, &alice, 250), T, "already confirmed");
    // A member confirming a different amount starts a separate claim that doesn't count here.
    ok(&mut s, &member(3), confirm(7, &alice, 999));
    ok(&mut s, &member(1), confirm(7, &alice, 250));
    assert_eq!(s.asset_balance(&alice.address(), &usdc()), 0, "2 of 5 is below the threshold");

    ok(&mut s, &member(2), confirm(7, &alice, 250));
    assert_eq!(s.asset_balance(&alice.address(), &usdc()), 250);
    assert_eq!(s.assets[&usdc()].supply, 250);
    let record = &s.deposits[&bridge::deposit_key(&EthAddress([0xaa; 20]), &usdc(), 7)];
    assert_eq!((record.to, record.amount), (alice.address(), 250));

    // Minted exactly once, whatever anyone confirms afterwards.
    reject(&mut s, &member(4), confirm(7, &alice, 250), T, "already minted");
    reject(&mut s, &member(4), confirm(7, &alice, 999), T, "already minted");
    reject(
        &mut s,
        &member(0),
        TxPayload::ConfirmDeposit { asset: bridge::asset_id(SEPOLIA, &EthAddress([9; 20])), deposit_id: 8, to: alice.address(), amount: 1 },
        T,
        "unknown asset",
    );
}

#[test]
fn supply_cap_and_daily_limits_bound_minting_and_withdrawals() {
    let mut s = bridge_ready(1_000, 600);
    let alice = user_key(0);
    mint(&mut s, 0, &alice, 400);

    // Today's mint limit is 600: 400 + 300 is over it, so the deciding confirmation is refused.
    ok(&mut s, &member(0), confirm(1, &alice, 300));
    ok(&mut s, &member(1), confirm(1, &alice, 300));
    reject(&mut s, &member(2), confirm(1, &alice, 300), T, "daily mint limit");
    // After 00:00 UTC it goes through.
    let tomorrow = T - T % DAY_MS + DAY_MS + 1;
    send(&mut s, &member(2), confirm(1, &alice, 300), tomorrow).unwrap();
    assert_eq!(s.assets[&usdc()].supply, 700);

    // The cap is 1,000 in total, whatever the day.
    for m in 0..2 {
        send(&mut s, &member(m), confirm(2, &alice, 301), tomorrow).unwrap();
    }
    reject(&mut s, &member(2), confirm(2, &alice, 301), tomorrow, "supply cap");

    // Withdrawals have their own daily limit (600).
    let out = EthAddress([0x77; 20]);
    send(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 550, eth_recipient: out }, tomorrow).unwrap();
    reject(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 100, eth_recipient: out }, tomorrow, "daily withdrawal limit");
    send(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 100, eth_recipient: out }, tomorrow + DAY_MS).unwrap();
    assert_eq!(s.assets[&usdc()].supply, 50);

    // Raising the limits takes a validator decision.
    decide(&mut s, BridgeAction::SetLimits { asset: usdc(), supply_cap: 5_000, daily_limit: 5_000 }, 0);
    assert_eq!((s.assets[&usdc()].supply_cap, s.assets[&usdc()].daily_limit), (5_000, 5_000));
}

#[test]
fn transfers_and_withdrawals_move_and_burn_the_asset() {
    let mut s = bridge_ready(1_000_000, 1_000_000);
    let (alice, bob) = (user_key(0), user_key(1));
    mint(&mut s, 0, &alice, 1_000);

    ok(&mut s, &alice, TxPayload::TransferAsset { asset: usdc(), to: bob.address(), amount: 300 });
    assert_eq!((s.asset_balance(&alice.address(), &usdc()), s.asset_balance(&bob.address(), &usdc())), (700, 300));
    reject(&mut s, &bob, TxPayload::TransferAsset { asset: usdc(), to: alice.address(), amount: 301 }, T, "balance");
    reject(&mut s, &bob, TxPayload::TransferAsset { asset: usdc(), to: alice.address(), amount: 0 }, T, "zero");
    ok(&mut s, &bob, TxPayload::TransferAsset { asset: usdc(), to: alice.address(), amount: 300 });
    assert!(s.asset_balances.len() == 1, "bob's emptied balance is removed from state");

    let out = EthAddress([0x77; 20]);
    reject(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 1, eth_recipient: EthAddress::ZERO }, T, "zero address");
    reject(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 1_001, eth_recipient: out }, T, "balance");
    ok(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 400, eth_recipient: out });
    ok(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 100, eth_recipient: out });
    let w0 = &s.withdrawals[&bridge::withdrawal_key(&usdc(), 0)];
    let w1 = &s.withdrawals[&bridge::withdrawal_key(&usdc(), 1)];
    assert_eq!((w0.amount, w0.eth_recipient, w0.from, w0.vault), (400, out, alice.address(), EthAddress([0xaa; 20])));
    assert_eq!((w1.id, w1.amount), (1, 100));
    assert_eq!(s.assets[&usdc()].supply, 500);
}

#[test]
fn one_member_can_pause_and_only_validators_can_resume() {
    let mut s = bridge_ready(1_000_000, 1_000_000);
    let alice = user_key(0);
    mint(&mut s, 0, &alice, 1_000);

    reject(&mut s, &user_key(1), TxPayload::PauseAsset { asset: usdc() }, T, "only bridge committee members");
    ok(&mut s, &member(4), TxPayload::PauseAsset { asset: usdc() });
    reject(&mut s, &member(3), TxPayload::PauseAsset { asset: usdc() }, T, "already paused");

    reject(&mut s, &member(0), confirm(1, &alice, 5), T, "paused");
    reject(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 5, eth_recipient: EthAddress([7; 20]) }, T, "paused");
    // Balances on Tessarq stay usable: nobody's funds are frozen by a pause.
    ok(&mut s, &alice, TxPayload::TransferAsset { asset: usdc(), to: user_key(1).address(), amount: 5 });

    decide(&mut s, BridgeAction::Unpause { asset: usdc() }, 0);
    assert!(!s.assets[&usdc()].paused);
    ok(&mut s, &alice, TxPayload::Withdraw { asset: usdc(), amount: 5, eth_recipient: EthAddress([7; 20]) });
    // Resuming again needs a new proposal (a new nonce), and only when paused.
    ok(&mut s, &member(0), TxPayload::PauseAsset { asset: usdc() });
    decide(&mut s, BridgeAction::Unpause { asset: usdc() }, 1);
}

#[test]
fn replacing_the_committee_voids_confirmations_from_removed_members() {
    let mut s = bridge_ready(1_000_000, 1_000_000);
    let alice = user_key(0);
    ok(&mut s, &member(0), confirm(3, &alice, 10));
    ok(&mut s, &member(1), confirm(3, &alice, 10));

    // Members 0 and 1 are replaced; the new committee is 2, 3, 4 (2 of 3).
    decide(&mut s, BridgeAction::SetCommittee { committee: committee(&[2, 3, 4], 2) }, 1);
    reject(&mut s, &member(0), confirm(4, &alice, 10), T, "only bridge committee members");
    ok(&mut s, &member(2), confirm(3, &alice, 10));
    assert_eq!(s.asset_balance(&alice.address(), &usdc()), 0, "old confirmations don't count toward the new threshold");
    ok(&mut s, &member(3), confirm(3, &alice, 10));
    assert_eq!(s.asset_balance(&alice.address(), &usdc()), 10);
}

#[test]
fn bridge_state_survives_a_snapshot() {
    let mut s = bridge_ready(1_000_000, 1_000_000);
    mint(&mut s, 0, &user_key(0), 1_000);
    ok(&mut s, &member(0), confirm(1, &user_key(1), 5));
    ok(&mut s, &user_key(0), TxPayload::Withdraw { asset: usdc(), amount: 10, eth_recipient: EthAddress([7; 20]) });
    let proposal = BridgeProposal { action: BridgeAction::SetLimits { asset: usdc(), supply_cap: 1, daily_limit: 1 }, nonce: 9 };
    ok(&mut s, &validator_key(0), TxPayload::VoteBridge { proposal });

    // Snapshots are taken between blocks, after the block's fees are split.
    s.finish_block(s.height + 1, T, validator_key(0).address(), None);
    let restored = State::decode_snapshot(&s.encode_snapshot()).unwrap();
    assert_eq!(restored, s);
    assert_eq!(restored.state_root(), s.state_root());
}
