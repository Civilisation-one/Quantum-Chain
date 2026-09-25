//! End-to-end DePIN lifecycle on a simulated 4-validator network, plus adversarial checks on
//! transactions, blocks, certificates and receipt proofs.

mod common;
use common::*;

use tessarq_core::chain::{Chain, NodeProof};
use tessarq_core::consensus::{CommitCertificate, Vote, VoteKind};
use tessarq_core::crypto::{Hash32, Keypair};
use tessarq_core::economics;
use tessarq_core::recogniser::{FieldLabel, FieldObservation};
use tessarq_core::state::{ContributionStatus, NodeStatus, State, TxError};
use tessarq_core::thinline::{EvidenceLabel, ExperimentRecord};
use tessarq_core::types::{
    evidence_hash, ContributionEvent, EnrollmentPayload, HeartbeatPayload, NodeClass, NodeHealth, ResourceClass, SignedTx, Transaction, TxPayload, Verdict,
};

fn tx(key: &Keypair, nonce: u64, payload: TxPayload) -> SignedTx {
    Transaction { chain_id: CHAIN_ID.into(), sender_public_key: key.public().clone(), nonce, fee: 10, payload }.sign(key)
}

fn enroll(operator: &Keypair, node: &Keypair, resource: ResourceClass, nonce: u64) -> SignedTx {
    enroll_as(operator, node, resource, NodeClass::Member, nonce)
}

fn enroll_as(operator: &Keypair, node: &Keypair, resource: ResourceClass, node_class: NodeClass, nonce: u64) -> SignedTx {
    let p = EnrollmentPayload {
        chain_id: CHAIN_ID.into(),
        operator: operator.address(),
        node_id: node.address(),
        resource,
        capability: "field-sensor:v1".into(),
        node_class,
        simulated: true,
    };
    tx(
        operator,
        nonce,
        TxPayload::EnrollNode {
            node_public_key: node.public().clone(),
            resource,
            capability: p.capability.clone(),
            node_class,
            simulated: true,
            node_signature: p.sign_by_node(node),
        },
    )
}

fn event(node: &Keypair, seq: u64, t: u64, observation: Option<FieldObservation>) -> ContributionEvent {
    ContributionEvent {
        node_id: node.address(),
        sequence: seq,
        resource: ResourceClass::Sensor,
        started_at_ms: t - 1000,
        ended_at_ms: t,
        quantity: 4,
        unit: "sample-batch".into(),
        evidence_hash: evidence_hash(format!("raw evidence {seq}").as_bytes()),
        policy_version: 1,
        observation,
    }
}

fn contribute(relayer: &Keypair, node: &Keypair, ev: &ContributionEvent, nonce: u64) -> SignedTx {
    tx(relayer, nonce, TxPayload::SubmitContribution { event: ev.clone(), node_signature: ev.sign(CHAIN_ID, node) })
}

fn symmetric_field() -> FieldObservation {
    FieldObservation {
        values: (0..33)
            .map(|i| {
                let x = (i as i64 - 16) * 62_500;
                1_000_000 - x * x / 1_000_000
            })
            .collect(),
    }
}

