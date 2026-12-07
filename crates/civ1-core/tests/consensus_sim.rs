//! Consensus safety and liveness under simulated asynchrony, crashes, partitions and a
//! Byzantine (equivocating) validator. Every run uses real ML-DSA signatures and full block
//! re-execution on every replica.

mod common;
use common::{genesis, user_key, validator_key, Sim, CHAIN_ID};

use civ1_core::chain::Chain;
use civ1_core::consensus::{Proposal, ValidatorSet};

#[test]
fn four_validators_finalize_and_agree() {
    let mut sim = Sim::new(4, 7);
    sim.max_delay = 80;
    sim.start();
    assert!(sim.run_until(120_000, |s| s.min_height(false) >= 15), "no progress");
    sim.assert_no_fork();
    let roots: Vec<_> = sim.nodes.iter().map(|n| n.chain.block(15).unwrap().block.header.state_root).collect();
    assert!(roots.windows(2).all(|w| w[0] == w[1]));
}

#[test]
fn survives_message_loss_and_reordering() {
    let mut sim = Sim::new(4, 99);
    sim.max_delay = 400; // heavy reordering relative to timeouts
    sim.drop_per_mille = 100; // 10% of messages lost
    sim.start();
    assert!(sim.run_until(600_000, |s| s.min_height(false) >= 8), "no progress under loss");
    sim.assert_no_fork();
}

#[test]
fn tolerates_one_crashed_validator() {
    let mut sim = Sim::new(4, 3);
    sim.offline.insert(2);
    sim.start();
    assert!(sim.run_until(300_000, |s| s.min_height(false) >= 8), "3 of 4 must keep finalising");
    sim.assert_no_fork();
    assert_eq!(sim.nodes[2].chain.height(), 0);
}

/// Regression: proposer slots used to be contiguous per validator and advance by one per round,
/// so a crashed validator stayed "proposer" for up to `power` consecutive rounds, and the number of
/// wasted rounds grew by one every height. With one of four equal validators down, a round should
/// fail about a quarter of the time, not for a whole run of rounds.
#[test]
fn a_crashed_validator_costs_few_rounds() {
    let mut sim = Sim::new(4, 5);
    sim.offline.insert(3);
    sim.start();
    assert!(sim.run_until(1_200_000, |s| s.min_height(false) >= 40), "3 of 4 must keep finalising");
    sim.assert_no_fork();
    let rounds: Vec<u32> = (1..=40).map(|h| sim.nodes[0].chain.block(h).unwrap().cert.round).collect();
    let (max, total) = (*rounds.iter().max().unwrap(), rounds.iter().sum::<u32>());
    // Expected wasted rounds ≈ 40 × (1/4)/(3/4) ≈ 13; a run of ≥4 dead proposers is rare.
    assert!(max <= 4 && total <= 30, "commit rounds per height: {rounds:?}");
}

/// Regression: Tendermint re-proposes the earlier round's *valid* block unchanged, so a
/// re-proposal's header names the validator who built it, not the current proposer. Rejecting
/// that made every locked validator's re-proposal invalid and stalled heights under a Byzantine
/// proposer (randomized sweep, seed 2).
#[test]
fn re_proposals_may_carry_another_validators_block() {
    let g = genesis(4);
    let vset = g.validator_set().unwrap();
    let height = 1;
    let (builder, round) = (0..4).flat_map(|b| (1..50u32).map(move |r| (b, r))).find(|&(b, r)| vset.proposer(height, r) != validator_key(b).address()).unwrap();
    let proposer_idx = (0..4).find(|&i| validator_key(i).address() == vset.proposer(height, round)).unwrap();
    let mut chain = Chain::new(g.clone(), validator_key(builder).address()).unwrap();
    let block = chain.build(height, None);
    let key = validator_key(proposer_idx);

    assert!(Proposal::new(&key, CHAIN_ID, height, round, Some(0), block.clone()).verify(CHAIN_ID, &vset), "valid-block re-proposal");
    assert!(!Proposal::new(&key, CHAIN_ID, height, round, None, block.clone()).verify(CHAIN_ID, &vset), "a fresh block must be the proposer's own");
    let mut outsider = Chain::new(g, user_key(0).address()).unwrap();
    let foreign = outsider.build(height, None);
    assert!(!Proposal::new(&key, CHAIN_ID, height, round, Some(0), foreign).verify(CHAIN_ID, &vset), "builder must be a validator");
    assert!(!Proposal::new(&validator_key(builder), CHAIN_ID, height, round, Some(0), block).verify(CHAIN_ID, &vset), "signer must be the round's proposer");
}

