//! Remembering signatures that verified (`crypto::memo`), and checking a block's signatures on
//! all cores before executing it (`crypto::verify_all`), exist only to save time. This file
//! checks that they change nothing else: the same blocks give the same state and the same
//! refusals with remembering off, on and cold, and on and warm.
//!
//! One test function on purpose: the switch is process-wide, and each test file is its own process.

mod common;
use common::*;

use civ1_core::chain::{Chain, FinalizedBlock};
use civ1_core::consensus::{CommitCertificate, Vote, VoteKind};
use civ1_core::crypto::{self, memo, Hash32, Keypair};
use civ1_core::types::{
    evidence_hash, Block, ContributionEvent, EnrollmentPayload, HeartbeatPayload, NodeClass, NodeHealth, ResourceClass, SignedTx, Transaction, TxPayload,
};

fn tx(key: &Keypair, nonce: u64, payload: TxPayload) -> SignedTx {
    Transaction { chain_id: CHAIN_ID.into(), sender_public_key: key.public().clone(), nonce, fee: 10, payload }.sign(key)
}

fn enroll(operator: &Keypair, node: &Keypair, nonce: u64) -> SignedTx {
    let p = EnrollmentPayload {
        chain_id: CHAIN_ID.into(),
        operator: operator.address(),
        node_id: node.address(),
        resource: ResourceClass::Sensor,
        capability: "field-sensor:v1".into(),
        node_class: NodeClass::Member,
        simulated: true,
    };
    let payload = TxPayload::EnrollNode {
        node_public_key: node.public().clone(),
        resource: p.resource,
        capability: p.capability.clone(),
        node_class: p.node_class,
        simulated: true,
        node_signature: p.sign_by_node(node),
    };
    tx(operator, nonce, payload)
}

fn certify(block: Block) -> FinalizedBlock {
    let hash = block.hash();
    let precommits = (0..3).map(|i| Vote::new(&validator_key(i), CHAIN_ID, VoteKind::Precommit, block.header.height, 0, Some(hash))).collect();
    FinalizedBlock { cert: CommitCertificate { height: block.header.height, round: 0, block_hash: hash, precommits }, block }
}

/// A chain at genesis, as validator 0 would run it, with its clock at `now`.
fn fresh(now: u64) -> Chain {
    let mut c = Chain::new(genesis(4), validator_key(0).address()).unwrap();
    c.now_ms = now;
    c
}

/// Admit `txs` and build, certify and apply the block holding them.
fn produce(chain: &mut Chain, txs: &[SignedTx], now: u64) -> FinalizedBlock {
    chain.now_ms = now;
    for t in txs {
        chain.submit_tx(t.clone()).unwrap();
    }
    let block = chain.build(chain.height() + 1, chain.last_commit());
    assert_eq!(block.txs.len(), txs.len(), "every transaction is included");
    let fb = certify(block);
    chain.apply_finalized(fb.clone()).unwrap();
    fb
}

/// Replay `blocks` on a fresh chain and return the state root after each, then what the chain
/// says to each of `bad`, offered as its next block.
fn replay(blocks: &[FinalizedBlock], bad: &[Block], now: u64) -> (Vec<Hash32>, Vec<String>) {
    let mut c = fresh(now);
    let roots = blocks
        .iter()
        .map(|fb| {
            c.apply_finalized(fb.clone()).unwrap();
            c.state.state_root()
        })
        .collect();
    (roots, bad.iter().map(|b| c.validate(b).unwrap_err()).collect())
}