#[test]
fn contribution_is_quarantined_attested_rewarded_and_provable() {
    let mut sim = Sim::new(4, 17);
    sim.start();
    assert!(sim.run_until(60_000, |s| s.min_height(false) >= 2));

    let operator = user_key(0);
    let node = Keypair::from_seed([200; 32]);
    sim.submit_all(&enroll(&operator, &node, ResourceClass::Sensor, 0));
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.nodes.contains_key(&node.address()))));

    let ev = event(&node, 1, sim.now, Some(symmetric_field()));
    let event_id = ev.id(CHAIN_ID);
    sim.submit_all(&contribute(&operator, &node, &ev, 1));
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.contributions.contains_key(&event_id))));

    let rec = &sim.nodes[0].chain.state.contributions[&event_id];
    assert_eq!(rec.status, ContributionStatus::Quarantined, "self-attested claims start quarantined");
    assert_eq!(rec.assessment.as_ref().unwrap().label, FieldLabel::StableSymmetric);
    let balance_before = sim.nodes[0].chain.state.account(&operator.address()).balance;
    let pool_before = sim.nodes[0].chain.state.account(&economics::rewards_pool()).balance;

    // Two of four validators (20/40 power) is not a quorum...
    for v in 0..2 {
        sim.submit_all(&tx(&validator_key(v), 0, TxPayload::Attest { event_id, verdict: Verdict::Accept, label: EvidenceLabel::ReproducedResult }));
    }
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.contributions[&event_id].attestations.len() == 2)));
    assert_eq!(sim.nodes[0].chain.state.contributions[&event_id].status, ContributionStatus::Quarantined);

    // ...the third makes >2/3 and finalises with the most conservative label.
    sim.submit_all(&tx(&validator_key(2), 0, TxPayload::Attest { event_id, verdict: Verdict::Accept, label: EvidenceLabel::Preliminary }));
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.contributions[&event_id].status == ContributionStatus::Accepted)));
    sim.assert_no_fork();

    let chain = &sim.nodes[3].chain;
    let rec = &chain.state.contributions[&event_id];
    assert_eq!(rec.final_label, Some(EvidenceLabel::Preliminary));
    assert_eq!(rec.reward, 4 * 50);
    assert_eq!(chain.state.account(&operator.address()).balance, balance_before + 200);
    assert_eq!(chain.state.account(&economics::rewards_pool()).balance, pool_before - 200, "paid from the pool, not minted");

    // Light-client receipt verification from genesis alone.
    let g = genesis(4);
    let proof = chain.receipt_proof(&event_id).unwrap();
    proof.verify(&g).expect("receipt proof must verify");

    let mut forged = proof.clone();
    forged.record.reward = 1_000_000;
    assert!(forged.verify(&g).is_err(), "altered receipt must fail");
    let mut forged = proof.clone();
    forged.cert.precommits.truncate(2);
    assert!(forged.verify(&g).is_err(), "certificate without quorum must fail");
    let mut other = g.clone();
    other.validators[0].public_key = Keypair::from_seed([77; 32]).public().clone();
    assert!(proof.verify(&other).is_err(), "different validator set must fail");
}

#[test]
fn rejection_by_more_than_a_third_blocks_acceptance() {
    let mut sim = Sim::new(4, 23);
    sim.start();
    let operator = user_key(1);
    let node = Keypair::from_seed([201; 32]);
    sim.submit_all(&enroll(&operator, &node, ResourceClass::Sensor, 0));
    assert!(sim.run_until(60_000, |s| s.min_height(false) >= 1 && s.nodes.iter().all(|n| n.chain.state.nodes.contains_key(&node.address()))));
    let ev = event(&node, 1, sim.now, None);
    let id = ev.id(CHAIN_ID);
    sim.submit_all(&contribute(&operator, &node, &ev, 1));
    // Attestations are admitted only once the contribution they reference is on-chain.
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.contributions.contains_key(&id))));
    for v in 0..2 {
        sim.submit_all(&tx(&validator_key(v), 0, TxPayload::Attest { event_id: id, verdict: Verdict::Reject, label: EvidenceLabel::Rejected }));
    }
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.contributions.get(&id).is_some_and(|r| r.status == ContributionStatus::Rejected))));
    let rec = &sim.nodes[0].chain.state.contributions[&id];
    assert_eq!(rec.reward, 0);
    assert_eq!(rec.final_label, Some(EvidenceLabel::Rejected));
}

// ------------------------------------------------------------------ state-level adversarial

fn fresh_state() -> State {
    State::from_genesis(&genesis(4)).unwrap()
}

const T: u64 = GENESIS_TIME + 10_000;

fn enrolled() -> (State, Keypair, Keypair) {
    let mut s = fresh_state();
    let (op, node) = (user_key(0), Keypair::from_seed([210; 32]));
    s.apply_tx(&enroll(&op, &node, ResourceClass::Sensor, 0), T, 1).unwrap();
    (s, op, node)
}

