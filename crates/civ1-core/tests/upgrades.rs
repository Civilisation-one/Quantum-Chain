//! Protocol versioning and height-scheduled upgrades: validator-quorum scheduling and
//! cancellation, activation at the exact height on every replica, header version enforcement,
//! and a clean halt (never a fork) for nodes whose binary can't run the new version.

mod common;
use common::*;

use civ1_core::chain::{Chain, FinalizedBlock, PROTOCOL_VERSION};
use civ1_core::consensus::{CommitCertificate, Vote, VoteKind};
use civ1_core::crypto::Keypair;
use civ1_core::genesis::Genesis;
use civ1_core::state::{State, TxError, GENESIS_PROTOCOL_VERSION};
use civ1_core::types::{Block, SignedTx, Transaction, TxPayload, UpgradePlan};

fn tx(key: &Keypair, nonce: u64, payload: TxPayload) -> SignedTx {
    Transaction { chain_id: CHAIN_ID.into(), sender_public_key: key.public().clone(), nonce, fee: 10, payload }.sign(key)
}

fn signal(v: usize, nonce: u64, plan: Option<UpgradePlan>) -> SignedTx {
    tx(&validator_key(v), nonce, TxPayload::SignalUpgrade { plan })
}

fn plan(version: u32, activation_height: u64) -> Option<UpgradePlan> {
    Some(UpgradePlan { version, activation_height })
}

fn genesis_with_lead(n: usize, lead: u64) -> Genesis {
    let mut g = genesis(n);
    g.params.min_upgrade_lead_blocks = lead;
    g
}

const T: u64 = GENESIS_TIME + 10_000;

#[test]
fn quorum_schedules_and_cancels_upgrades() {
    let mut s = State::from_genesis(&genesis(4)).unwrap();
    assert_eq!(s.protocol_version, GENESIS_PROTOCOL_VERSION);
    let lead = s.params.min_upgrade_lead_blocks;
    let good = plan(2, 1 + lead);

    let reject = |s: &mut State, t: SignedTx| {
        let before = s.clone();
        let r = s.apply_tx(&t, T, 1);
        assert!(matches!(r, Err(TxError::Rejected(_))), "{r:?}");
        assert_eq!(*s, before, "rejected signal must not change state");
    };
    reject(&mut s, tx(&user_key(0), 0, TxPayload::SignalUpgrade { plan: good })); // not a validator
    reject(&mut s, signal(0, 0, plan(3, 1 + lead))); // skips a version
    reject(&mut s, signal(0, 0, plan(1, 1 + lead))); // not an upgrade
    reject(&mut s, signal(0, 0, plan(2, lead))); // lead time too short
    reject(&mut s, signal(0, 0, None)); // nothing scheduled to cancel

    // 2 of 4 equal validators is not >2/3...
    s.apply_tx(&signal(0, 0, good), T, 1).unwrap();
    reject(&mut s, signal(0, 1, good)); // duplicate signal
    s.apply_tx(&signal(1, 0, good), T, 1).unwrap();
    assert_eq!(s.scheduled_upgrade, None);
    // ...a different target doesn't count toward it...
    s.apply_tx(&signal(2, 0, plan(2, 2 + lead)), T, 1).unwrap();
    assert_eq!(s.scheduled_upgrade, None);
    // ...but changing that vote to the same target reaches quorum.
    s.apply_tx(&signal(2, 1, good), T, 1).unwrap();
    assert_eq!(s.scheduled_upgrade, good);
    assert!(s.upgrade_signals.is_empty(), "signals are cleared once a decision is made");
    reject(&mut s, signal(3, 0, plan(2, 5 + lead))); // one upgrade at a time

    // A quorum can cancel before activation.
    for v in 0..3 {
        s.apply_tx(&signal(v, if v == 2 { 2 } else { 1 }, None), T, 2).unwrap();
    }
    assert_eq!(s.scheduled_upgrade, None);
    assert_eq!(s.protocol_version, 1);
}

#[test]
fn state_activates_at_exactly_the_scheduled_height() {
    let mut s = State::from_genesis(&genesis_with_lead(4, 2)).unwrap();
    for v in 0..3 {
        s.apply_tx(&signal(v, 0, plan(2, 5)), T, 1).unwrap();
    }
    assert_eq!(s.protocol_version_at(4), 1);
    assert_eq!(s.protocol_version_at(5), 2);
    s.begin_block(4);
    assert_eq!(s.protocol_version, 1);
    s.begin_block(5);
    assert_eq!((s.protocol_version, s.scheduled_upgrade), (2, None));
    assert!(s.require_protocol(2).is_ok() && s.require_protocol(3).is_err());
}