#[test]
fn remembering_signatures_never_changes_what_a_block_does() {
    let (operator, relayer, other) = (user_key(0), user_key(1), user_key(2));
    let node = Keypair::from_seed([201; 32]);
    let (t1, t2, t3) = (GENESIS_TIME + 1_000, GENESIS_TIME + 2_000, GENESIS_TIME + 3_000);

    // Block 1 enrols a node. Block 2 holds every kind of signature a block can carry: plain
    // transactions, a node-signed heartbeat and a node-signed contribution.
    let mut author = fresh(t1);
    let b1 = produce(&mut author, &[enroll(&operator, &node, 0)], t1);
    let hb = HeartbeatPayload {
        chain_id: CHAIN_ID.into(),
        node_id: node.address(),
        sequence: 1,
        timestamp_ms: t2,
        lease_duration_ms: 60_000,
        health: NodeHealth::Healthy,
    };
    let ev = ContributionEvent {
        node_id: node.address(),
        sequence: 1,
        resource: ResourceClass::Sensor,
        started_at_ms: t2 - 500,
        ended_at_ms: t2,
        quantity: 4,
        unit: "sample-batch".into(),
        evidence_hash: evidence_hash(b"raw evidence"),
        policy_version: 1,
        observation: None,
    };
    let block2 = vec![
        tx(&operator, 1, TxPayload::Heartbeat { heartbeat: hb.clone(), node_signature: hb.sign(&node) }),
        tx(&relayer, 0, TxPayload::SubmitContribution { event: ev.clone(), node_signature: ev.sign(CHAIN_ID, &node) }),
        tx(&other, 0, TxPayload::Transfer { to: relayer.address(), amount: 5 }),
        tx(&relayer, 1, TxPayload::Transfer { to: other.address(), amount: 7 }),
    ];
    let b2 = produce(&mut author, &block2, t2);
    let blocks = [b1, b2];

    // Blocks a validator must refuse as block 3. Each is built honestly and then given one bad
    // signature. The first two carry a signature that is perfectly valid, and so is remembered
    // from above, but for other bytes: remembering must not let it stand in here.
    author.now_ms = t3;
    let good = tx(&other, 1, TxPayload::Transfer { to: relayer.address(), amount: 1 });
    author.submit_tx(good.clone()).unwrap();
    let hb2 = HeartbeatPayload { sequence: 2, timestamp_ms: t3, ..hb.clone() };
    let beat2 = tx(&operator, 2, TxPayload::Heartbeat { heartbeat: hb2.clone(), node_signature: hb2.sign(&node) });
    author.submit_tx(beat2.clone()).unwrap();
    let template = author.build(3, author.last_commit());
    assert_eq!(template.txs, vec![good.clone(), beat2.clone()]);
    let with = |txs: Vec<SignedTx>| {
        // The header commits to the forged list, so only the signature is at fault.
        let mut b = template.clone();
        b.header.tx_root = civ1_core::types::tx_root(&txs);
        b.txs = txs;
        b
    };
    let borrowed_signature = SignedTx { tx: good.tx.clone(), signature: blocks[1].block.txs[2].signature.clone() };
    let borrowed_node_signature = tx(&operator, 2, TxPayload::Heartbeat { heartbeat: hb2.clone(), node_signature: hb.sign(&node) });
    let mut flipped = good.clone();
    flipped.signature.0[11] ^= 4;
    let bad = [with(vec![borrowed_signature, beat2.clone()]), with(vec![good.clone(), borrowed_node_signature]), with(vec![flipped, beat2.clone()])];

    // 1. Remembering off: what the chain does when every check is made every time.
    memo::set_enabled(false);
    memo::clear(); // building the blocks above remembered their signatures
    let plain = replay(&blocks, &bad, t3);
    assert_eq!(memo::len(), 0, "nothing is remembered while it is off");
    assert_eq!(plain.1, ["tx failed: invalid signature", "tx failed: heartbeat signature invalid", "tx failed: invalid signature"]);

    // 2. On, and cold: a node that has never seen these transactions (catching up, or replaying
    //    its log). The signatures are checked on all cores first.
    memo::set_enabled(true);
    memo::clear();
    assert_eq!(replay(&blocks, &bad, t3), plain, "cold");
    let remembered = memo::len();
    assert!(remembered > 0);

    // 3. On, and warm: everything valid above is already remembered.
    assert_eq!(replay(&blocks, &bad, t3), plain, "warm");
    assert_eq!(memo::len(), remembered, "a second pass meets nothing new, and remembers none of the forgeries");

    // The list of signatures checked ahead of a block is the list the handlers check. If a
    // handler's signed bytes change and `State::signature_jobs` does not follow, executing the
    // block has to check something the list did not cover, and this count goes up.
    memo::clear();
    let mut c = fresh(t3);
    c.apply_finalized(blocks[0].clone()).unwrap();
    let jobs = c.state.signature_jobs(&blocks[1].block.txs);
    assert_eq!(jobs.len(), 6, "four transaction signatures and two node signatures");
    for j in &jobs {
        assert!(crypto::verify(j.public_key, j.context, &j.message, j.signature));
    }
    let before = memo::len();
    let mut s = c.state.clone();
    s.begin_block(2);
    for t in &blocks[1].block.txs {
        s.apply_tx(t, t2, 2).unwrap();
    }
    assert_eq!(memo::len(), before, "executing the block checked no signature the list had missed");
}