#[test]
fn rejects_transaction_replay_forgery_and_bad_fees() {
    let mut s = fresh_state();
    let a = user_key(0);
    let t = tx(&a, 0, TxPayload::Transfer { to: user_key(1).address(), amount: 5 });
    s.apply_tx(&t, T, 1).unwrap();
    assert_eq!(s.apply_tx(&t, T, 1), Err(TxError::Nonce { expected: 1, got: 0 }), "replay");

    let mut forged = tx(&a, 1, TxPayload::Transfer { to: user_key(1).address(), amount: 5 });
    if let TxPayload::Transfer { amount, .. } = &mut forged.tx.payload {
        *amount = 900_000;
    }
    assert_eq!(s.apply_tx(&forged, T, 1), Err(TxError::Signature), "tampered payload");

    let mut wrong_chain = Transaction {
        chain_id: "other".into(),
        sender_public_key: a.public().clone(),
        nonce: 1,
        fee: 10,
        payload: TxPayload::Transfer { to: a.address(), amount: 1 },
    };
    assert_eq!(s.apply_tx(&wrong_chain.clone().sign(&a), T, 1), Err(TxError::ChainId));
    wrong_chain.chain_id = CHAIN_ID.into();
    wrong_chain.fee = 1;
    assert_eq!(s.apply_tx(&wrong_chain.sign(&a), T, 1), Err(TxError::Fee(10)));

    let broke = Keypair::from_seed([250; 32]);
    assert_eq!(s.apply_tx(&tx(&broke, 0, TxPayload::Transfer { to: a.address(), amount: 1 }), T, 1), Err(TxError::Balance));
    let before = s.clone();
    assert_eq!(s.apply_tx(&tx(&a, 1, TxPayload::Transfer { to: broke.address(), amount: 10_000_000 }), T, 1), Err(TxError::Balance));
    assert_eq!(s, before, "failed tx must not mutate state");
}

#[test]
fn enrollment_requires_node_key_and_is_unique() {
    let mut s = fresh_state();
    let (op, node, imposter) = (user_key(0), Keypair::from_seed([211; 32]), Keypair::from_seed([212; 32]));
    let p = EnrollmentPayload {
        chain_id: CHAIN_ID.into(),
        operator: op.address(),
        node_id: node.address(),
        resource: ResourceClass::Compute,
        capability: "gpu".into(),
        node_class: NodeClass::Member,
        simulated: false,
    };
    let payload = |node_class, simulated, signer: &Keypair| TxPayload::EnrollNode {
        node_public_key: node.public().clone(),
        resource: ResourceClass::Compute,
        capability: "gpu".into(),
        node_class,
        simulated,
        node_signature: p.sign_by_node(signer),
    };
    let bad = tx(&op, 0, payload(NodeClass::Member, false, &imposter));
    assert!(matches!(s.apply_tx(&bad, T, 1), Err(TxError::Rejected(_))), "operator cannot enroll a key it does not control");
    // The node signs its class and simulated flag: the operator can't change either.
    assert!(s.apply_tx(&tx(&op, 0, payload(NodeClass::Centre, false, &node)), T, 1).is_err(), "class the node didn't sign");
    assert!(s.apply_tx(&tx(&op, 0, payload(NodeClass::Member, true, &node)), T, 1).is_err(), "simulated flag the node didn't sign");
    s.apply_tx(&tx(&op, 0, payload(NodeClass::Member, false, &node)), T, 1).unwrap();
    assert_eq!((s.nodes[&node.address()].node_class, s.nodes[&node.address()].simulated), (NodeClass::Member, false));
    let mut s = fresh_state();
    s.apply_tx(&enroll(&op, &node, ResourceClass::Compute, 0), T, 1).unwrap();
    assert!(s.apply_tx(&enroll(&user_key(1), &node, ResourceClass::Compute, 0), T, 1).is_err(), "double enrollment");
}

