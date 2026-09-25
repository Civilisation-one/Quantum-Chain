//! Property test for the invariant block building and mempool admission rely on: `apply_tx` is
//! atomic. A randomized mix of valid and invalid transactions of every type is applied in place,
//! and every rejected one must leave the state bit-identical. The incrementally maintained state
//! tree is also checked against a from-scratch rebuild throughout.

mod common;
use common::*;

use std::collections::BTreeSet;

use tessarq_core::crypto::{Hash32, Keypair};
use tessarq_core::economics;
use tessarq_core::state::{State, TxError};
use tessarq_core::thinline::{EvidenceLabel, ExperimentRecord};
use tessarq_core::types::{
    evidence_hash, ContributionEvent, EnrollmentPayload, HeartbeatPayload, NodeClass, NodeHealth, ResourceClass, SignedTx, Transaction, TxPayload, UpgradePlan,
    Verdict,
};

const T: u64 = GENESIS_TIME + 10_000;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, per_cent: u64) -> bool {
        self.below(100) < per_cent
    }
}

struct Gen {
    rng: Rng,
    actors: Vec<Keypair>,
    nodes: Vec<Keypair>,
    events: Vec<Hash32>,
}

impl Gen {
    fn new(seed: u64) -> Gen {
        // 4 validators, 4 funded users, 1 unfunded key.
        let mut actors: Vec<Keypair> = (0..4).map(validator_key).chain((0..4).map(user_key)).collect();
        actors.push(Keypair::from_seed([250; 32]));
        Gen { rng: Rng(seed | 1), actors, nodes: (0..3).map(|i| Keypair::from_seed([200 + i; 32])).collect(), events: Vec::new() }
    }

    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.rng.below(v.len() as u64) as usize]
    }

    fn time(&mut self, now: u64) -> u64 {
        match self.rng.below(20) {
            0 => now - 10 * 60 * 1000, // stale
            1 => now + 5 * 60 * 1000,  // future
            _ => now - self.rng.below(60_000),
        }
    }

    fn payload(&mut self, s: &State, sender: &Keypair, now: u64, kind: u64) -> TxPayload {
        let node = self.pick(&self.nodes.clone()).clone();
        match kind {
            0 => TxPayload::Transfer {
                to: self.pick(&self.actors.clone()).address(),
                amount: match self.rng.below(4) {
                    0 => 0,
                    1 => u64::MAX,
                    _ => self.rng.below(2_000_000),
                },
            },
            1 => {
                let resource = *self.pick(&[ResourceClass::Sensor, ResourceClass::Compute]);
                let capability = if self.rng.chance(10) { String::new() } else { "cap".into() };
                let p = EnrollmentPayload {
                    chain_id: CHAIN_ID.into(),
                    operator: sender.address(),
                    node_id: node.address(),
                    resource,
                    capability: capability.clone(),
                    node_class: NodeClass::Member,
                    simulated: true,
                };
                let signer = if self.rng.chance(20) { sender } else { &node };
                // Sometimes claim a class the node didn't sign.
                let node_class = if self.rng.chance(20) { NodeClass::Centre } else { NodeClass::Member };
                TxPayload::EnrollNode {
                    node_public_key: node.public().clone(),
                    resource,
                    capability,
                    node_class,
                    simulated: true,
                    node_signature: p.sign_by_node(signer),
                }
            }
            2 => TxPayload::RevokeNode { node_id: node.address() },
            3 => {
                let seq = s.nodes.get(&node.address()).map_or(1, |n| n.heartbeat_sequence + 1) + self.rng.below(3).saturating_sub(1);
                let hb = HeartbeatPayload {
                    chain_id: if self.rng.chance(5) { "other".into() } else { CHAIN_ID.into() },
                    node_id: node.address(),
                    sequence: seq,
                    timestamp_ms: self.time(now),
                    lease_duration_ms: *self.pick(&[0, 500, 60_000, 90_000_000]),
                    health: *self.pick(&[NodeHealth::Healthy, NodeHealth::Degraded]),
                };
                let signer = if self.rng.chance(15) { sender } else { &node };
                TxPayload::Heartbeat { node_signature: hb.sign(signer), heartbeat: hb }
            }
            4 => {
                let seq = s.nodes.get(&node.address()).map_or(1, |n| n.last_sequence + 1) + self.rng.below(3).saturating_sub(1);
                let end = self.time(now);
                let ev = ContributionEvent {
                    node_id: node.address(),
                    sequence: seq,
                    resource: *self.pick(&[ResourceClass::Sensor, ResourceClass::Compute]),
                    started_at_ms: end - 1000,
                    ended_at_ms: end,
                    quantity: self.rng.below(5),
                    unit: "batch".into(),
                    evidence_hash: evidence_hash(&self.rng.next().to_le_bytes()),
                    policy_version: 1,
                    observation: None,
                };
                self.events.push(ev.id(CHAIN_ID));
                let signer = if self.rng.chance(15) { sender } else { &node };
                TxPayload::SubmitContribution { node_signature: ev.sign(CHAIN_ID, signer), event: ev }
            }
            5 => TxPayload::Attest {
                event_id: {
                    let open: Vec<Hash32> = s.contributions.values().filter(|c| c.finalized_height.is_none()).map(|c| c.event_id).collect();
                    if self.rng.chance(15) || (open.is_empty() && self.events.is_empty()) {
                        Hash32([7; 32])
                    } else if open.is_empty() || self.rng.chance(15) {
                        *self.pick(&self.events.clone())
                    } else {
                        *self.pick(&open)
                    }
                },
                verdict: *self.pick(&[Verdict::Accept, Verdict::Accept, Verdict::Accept, Verdict::Reject]),
                label: *self.pick(&[EvidenceLabel::ReproducedResult, EvidenceLabel::Preliminary, EvidenceLabel::Speculative, EvidenceLabel::Rejected]),
            },
            6 => {
                let h = Hash32([self.rng.below(4) as u8; 32]);
                TxPayload::RecordExperiment {
                    record: ExperimentRecord {
                        hypothesis: h,
                        model: h,
                        data: h,
                        constraints: h,
                        procedure: h,
                        result: h,
                        uncertainty: h,
                        provenance: h,
                        source_commit: if self.rng.chance(10) { String::new() } else { "abc".into() },
                        claimed_label: *self.pick(&[EvidenceLabel::Preliminary, EvidenceLabel::Hypothetical, EvidenceLabel::EmpiricallySupported]),
                    },
                }
            }
            _ => TxPayload::SignalUpgrade {
                plan: if self.rng.chance(20) {
                    None
                } else {
                    Some(UpgradePlan { version: 1 + self.rng.below(3) as u32, activation_height: s.height + self.rng.below(8000) })
                },
            },
        }
    }

    fn tx(&mut self, s: &State, now: u64) -> SignedTx {
        let kind = self.rng.below(9);
        // Validator-only actions come mostly from validators, so they get past authorisation.
        let sender =
            if (kind == 5 || kind == 8) && self.rng.chance(80) { validator_key(self.rng.below(4) as usize) } else { self.pick(&self.actors.clone()).clone() };
        let payload = self.payload(s, &sender, now, kind);
        let nonce = s.account(&sender.address()).nonce + if self.rng.chance(4) { 1 } else { 0 };
        let fee = if self.rng.chance(2) { 1 } else { 10 };
        let chain_id = if self.rng.chance(2) { "other".into() } else { CHAIN_ID.into() };
        let tx = Transaction { chain_id, sender_public_key: sender.public().clone(), nonce, fee, payload }.sign(&sender);
        if self.rng.chance(2) {
            // Tamper after signing: the signature no longer covers the payload.
            let mut t = tx;
            t.tx.fee += 1;
            return t;
        }
        tx
    }
}