#[test]
fn version_2_prices_fees_by_transaction_size() {
    use civ1_core::economics::{self, UNIT};
    // A user with enough for size-based fees (moved from the early-operators bucket).
    let mut g = genesis_with_lead(4, 2);
    let rich = user_key(0).address();
    let top_up = UNIT;
    g.accounts.iter_mut().find(|a| a.address == economics::early_operators()).unwrap().balance -= top_up;
    g.accounts.iter_mut().find(|a| a.address == rich).unwrap().balance += top_up;
    let mut s = State::from_genesis(&g).unwrap();
    let pay = |nonce, fee| Transaction {
        chain_id: CHAIN_ID.into(),
        sender_public_key: user_key(0).public().clone(),
        nonce,
        fee,
        payload: TxPayload::Transfer { to: user_key(1).address(), amount: 1 },
    };

    // Version 1: the flat minimum.
    s.apply_tx(&pay(0, 10).sign(&user_key(0)), T, 1).unwrap();
    for v in 0..3 {
        s.apply_tx(&signal(v, 0, plan(2, 5)), T, 1).unwrap();
    }
    s.begin_block(5);
    assert_eq!(s.protocol_version, 2);

    // Version 2: ~0.001 TSRQ per KiB, so a ~5.3 KB transfer needs ~0.0052 TSRQ.
    let cheap = pay(1, 10).sign(&user_key(0));
    let size = borsh::object_length(&cheap).unwrap();
    let need = economics::min_fee(s.params.min_fee, 2, size);
    assert_eq!(need, (size as u64 * economics::FEE_PER_KIB_V2).div_ceil(1024));
    assert!(need > 5 * UNIT / 1000 && need < 6 * UNIT / 1000, "{need}");
    let before = s.clone();
    assert_eq!(s.apply_tx(&cheap, T, 5), Err(TxError::Fee(need)));
    assert_eq!(s, before, "a rejected fee leaves the state unchanged");
    assert_eq!(s.apply_tx(&pay(1, need - 1).sign(&user_key(0)), T, 5), Err(TxError::Fee(need)));

    // The client helper prices it exactly.
    let priced = pay(1, 0).sign_with_min_fee(&user_key(0), s.params.min_fee, 2);
    assert_eq!(priced.tx.fee, need);
    let balance = s.account(&rich).balance;
    s.apply_tx(&priced, T, 5).unwrap();
    assert_eq!(s.account(&rich).balance, balance - need - 1);
    assert_eq!(pay(2, 0).sign_with_min_fee(&user_key(0), s.params.min_fee, 1).tx.fee, 10, "version 1 keeps the flat minimum");
}

#[test]
fn version_3_moves_the_fee_split_to_21_13_66_at_activation() {
    use civ1_core::economics::{self, UNIT};
    // A chain whose genesis still has the earlier 30% platform share (as Testnet-0 does).
    let mut g = genesis_with_lead(4, 2);
    g.params.economics.platform_fee_bps = 3000;
    let mut s = State::from_genesis(&g).unwrap();
    // Scheduling by validator signals is covered above; here the upgrade is simply scheduled.
    s.protocol_version = 2;
    s.scheduled_upgrade = plan(3, 5);

    let platform = s.params.economics.platform;
    let pay = |s: &mut State, h: u64| {
        let before = s.account(&platform).balance;
        s.collected_fees = 1_000 * UNIT;
        s.finish_block(h, T, validator_key(0).address(), None);
        s.account(&platform).balance - before
    };
    s.begin_block(4);
    assert_eq!(s.params.economics.platform_fee_bps, 3000, "unchanged before the activation height");
    assert_eq!(pay(&mut s, 4), 300 * UNIT, "30% before");
    s.begin_block(5);
    assert_eq!((s.protocol_version, s.params.economics.platform_fee_bps), (3, economics::PLATFORM_FEE_BPS_V3));
    assert_eq!(pay(&mut s, 5), 210 * UNIT, "21% from the activation height on");
    assert_eq!(s.state_root(), s.state_root_from_scratch());
}

fn certify(block: Block) -> FinalizedBlock {
    let hash = block.hash();
    let precommits = (0..3).map(|i| Vote::new(&validator_key(i), CHAIN_ID, VoteKind::Precommit, block.header.height, 0, Some(hash))).collect();
    FinalizedBlock { cert: CommitCertificate { height: block.header.height, round: 0, block_hash: hash, precommits }, block }
}

/// Build the next block on `proposer` and finalise it on every chain in `all`.
fn advance(proposer: &mut Chain, all: &mut [&mut Chain]) -> Block {
    let h = proposer.height() + 1;
    proposer.now_ms = T + h * 1000;
    let block = proposer.build(h, proposer.last_commit());
    proposer.apply_finalized(certify(block.clone())).unwrap();
    for c in all.iter_mut() {
        c.apply_finalized(certify(block.clone())).unwrap();
    }
    block
}