#[test]
fn contribution_guards() {
    let (mut s, op, node) = enrolled();
    let ok = event(&node, 1, T, None);
    s.apply_tx(&contribute(&op, &node, &ok, 1), T, 2).unwrap();

    let reject = |s: &mut State, ev: &ContributionEvent, signer: &Keypair, nonce| {
        let before = s.clone();
        let r = s.apply_tx(&contribute(&op, signer, ev, nonce), T, 2);
        assert!(matches!(r, Err(TxError::Rejected(_))), "{r:?}");
        assert_eq!(*s, before);
    };
    reject(&mut s, &ok, &node, 2); // same event again
    reject(&mut s, &event(&node, 1, T, None), &node, 2); // sequence replay
    reject(&mut s, &event(&node, 2, T, None), &op, 2); // signed by the wrong key
    reject(&mut s, &event(&node, 2, T - 10 * 60 * 1000, None), &node, 2); // stale
    reject(&mut s, &event(&node, 2, T + 5 * 60 * 1000, None), &node, 2); // from the future
    let mut wrong_class = event(&node, 2, T, None);
    wrong_class.resource = ResourceClass::Compute;
    reject(&mut s, &wrong_class, &node, 2);
    let mut zero = event(&node, 2, T, None);
    zero.quantity = 0;
    reject(&mut s, &zero, &node, 2);
    let bad_obs = event(&node, 2, T, Some(FieldObservation { values: vec![1, 2] }));
    reject(&mut s, &bad_obs, &node, 2);

    // Revocation is operator-only and final.
    assert!(s.apply_tx(&tx(&user_key(1), 0, TxPayload::RevokeNode { node_id: node.address() }), T, 2).is_err());
    s.apply_tx(&tx(&op, 2, TxPayload::RevokeNode { node_id: node.address() }), T, 2).unwrap();
    reject(&mut s, &event(&node, 2, T, None), &node, 3);
}

fn heartbeat(node: &Keypair, seq: u64, t: u64, lease_ms: u64, health: NodeHealth) -> HeartbeatPayload {
    HeartbeatPayload { chain_id: CHAIN_ID.into(), node_id: node.address(), sequence: seq, timestamp_ms: t, lease_duration_ms: lease_ms, health }
}

fn beat(relayer: &Keypair, signer: &Keypair, hb: &HeartbeatPayload, nonce: u64) -> SignedTx {
    tx(relayer, nonce, TxPayload::Heartbeat { heartbeat: hb.clone(), node_signature: hb.sign(signer) })
}

#[test]
fn heartbeat_lease_drives_node_status() {
    let (mut s, op, node) = enrolled();
    let id = node.address();
    assert_eq!(s.nodes[&id].status_at(T), NodeStatus::Pending, "enrolled but never heard from");

    s.apply_tx(&beat(&op, &node, &heartbeat(&node, 1, T, 60_000, NodeHealth::Healthy), 1), T, 2).unwrap();
    let rec = s.nodes[&id].clone();
    assert_eq!(rec.heartbeat_sequence, 1);
    assert_eq!(rec.lease_expires_at_ms, Some(T + 60_000));
    assert!(rec.last_heartbeat_receipt.is_some());
    assert_eq!(rec.status_at(T), NodeStatus::Active);
    assert_eq!(rec.status_at(T + 60_000), NodeStatus::Active, "lease is inclusive of its expiry instant");
    assert_eq!(rec.status_at(T + 60_001), NodeStatus::Offline, "stale node loses active status");

    // A degraded report keeps the node live but not active; a third party may relay it.
    let t2 = T + 30_000;
    s.apply_tx(&beat(&user_key(1), &node, &heartbeat(&node, 2, t2, 60_000, NodeHealth::Degraded), 0), t2, 3).unwrap();
    assert_eq!(s.nodes[&id].status_at(t2 + 45_000), NodeStatus::Degraded, "renewal extended the lease");
    assert_ne!(s.nodes[&id].last_heartbeat_receipt, rec.last_heartbeat_receipt, "each heartbeat gets its own receipt");

    s.apply_tx(&tx(&op, 2, TxPayload::RevokeNode { node_id: id }), t2, 3).unwrap();
    assert_eq!(s.nodes[&id].status_at(t2), NodeStatus::Revoked, "revocation overrides a live lease");
}

