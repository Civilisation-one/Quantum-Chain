//! Consensus safety and liveness under simulated asynchrony, crashes, partitions and a
//! Byzantine (equivocating) validator. Every run uses real ML-DSA signatures and full block
//! re-execution on every replica.

mod common;
use common::Sim;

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
    sim.assert_no_fork();
    let detected: usize = sim.nodes.iter().enumerate().filter(|(i, _)| *i != 1).map(|(_, n)| n.evidence).sum();
    assert!(detected > 0, "equivocation evidence should be raised");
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