#[test]
fn headers_carry_the_required_version_and_old_binaries_halt() {
    let g = genesis_with_lead(4, 2);
    let upgraded = |i: usize| {
        let mut c = Chain::new(g.clone(), validator_key(i).address()).unwrap();
        c.max_protocol_version = 2;
        c
    };
    let (mut proposer, mut replica) = (upgraded(0), upgraded(1));
    let mut old = Chain::new(g.clone(), validator_key(3).address()).unwrap();
    assert_eq!(old.max_protocol_version, PROTOCOL_VERSION);
    old.max_protocol_version = 1; // the previous release

    proposer.now_ms = T;
    for v in 0..3 {
        proposer.submit_tx(signal(v, 0, plan(2, 4))).unwrap();
    }
    let b1 = advance(&mut proposer, &mut [&mut replica, &mut old]);
    assert_eq!(b1.header.protocol_version, 1);
    assert_eq!(old.state.scheduled_upgrade, plan(2, 4), "every replica agrees on the schedule");
    advance(&mut proposer, &mut [&mut replica, &mut old]);
    assert!(old.upgrade_halt().is_none(), "block 3 still runs version 1");
    advance(&mut proposer, &mut [&mut replica, &mut old]);

    // Block 4 needs version 2: the old binary must stop, with an actionable reason.
    let reason = old.upgrade_halt().expect("old binary halts before block 4");
    assert!(reason.contains("block 4 requires protocol version 2") && reason.contains("supports up to 1"), "{reason}");
    assert!(replica.upgrade_halt().is_none());

    proposer.now_ms = T + 4000;
    let b4 = proposer.build(4, proposer.last_commit());
    assert_eq!(b4.header.protocol_version, 2);
    replica.now_ms = T + 4000;
    replica.validate(&b4).expect("upgraded replica accepts the version-2 block");
    old.now_ms = T + 4000;
    assert!(old.validate(&b4).unwrap_err().contains("supports up to 1"));

    // A version-2 height must not carry a version-1 header, e.g. one proposed by an old binary.
    old.max_protocol_version = 1;
    let from_old = old.build(4, old.last_commit());
    assert_eq!(from_old.header.protocol_version, 1);
    assert!(replica.validate(&from_old).unwrap_err().contains("requires 2"));
    let mut forged = b4.clone();
    forged.header.protocol_version = 1;
    assert!(replica.validate(&forged).is_err());

    replica.apply_finalized(certify(b4)).unwrap();
    assert_eq!(replica.state.protocol_version, 2);
    assert_eq!(replica.state.scheduled_upgrade, None);
}

#[test]
fn network_upgrades_without_forking_and_stragglers_halt() {
    let g = genesis_with_lead(4, 3);
    let mut sim = Sim::with_genesis(g, 41);
    for node in sim.nodes.iter_mut().take(3) {
        node.chain.max_protocol_version = 2;
    }
    sim.nodes[3].chain.max_protocol_version = 1; // the previous release
    sim.start();
    assert!(sim.run_until(60_000, |s| s.min_height(false) >= 2));
    let activation = sim.nodes[0].chain.height() + 8;
    for v in 0..3 {
        sim.submit_all(&signal(v, 0, plan(2, activation)));
    }
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.scheduled_upgrade.is_some() || n.chain.state.protocol_version == 2)));

    // Three upgraded validators (>2/3 of power) carry the chain across the boundary...
    assert!(sim.run_until(120_000, |s| (0..3).all(|i| s.nodes[i].chain.height() >= activation + 5)));
    sim.assert_no_fork();
    for node in sim.nodes.iter().take(3) {
        let c = &node.chain;
        assert_eq!(c.state.protocol_version, 2);
        assert_eq!(c.block(activation).unwrap().block.header.protocol_version, 2);
        assert_eq!(c.block(activation - 1).unwrap().block.header.protocol_version, 1);
    }
    // ...while the old binary stops exactly before the activation height.
    let old = &sim.nodes[3].chain;
    assert_eq!(old.height(), activation - 1);
    assert!(old.upgrade_halt().is_some());
}

#[test]
fn chain_halts_rather_than_forks_when_too_few_validators_upgrade() {
    let g = genesis_with_lead(4, 3);
    let mut sim = Sim::with_genesis(g, 43);
    for (i, node) in sim.nodes.iter_mut().enumerate() {
        node.chain.max_protocol_version = if i < 2 { 2 } else { 1 };
    }
    sim.start();
    assert!(sim.run_until(60_000, |s| s.min_height(false) >= 2));
    let activation = sim.nodes[0].chain.height() + 8;
    for v in 0..3 {
        sim.submit_all(&signal(v, 0, plan(2, activation)));
    }
    assert!(sim.run_until(120_000, |s| s.nodes.iter().all(|n| n.chain.height() >= activation - 1)));
    let _ = sim.run_until(30_000, |_| false);
    sim.assert_no_fork();
    assert!(sim.nodes.iter().all(|n| n.chain.height() == activation - 1), "no quorum can run version 2, so nothing past the boundary is final");
}