#[test]
fn heartbeat_guards() {
    let (mut s, op, node) = enrolled();
    s.apply_tx(&beat(&op, &node, &heartbeat(&node, 1, T, 60_000, NodeHealth::Healthy), 1), T, 2).unwrap();

    let reject = |s: &mut State, hb: &HeartbeatPayload, signer: &Keypair| {
        let before = s.clone();
        let r = s.apply_tx(&beat(&op, signer, hb, 2), T, 2);
        assert!(matches!(r, Err(TxError::Rejected(_))), "{r:?}");
        assert_eq!(*s, before, "rejected heartbeat must not mutate state");
    };
    let (min_lease, max_lease) = (s.params.min_lease_ms, s.params.max_lease_ms);
    let ok = |seq| heartbeat(&node, seq, T, 60_000, NodeHealth::Healthy);
    reject(&mut s, &ok(1), &node); // replay
    reject(&mut s, &ok(3), &node); // sequence gap
    reject(&mut s, &ok(2), &op); // signed by the operator, not the node
    reject(&mut s, &HeartbeatPayload { chain_id: "other".into(), ..ok(2) }, &node); // cross-chain replay
    reject(&mut s, &HeartbeatPayload { timestamp_ms: T - 10 * 60 * 1000, ..ok(2) }, &node); // stale
    reject(&mut s, &HeartbeatPayload { timestamp_ms: T + 5 * 60 * 1000, ..ok(2) }, &node); // from the future
    reject(&mut s, &HeartbeatPayload { timestamp_ms: T - 1, ..ok(2) }, &node); // clock moved backwards
    reject(&mut s, &HeartbeatPayload { lease_duration_ms: min_lease - 1, ..ok(2) }, &node);
    reject(&mut s, &HeartbeatPayload { lease_duration_ms: max_lease + 1, ..ok(2) }, &node);
    let stranger = Keypair::from_seed([213; 32]);
    reject(&mut s, &heartbeat(&stranger, 1, T, 60_000, NodeHealth::Healthy), &stranger); // never enrolled

    s.apply_tx(&tx(&op, 2, TxPayload::RevokeNode { node_id: node.address() }), T, 2).unwrap();
    let before = s.clone();
    assert!(s.apply_tx(&beat(&op, &node, &ok(2), 3), T, 3).is_err(), "revoked node cannot renew its lease");
    assert_eq!(s, before);
}

#[test]
fn attestation_guards() {
    let (mut s, op, node) = enrolled();
    let ev = event(&node, 1, T, None);
    let id = ev.id(CHAIN_ID);
    s.apply_tx(&contribute(&op, &node, &ev, 1), T, 2).unwrap();
    let attest = |k: &Keypair, n, verdict, label| tx(k, n, TxPayload::Attest { event_id: id, verdict, label });

    assert!(s.apply_tx(&attest(&user_key(2), 0, Verdict::Accept, EvidenceLabel::ReproducedResult), T, 3).is_err(), "non-validator");
    assert!(s.apply_tx(&attest(&validator_key(0), 0, Verdict::Accept, EvidenceLabel::Speculative), T, 3).is_err(), "acceptance label too weak");
    assert!(s.apply_tx(&attest(&validator_key(0), 0, Verdict::Reject, EvidenceLabel::ReproducedResult), T, 3).is_err(), "inconsistent rejection");
    s.apply_tx(&attest(&validator_key(0), 0, Verdict::Accept, EvidenceLabel::ReproducedResult), T, 3).unwrap();
    assert!(s.apply_tx(&attest(&validator_key(0), 1, Verdict::Accept, EvidenceLabel::ReproducedResult), T, 3).is_err(), "double vote");
    let late = s.params.attestation_window_blocks + 10;
    assert!(s.apply_tx(&attest(&validator_key(1), 0, Verdict::Accept, EvidenceLabel::ReproducedResult), T, late).is_err(), "window closed");
}

