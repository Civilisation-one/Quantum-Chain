//! On-disk state snapshots: an exact round trip, resuming from a snapshot gives the same chain
//! as full replay, and a corrupt, stale or foreign snapshot is refused.

mod common;
use common::*;

use tessarq_core::chain::{Chain, FinalizedBlock};
use tessarq_core::crypto::Keypair;
use tessarq_core::state::{State, SNAPSHOT_FORMAT};
use tessarq_core::types::{SignedTx, Transaction, TxPayload};

fn transfer(from: &Keypair, nonce: u64, to: &Keypair, amount: u64) -> SignedTx {
    Transaction {
        chain_id: CHAIN_ID.into(),
        sender_public_key: from.public().clone(),
        nonce,
        fee: 10,
        payload: TxPayload::Transfer { to: to.address(), amount },
    }
    .sign(from)
}

/// A finalised history of `height` blocks with transfers (and so fee splits and burns) in it.
fn history(seed: u64, height: u64) -> Vec<FinalizedBlock> {
    let mut sim = Sim::new(4, seed);
    sim.start();
    for nonce in 0..6 {
        sim.submit_all(&transfer(&user_key(0), nonce, &user_key(1 + nonce as usize % 3), 1_000 + seed));
    }
    assert!(sim.run_until(120_000, |s| s.min_height(false) >= height), "sim stalled");
    let chain = &sim.nodes[0].chain;
    assert!(chain.blocks.iter().any(|b| !b.block.txs.is_empty()), "history should include transactions");
    chain.blocks[..height as usize].to_vec()
}

/// A block list as `Chain::restore` streams it.
fn ok(blocks: Vec<FinalizedBlock>) -> impl Iterator<Item = Result<FinalizedBlock, String>> {
    blocks.into_iter().map(Ok)
}

fn replayed(blocks: &[FinalizedBlock]) -> Chain {
    let mut c = Chain::new(genesis(4), validator_key(0).address()).unwrap();
    for fb in blocks {
        c.apply_finalized(fb.clone()).unwrap();
    }
    c
}

#[test]
fn snapshot_round_trip_is_exact() {
    let chain = replayed(&history(1, 6));
    let bytes = chain.state.encode_snapshot();
    let back = State::decode_snapshot(&bytes).unwrap();
    assert_eq!(back, chain.state);
    assert_eq!(back.state_root(), chain.state.state_root());
    assert_eq!(back.state_root(), back.state_root_from_scratch());
    assert_eq!(back.encode_snapshot(), bytes, "encoding is canonical");
}

#[test]
fn resuming_from_a_snapshot_matches_full_replay() {
    let blocks = history(2, 8);
    let full = replayed(&blocks);
    for k in [0usize, 1, 4, 8] {
        let snap = replayed(&blocks[..k]).state.encode_snapshot();
        let mut c = Chain::new(genesis(4), validator_key(0).address()).unwrap();
        c.restore(State::decode_snapshot(&snap).unwrap(), ok(blocks[..k].to_vec())).unwrap();
        for fb in &blocks[k..] {
            c.apply_finalized(fb.clone()).unwrap();
        }
        assert_eq!(c.state, full.state, "snapshot at height {k}");
        assert_eq!(c.blocks, full.blocks);
        assert_eq!(c.last_commit(), full.last_commit());
    }
}

#[test]
fn corrupt_snapshots_are_refused() {
    let good = replayed(&history(3, 3)).state.encode_snapshot();

    let mut flipped = good.clone();
    *flipped.last_mut().unwrap() ^= 1;
    assert!(State::decode_snapshot(&flipped).unwrap_err().contains("checksum"));

    let mut magic = good.clone();
    magic[0] ^= 1;
    assert!(State::decode_snapshot(&magic).is_err());

    let mut format = good.clone();
    format[8..12].copy_from_slice(&(SNAPSHOT_FORMAT + 1).to_le_bytes());
    assert!(State::decode_snapshot(&format).unwrap_err().contains("format"));

    assert!(State::decode_snapshot(&good[..good.len() - 1]).is_err());
    assert!(State::decode_snapshot(&good[..20]).is_err());
}