#[test]
fn halts_without_quorum_then_recovers() {
    let mut sim = Sim::new(4, 5);
    sim.offline.insert(1);
    sim.offline.insert(3);
    sim.start();
    // 2 of 4 (50% power) is below the >2/3 quorum: no block may be finalised.
    assert!(!sim.run_until(60_000, |s| s.min_height(false) >= 1));
    assert!(sim.committed.is_empty(), "committed without quorum");
    sim.revive(1);
    assert!(sim.run_until(300_000, |s| s.min_height(false) >= 5), "no recovery after quorum restored");
    sim.assert_no_fork();
}

#[test]
fn crashed_validator_catches_up_via_certified_sync() {
    let mut sim = Sim::new(4, 11);
    sim.start();
    assert!(sim.run_until(120_000, |s| s.min_height(false) >= 3));
    sim.offline.insert(0);
    assert!(sim.run_until(300_000, |s| s.min_height(false) >= 10));
    sim.revive(0);
    assert!(sim.run_until(300_000, |s| s.nodes[0].chain.height() >= 12 && s.min_height(false) >= 12));
    sim.assert_no_fork();
}

#[test]
fn network_partition_cannot_fork() {
    let mut sim = Sim::new(4, 21);
    for a in [0, 1] {
        for b in [2, 3] {
            sim.cut.insert((a, b));
            sim.cut.insert((b, a));
        }
    }
    sim.start();
    assert!(!sim.run_until(60_000, |s| s.min_height(false) >= 1), "a 2/2 split must not finalise");
    sim.cut.clear();
    assert!(sim.run_until(600_000, |s| s.min_height(false) >= 5), "no progress after heal");
    sim.assert_no_fork();
}

#[test]
fn byzantine_equivocator_cannot_fork_and_is_detected() {
    let mut sim = Sim::new(4, 42);
    sim.byzantine.insert(1);
    sim.start();
    assert!(sim.run_until(600_000, |s| s.min_height(true) >= 10), "honest validators must keep finalising");
    // Detection gets its own bound instead of sharing the first ten heights. An honest validator
    // sees both conflicting votes most reliably at a height the equivocator proposes, and the
    // proposer schedule is a hash of height and round: it moves whenever a hash domain changes,
    // whatever the seed. (With seed 42 the first such height is 12.)
    let detected = |s: &Sim| s.nodes.iter().enumerate().filter(|(i, _)| *i != 1).map(|(_, n)| n.evidence).sum::<usize>();
    assert!(sim.run_until(600_000, |s| detected(s) > 0 || s.min_height(true) >= 40), "honest validators must keep finalising");
    sim.assert_no_fork();
    assert!(detected(&sim) > 0, "equivocation evidence should be raised within 40 heights");
}

#[test]
fn randomized_adversarial_sweep() {
    let seeds: Vec<u64> = std::env::var("SEEDS").map(|v| v.split(',').map(|x| x.parse().unwrap()).collect()).unwrap_or((1..=8).collect());
    let deadline: u64 = std::env::var("DEADLINE").map(|v| v.parse().unwrap()).unwrap_or(900_000);
    for seed in seeds {
        let mut sim = Sim::new(4, seed * 7919);
        sim.byzantine.insert((seed % 4) as usize);
        sim.drop_per_mille = 50;
        sim.max_delay = 1 + seed * 40;
        sim.start();
        let ok = sim.run_until(deadline, |s| s.min_height(true) >= 5);
        if !ok {
            for n in &sim.nodes {
                eprintln!("  {}", n.engine.summary());
            }
        }
        assert!(ok, "seed {seed}: no progress");
        sim.assert_no_fork();
    }
}

#[test]
fn quorum_calculation_handles_maximum_total_voting_power() {
    let first = validator_key(0);
    let second = validator_key(1);
    let total = u64::MAX;
    let first_power = total / 2;
    let second_power = total - first_power;
    let validators = ValidatorSet::new(vec![(first.public().clone(), first_power), (second.public().clone(), second_power)]).unwrap();

    assert_eq!(validators.total_power(), total);
    assert_eq!(validators.quorum(), ((total as u128 * 2) / 3 + 1) as u64);
}