#[test]
fn experiments_cannot_self_certify() {
    let mut s = fresh_state();
    let h = Hash32([1; 32]);
    let mut record = ExperimentRecord {
        hypothesis: h,
        model: h,
        data: h,
        constraints: h,
        procedure: h,
        result: h,
        uncertainty: h,
        provenance: h,
        source_commit: "2ac6846".into(),
        claimed_label: EvidenceLabel::EmpiricallySupported,
    };
    assert!(s.apply_tx(&tx(&user_key(0), 0, TxPayload::RecordExperiment { record: record.clone() }), T, 1).is_err());
    record.claimed_label = EvidenceLabel::Hypothetical;
    s.apply_tx(&tx(&user_key(0), 0, TxPayload::RecordExperiment { record: record.clone() }), T, 1).unwrap();
    assert!(s.apply_tx(&tx(&user_key(0), 1, TxPayload::RecordExperiment { record }), T, 1).is_err(), "duplicate");
    assert_eq!(s.experiments.len(), 1);
}

#[test]
fn mempool_refuses_transactions_that_would_fail() {
    let mut c = Chain::new(genesis(4), validator_key(0).address()).unwrap();
    c.now_ms = T;
    let (a, b) = (user_key(0), user_key(1));
    let pay = |nonce, amount| tx(&a, nonce, TxPayload::Transfer { to: b.address(), amount });

    assert_eq!(c.submit_tx(pay(0, 10_000_000)), Err(TxError::Balance), "overspend is refused, not queued");
    let (s, n) = (Keypair::from_seed([214; 32]), Keypair::from_seed([215; 32]));
    let ev = event(&n, 1, T, None);
    assert!(matches!(c.submit_tx(contribute(&s, &n, &ev, 0)), Err(TxError::Balance)), "unfunded relayer");
    let attest = tx(&a, 0, TxPayload::Attest { event_id: Hash32([3; 32]), verdict: Verdict::Accept, label: EvidenceLabel::ReproducedResult });
    assert_eq!(c.submit_tx(attest), Err(TxError::Rejected("attester is not a validator")));
    assert_eq!(c.mempool_len(), 0);

    // Consecutive nonces from one sender are admitted against the projected state...
    c.submit_tx(pay(0, 400_000)).unwrap();
    c.submit_tx(pay(1, 400_000)).unwrap();
    // ...which also catches an overspend that only the queued transactions make visible.
    assert_eq!(c.submit_tx(pay(2, 400_000)), Err(TxError::Balance));
    assert_eq!(c.submit_tx(pay(4, 1)), Err(TxError::Nonce { expected: 2, got: 4 }), "nonce gap");
    assert_eq!(c.submit_tx(pay(1, 5)), Err(TxError::Nonce { expected: 2, got: 1 }), "conflicts with a queued nonce");
    assert_eq!(c.mempool_len(), 2);

    let block = c.build(1, None);
    assert_eq!(block.txs.len(), 2, "everything admitted is includable");
}

#[test]
fn one_sender_cannot_crowd_the_mempool() {
    use tessarq_core::chain::MAX_PENDING_PER_SENDER;
    let mut c = Chain::new(genesis(4), validator_key(0).address()).unwrap();
    c.now_ms = T;
    let pay = |nonce| tx(&user_key(0), nonce, TxPayload::Transfer { to: user_key(1).address(), amount: 1 });
    for n in 0..MAX_PENDING_PER_SENDER as u64 {
        c.submit_tx(pay(n)).unwrap();
    }
    assert_eq!(c.submit_tx(pay(MAX_PENDING_PER_SENDER as u64)), Err(TxError::Rejected("too many pending transactions from this sender")));
    c.submit_tx(tx(&user_key(1), 0, TxPayload::Transfer { to: user_key(0).address(), amount: 1 })).expect("other senders unaffected");
}