#[test]
fn every_rejected_transaction_leaves_state_untouched() {
    let (mut ok, mut rejected) = (0, 0);
    let (mut enrolled, mut beats, mut contributions, mut finalised) = (0, 0, 0, 0);
    let mut reasons = BTreeSet::new();
    for seed in [3, 17, 91, 1234] {
        let mut s = State::from_genesis(&genesis(4)).unwrap();
        let mut g = Gen::new(seed);
        let mut supply = s.total_supply;
        for i in 0..700u64 {
            let (height, now) = (1 + i / 20, T + i * 500);
            if i > 0 && i % 20 == 0 {
                // Close the previous block: fees are split, part of them burned.
                s.finish_block(height - 1, now, validator_key(0).address(), None);
                assert!(s.total_supply <= supply && s.total_supply >= economics::SUPPLY_FLOOR, "supply may only fall, never below the floor");
                supply = s.total_supply;
            }
            s.begin_block(height);
            let tx = g.tx(&s, now);
            let before = s.clone();
            match s.apply_tx(&tx, now, height) {
                Ok(()) => {
                    ok += 1;
                    if ok % 25 == 0 {
                        assert_eq!(s.state_root(), s.state_root_from_scratch(), "seed {seed} step {i}: incremental state tree diverged");
                    }
                }
                Err(e) => {
                    assert_eq!(s, before, "seed {seed} step {i}: rejected tx ({e}) modified state: {:?}", tx.tx.payload);
                    rejected += 1;
                    reasons.insert(match e {
                        TxError::Rejected(r) => r.to_string(),
                        other => format!("{other:?}").split([' ', '{', '(']).next().unwrap().to_string(),
                    });
                }
            }
        }
        assert_eq!(s.state_root(), s.state_root_from_scratch(), "seed {seed}: incremental state tree diverged");
        assert_eq!(s.accounts.values().map(|a| a.balance).sum::<u64>() + s.collected_fees, s.total_supply, "seed {seed}: supply not conserved");
        assert!(s.burned > 0, "fees were split and burned");
        enrolled += s.nodes.len();
        beats += s.nodes.values().filter(|n| n.heartbeat_sequence > 0).count();
        contributions += s.contributions.len();
        finalised += s.contributions.values().filter(|c| c.finalized_height.is_some()).count();
    }
    // The generator must reach deep states and exercise many distinct rejection rules.
    println!(
        "ok {ok}, rejected {rejected} ({} reasons), nodes {enrolled}, beating {beats}, contributions {contributions}, finalised {finalised}",
        reasons.len()
    );
    assert!(ok >= 200 && rejected >= 1000, "ok {ok}, rejected {rejected}");
    assert!(enrolled >= 4 && beats >= 2 && contributions >= 4 && finalised >= 1, "generator never reached deep states");
    assert!(reasons.len() >= 20, "only {} distinct rejection reasons: {reasons:?}", reasons.len());
}