#[test]
fn restore_refuses_a_snapshot_that_does_not_match_the_log() {
    let blocks = history(4, 5);
    let other = history(5, 5); // same genesis, different transfers
    let snap = |b: &[FinalizedBlock]| State::decode_snapshot(&replayed(b).state.encode_snapshot()).unwrap();
    let fresh = || Chain::new(genesis(4), validator_key(0).address()).unwrap();

    // Height doesn't match the number of blocks.
    assert!(fresh().restore(snap(&blocks[..4]), ok(blocks[..3].to_vec())).is_err());
    assert!(fresh().restore(snap(&blocks[..3]), ok(blocks[..4].to_vec())).is_err());
    // Another history's state at the same height.
    assert!(fresh().restore(snap(&other[..5]), ok(blocks[..5].to_vec())).is_err());
    // Blocks that don't link.
    let mut spliced = blocks[..5].to_vec();
    spliced[2] = other[2].clone();
    assert!(fresh().restore(snap(&blocks[..5]), ok(spliced)).unwrap_err().contains("link"));
    // A certificate that doesn't verify.
    let mut forged = blocks[..5].to_vec();
    forged[4].cert.precommits.truncate(1);
    assert!(fresh().restore(snap(&blocks[..5]), ok(forged)).is_err());
    // Another chain.
    let mut g = genesis(4);
    g.chain_id = "another".into();
    assert!(Chain::new(g, validator_key(0).address()).unwrap().restore(snap(&blocks[..5]), ok(blocks[..5].to_vec())).is_err());
    // Only a fresh chain can be restored.
    let mut used = replayed(&blocks[..1]);
    assert!(used.restore(snap(&blocks[..1]), ok(blocks[..1].to_vec())).is_err());
    // The matching snapshot is accepted.
    fresh().restore(snap(&blocks[..5]), ok(blocks[..5].to_vec())).unwrap();
}

#[test]
fn keeping_only_recent_blocks_in_memory_changes_nothing_else() {
    let blocks = history(6, 8);
    let full = replayed(&blocks);

    // Replay with a 3-block window: same state and commit; old blocks are no longer held.
    let mut c = Chain::new(genesis(4), validator_key(0).address()).unwrap();
    c.keep_blocks = 3;
    for fb in &blocks {
        c.apply_finalized(fb.clone()).unwrap();
        assert!(c.blocks.len() <= 6, "memory is bounded");
    }
    assert_eq!(c.state, full.state);
    assert_eq!(c.last_commit(), full.last_commit());
    assert_eq!(c.block(8), full.block(8));
    assert_eq!(c.block(6), full.block(6));
    assert!(c.block(1).is_none());
    assert!(c.block(9).is_none());

    // Restore streams the log and keeps only the tail, then continues normally.
    let mut r = Chain::new(genesis(4), validator_key(0).address()).unwrap();
    r.keep_blocks = 2;
    r.restore(State::decode_snapshot(&replayed(&blocks[..6]).state.encode_snapshot()).unwrap(), ok(blocks[..6].to_vec())).unwrap();
    assert_eq!(r.blocks.len(), 2);
    assert!(r.block(4).is_none());
    assert_eq!(r.block(6), full.block(6));
    for fb in &blocks[6..] {
        r.apply_finalized(fb.clone()).unwrap();
    }
    assert_eq!(r.state, full.state);
    assert_eq!(r.block(8), full.block(8));

    // A read error while streaming aborts the restore and leaves the chain fresh.
    let mut e = Chain::new(genesis(4), validator_key(0).address()).unwrap();
    let stream = blocks[..3].iter().cloned().map(Ok).chain(std::iter::once(Err("disk read failed".to_string())));
    let snap = State::decode_snapshot(&replayed(&blocks[..4]).state.encode_snapshot()).unwrap();
    assert!(e.restore(snap, stream).unwrap_err().contains("disk read failed"));
    assert_eq!((e.height(), e.blocks.len()), (0, 0));
}