// ------------------------------------------------------------------ block-level adversarial

#[test]
fn validators_reject_tampered_blocks_and_certificates() {
    let g = genesis(4);
    let mut proposer = Chain::new(g.clone(), validator_key(0).address()).unwrap();
    proposer.now_ms = T;
    proposer.submit_tx(tx(&user_key(0), 0, TxPayload::Transfer { to: user_key(1).address(), amount: 7 })).unwrap();
    let block = proposer.build(1, None);
    let mut replica = Chain::new(g.clone(), validator_key(1).address()).unwrap();
    replica.now_ms = T;
    replica.validate(&block).expect("honest block validates");

    let mut b = block.clone();
    b.header.state_root = Hash32([9; 32]);
    assert!(replica.validate(&b).is_err(), "state root");
    let mut b = block.clone();
    if let TxPayload::Transfer { amount, .. } = &mut b.txs[0].tx.payload {
        *amount = 999;
    }
    assert!(replica.validate(&b).is_err(), "tx tampering changes tx_root");
    let mut b = block.clone();
    b.header.time_ms = T + 3_600_000;
    assert!(replica.validate(&b).is_err(), "future timestamp");
    let mut b = block.clone();
    b.header.height = 5;
    assert!(replica.validate(&b).is_err(), "height gap");

    // Certificates: need >2/3 distinct validator power, correctly signed.
    let id = block.hash();
    let pc = |i: usize| Vote::new(&validator_key(i), CHAIN_ID, VoteKind::Precommit, 1, 0, Some(id));
    let vset = replica.validator_set().clone();
    let good = CommitCertificate { height: 1, round: 0, block_hash: id, precommits: vec![pc(0), pc(1), pc(2)] };
    good.verify(CHAIN_ID, &vset).unwrap();
    let dup = CommitCertificate { precommits: vec![pc(0), pc(0), pc(1)], ..good.clone() };
    assert!(dup.verify(CHAIN_ID, &vset).is_err(), "duplicate signer");
    let short = CommitCertificate { precommits: vec![pc(0), pc(1)], ..good.clone() };
    assert!(short.verify(CHAIN_ID, &vset).is_err(), "no quorum");
    let outsider = Vote::new(&user_key(0), CHAIN_ID, VoteKind::Precommit, 1, 0, Some(id));
    let foreign = CommitCertificate { precommits: vec![pc(0), pc(1), outsider], ..good.clone() };
    assert!(foreign.verify(CHAIN_ID, &vset).is_err(), "non-validator signer");
    let prevote = Vote::new(&validator_key(2), CHAIN_ID, VoteKind::Prevote, 1, 0, Some(id));
    let mixed = CommitCertificate { precommits: vec![pc(0), pc(1), prevote], ..good.clone() };
    assert!(mixed.verify(CHAIN_ID, &vset).is_err(), "prevote in commit");
    let other_chain = Vote::new(&validator_key(2), "other-chain", VoteKind::Precommit, 1, 0, Some(id));
    let replayed = CommitCertificate { precommits: vec![pc(0), pc(1), other_chain], ..good.clone() };
    assert!(replayed.verify(CHAIN_ID, &vset).is_err(), "cross-chain vote replay");

    use tessarq_core::chain::FinalizedBlock;
    assert!(replica.apply_finalized(FinalizedBlock { block: block.clone(), cert: short }).is_err());
    replica.apply_finalized(FinalizedBlock { block, cert: good }).unwrap();
    assert_eq!(replica.height(), 1);
}

/// The first delivery slice (Developer 8, 8.01–8.10) on a simulated network: centre, country and
/// member test identities enrol, heartbeat and show up in the public projection without operator
/// data; a light client verifies each node record, including its last heartbeat receipt, from
/// genesis alone; a revoked node's record proves `revoked`.
#[test]
fn node_classes_public_view_and_node_proofs() {
    let mut sim = Sim::new(4, 23);
    sim.start();
    assert!(sim.run_until(60_000, |s| s.min_height(false) >= 2));

    let operator = user_key(0);
    let nodes = [
        (NodeClass::Centre, Keypair::from_seed([221; 32])),
        (NodeClass::Country, Keypair::from_seed([222; 32])),
        (NodeClass::Member, Keypair::from_seed([223; 32])),
    ];
    for (i, (class, key)) in nodes.iter().enumerate() {
        sim.submit_all(&enroll_as(&operator, key, ResourceClass::Sensor, *class, i as u64));
    }
    let all_enrolled = |s: &Sim| s.nodes.iter().all(|n| nodes.iter().all(|(_, k)| n.chain.state.nodes.contains_key(&k.address())));
    assert!(sim.run_until(60_000, all_enrolled));
    // Each node pays for its own heartbeat: the operator key never needs to be on the device.
    let hb = heartbeat(&nodes[1].1, 1, sim.now, 600_000, NodeHealth::Healthy);
    sim.submit_all(&tx(&operator, 3, TxPayload::Transfer { to: nodes[1].1.address(), amount: 1_000 }));
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.account(&nodes[1].1.address()).balance == 1_000)));
    sim.submit_all(&beat(&nodes[1].1, &nodes[1].1, &hb, 0));
    let beaten = |s: &Sim| s.nodes.iter().all(|n| n.chain.state.nodes[&nodes[1].1.address()].heartbeat_sequence == 1);
    assert!(sim.run_until(60_000, beaten));
    sim.submit_all(&tx(&operator, 4, TxPayload::RevokeNode { node_id: nodes[2].1.address() }));
    assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| n.chain.state.nodes[&nodes[2].1.address()].revoked)));
    sim.assert_no_fork();

    let chain = &sim.nodes[2].chain;
    let (height, time) = (chain.height(), chain.state.last_time_ms);
    let view = |k: &Keypair| chain.state.nodes[&k.address()].public_view(height, time);
    let json = serde_json::to_string(&view(&nodes[1].1)).unwrap();
    assert!(!json.contains("operator") && !json.contains(&operator.address().to_string()) && !json.contains("public_key"), "{json}");
    assert_eq!(view(&nodes[0].1).status, NodeStatus::Pending);
    assert_eq!(view(&nodes[1].1).status, NodeStatus::Active);
    assert_eq!(view(&nodes[1].1).node_class, NodeClass::Country);
    assert_eq!(view(&nodes[2].1).status, NodeStatus::Revoked);
    assert!(nodes.iter().all(|(_, k)| view(k).simulated), "test identities are labelled simulated");

    let g = genesis(4);
    for (class, key) in &nodes {
        let proof: NodeProof = chain.node_proof(&key.address()).unwrap();
        proof.verify(&g).expect("node proof must verify");
        assert_eq!(proof.record.node_class, *class);
        assert_eq!(proof.header.state_root, chain.state.state_root());
    }
    let proof = chain.node_proof(&nodes[1].1.address()).unwrap();
    assert_eq!(proof.record.last_heartbeat_receipt, chain.state.nodes[&nodes[1].1.address()].last_heartbeat_receipt);
    assert!(proof.record.last_heartbeat_receipt.is_some());

    let mut forged = proof.clone();
    forged.record.lease_expires_at_ms = Some(u64::MAX);
    assert!(forged.verify(&g).is_err(), "altered lease must fail");
    let mut forged = proof.clone();
    forged.record.node_class = NodeClass::Centre;
    assert!(forged.verify(&g).is_err(), "altered class must fail");
    let mut forged = chain.node_proof(&nodes[2].1.address()).unwrap();
    forged.record.revoked = false;
    assert!(forged.verify(&g).is_err(), "un-revoking must fail");
    let mut forged = proof.clone();
    forged.cert.precommits.truncate(2);
    assert!(forged.verify(&g).is_err(), "certificate without quorum must fail");
    assert!(chain.node_proof(&Keypair::from_seed([229; 32]).address()).is_none());
}
