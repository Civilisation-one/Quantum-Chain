//! Deterministic discrete-event network simulator driving real `Engine` + `Chain` instances.
#![allow(dead_code)]

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashSet};

use tessarq_core::chain::Chain;
use tessarq_core::consensus::{Engine, Message, Output, Proposal, Step, Timeouts, Vote};
use tessarq_core::crypto::{Hash32, Keypair};
use tessarq_core::economics;
use tessarq_core::genesis::{Genesis, GenesisAccount, GenesisValidator};
use tessarq_core::state::ChainParams;
use tessarq_core::types::SignedTx;

pub const GENESIS_TIME: u64 = 1_750_000_000_000;
pub const CHAIN_ID: &str = "tessarq-sim";

pub fn validator_key(i: usize) -> Keypair {
    Keypair::from_seed([i as u8 + 1; 32])
}

pub fn user_key(i: usize) -> Keypair {
    Keypair::from_seed([100 + i as u8; 32])
}

/// The canonical 1B TSRQ allocation, with validators and test users funded (1,000,000 units
/// each) out of the early-operators bucket.
pub fn genesis(n: usize) -> Genesis {
    let validators = (0..n).map(|i| GenesisValidator { name: format!("v{i}"), public_key: validator_key(i).public().clone(), power: 10 }).collect();
    let params = ChainParams::default();
    let mut accounts: Vec<GenesisAccount> = economics::genesis_allocation(GENESIS_TIME, params.economics.platform, &params.economics.developers);
    for addr in (0..n).map(|i| validator_key(i).address()).chain((0..4).map(|i| user_key(i).address())) {
        economics::carve(&mut accounts, economics::early_operators(), addr, 1_000_000).unwrap();
    }
    Genesis { chain_id: CHAIN_ID.into(), genesis_time_ms: GENESIS_TIME, validators, accounts, params }
}

pub struct SimNode {
    pub engine: Engine,
    pub chain: Chain,
    pub key: Keypair,
    pub evidence: usize,
}

#[allow(clippy::large_enum_variant)]
enum Ev {
    Msg(Message),
    Timeout(u64, u32, Step),
    Gossip,
    Sync,
}

pub struct Sim {
    pub nodes: Vec<SimNode>,
    pub now: u64,
    queue: BinaryHeap<Reverse<(u64, u64, usize)>>,
    events: BTreeMap<u64, Ev>,
    seq: u64,
    rng: u64,
    pub offline: HashSet<usize>,
    /// Links that silently drop: (from, to).
    pub cut: HashSet<(usize, usize)>,
    pub drop_per_mille: u64,
    pub max_delay: u64,
    pub byzantine: HashSet<usize>,
    /// Every (height -> block hash) any node committed, to detect forks.
    pub committed: BTreeMap<u64, HashSet<Hash32>>,
}

impl Sim {
    pub fn new(n: usize, seed: u64) -> Sim {
        Sim::with_genesis(genesis(n), seed)
    }

    pub fn with_genesis(g: Genesis, seed: u64) -> Sim {
        let n = g.validators.len();
        let timeouts = Timeouts { propose_ms: 1000, prevote_ms: 300, precommit_ms: 300, round_delta_ms: 200, commit_ms: 100 };
        let nodes = (0..n)
            .map(|i| {
                let key = validator_key(i);
                let chain = Chain::new(g.clone(), key.address()).unwrap();
                let engine = Engine::new(g.chain_id.clone(), Some(key.clone()), chain.validator_set().clone(), timeouts.clone(), 1, None);
                SimNode { engine, chain, key, evidence: 0 }
            })
            .collect();
        Sim {
            nodes,
            now: GENESIS_TIME + 1000,
            queue: BinaryHeap::new(),
            events: BTreeMap::new(),
            seq: 0,
            rng: seed | 1,
            offline: HashSet::new(),
            cut: HashSet::new(),
            drop_per_mille: 0,
            max_delay: 50,
            byzantine: HashSet::new(),
            committed: BTreeMap::new(),
        }
    }

    fn rand(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    fn push(&mut self, at: u64, to: usize, ev: Ev) {
        self.seq += 1;
        self.events.insert(self.seq, ev);
        self.queue.push(Reverse((at, self.seq, to)));
    }

    fn send(&mut self, from: usize, to: usize, msg: Message) {
        if from == to || self.cut.contains(&(from, to)) {
            return;
        }
        if self.drop_per_mille > 0 && self.rand() % 1000 < self.drop_per_mille {
            return;
        }
        let d = 1 + self.rand() % self.max_delay;
        self.push(self.now + d, to, Ev::Msg(msg));
    }

    fn handle(&mut self, i: usize, outs: Vec<Output>) {
        for o in outs {
            match o {
                Output::Broadcast(m) if self.byzantine.contains(&i) && self.authored_by(i, &m) => self.equivocate(i, m),
                Output::Broadcast(m) => {
                    for j in 0..self.nodes.len() {
                        self.send(i, j, m.clone());
                    }
                }
                Output::ScheduleTimeout { height, round, step, after_ms } => self.push(self.now + after_ms, i, Ev::Timeout(height, round, step)),
                Output::Committed { height, block_hash } => {
                    self.committed.entry(height).or_default().insert(block_hash);
                }
                Output::Evidence(_) => self.nodes[i].evidence += 1,
                Output::Behind { .. } => {}
            }
        }
    }

    fn authored_by(&self, i: usize, m: &Message) -> bool {
        let me = self.nodes[i].key.address();
        match m {
            Message::Vote(v) => v.validator == me,
            Message::Proposal(p) => p.block.header.proposer == me,
        }
    }

    /// A Byzantine validator sends conflicting proposals / votes to the two halves of the network.
    fn equivocate(&mut self, i: usize, m: Message) {
        let n = self.nodes.len();
        let (a, b) = match &m {
            Message::Proposal(p) => {
                // A second, fully valid block for the same slot (different timestamp => different hash).
                let node = &mut self.nodes[i];
                node.chain.now_ms = p.block.header.time_ms + 1;
                let rebuilt = node.chain.build(p.height, p.block.last_commit.clone());
                let q = Proposal::new(&node.key, CHAIN_ID, p.height, p.round, p.pol_round, rebuilt);
                (m.clone(), Message::Proposal(q))
            }
            Message::Vote(v) => {
                let other = match v.block_hash {
                    Some(_) => None,
                    None => Some(Hash32([0xAB; 32])),
                };
                let w = Vote::new(&self.nodes[i].key, CHAIN_ID, v.kind, v.height, v.round, other);
                (m.clone(), Message::Vote(w))
            }
        };
        for j in 0..n {
            let msg = if j % 2 == 0 { a.clone() } else { b.clone() };
            self.send(i, j, msg);
        }
    }

    pub fn start(&mut self) {
        self.push(self.now + 250, 0, Ev::Gossip);
        self.push(self.now + 2000, 0, Ev::Sync);
        for i in 0..self.nodes.len() {
            if self.offline.contains(&i) {
                continue;
            }
            self.nodes[i].chain.now_ms = self.now;
            let node = &mut self.nodes[i];
            let outs = node.engine.start(&mut node.chain);
            self.handle(i, outs);
        }
    }

    /// Catch-up sync, as the real node does: laggards pull certified blocks from a peer.
    pub fn sync_laggards(&mut self) {
        let best = (0..self.nodes.len()).filter(|i| !self.offline.contains(i)).max_by_key(|&i| self.nodes[i].chain.height());
        let Some(best) = best else { return };
        for i in 0..self.nodes.len() {
            if i == best || self.offline.contains(&i) {
                continue;
            }
            // A node that reached an upgrade its binary can't run has halted (the real node exits).
            while self.nodes[i].chain.height() < self.nodes[best].chain.height() && self.nodes[i].chain.upgrade_halt().is_none() {
                let h = self.nodes[i].chain.height() + 1;
                let fb = self.nodes[best].chain.block(h).unwrap().clone();
                let node = &mut self.nodes[i];
                node.chain.now_ms = self.now;
                let outs = node.engine.apply_synced(fb.block, fb.cert, &mut node.chain).expect("sync must verify");
                self.handle(i, outs);
            }
        }
    }

    pub fn run_until(&mut self, deadline_ms: u64, mut done: impl FnMut(&Sim) -> bool) -> bool {
        let end = self.now + deadline_ms;
        while let Some(&Reverse((at, seq, to))) = self.queue.peek() {
            if at > end {
                self.now = end; // leave the event queued for a later run
                return false;
            }
            self.queue.pop();
            self.now = at;
            let ev = self.events.remove(&seq).unwrap();
            match ev {
                Ev::Gossip => {
                    for i in 0..self.nodes.len() {
                        if !self.offline.contains(&i) {
                            let outs = self.nodes[i].engine.rebroadcast();
                            self.handle(i, outs);
                        }
                    }
                    self.push(self.now + 250, 0, Ev::Gossip);
                    continue;
                }
                Ev::Sync => {
                    self.sync_laggards();
                    self.push(self.now + 2000, 0, Ev::Sync);
                    continue;
                }
                _ => {}
            }
            if self.offline.contains(&to) {
                continue;
            }
            self.nodes[to].chain.now_ms = self.now;
            let node = &mut self.nodes[to];
            let outs = match ev {
                Ev::Msg(m) => node.engine.on_message(m, &mut node.chain),
                Ev::Timeout(h, r, s) => node.engine.on_timeout(h, r, s, &mut node.chain),
                Ev::Gossip | Ev::Sync => unreachable!(),
            };
            self.handle(to, outs);
            if done(self) {
                return true;
            }
        }
        false
    }

    /// Restart a crashed node: it resumes consensus and its timers.
    pub fn revive(&mut self, i: usize) {
        self.offline.remove(&i);
        self.nodes[i].chain.now_ms = self.now;
        let node = &mut self.nodes[i];
        let outs = node.engine.start(&mut node.chain);
        self.handle(i, outs);
    }

    pub fn submit_all(&mut self, tx: &SignedTx) {
        for n in &mut self.nodes {
            let _ = n.chain.submit_tx(tx.clone());
        }
    }

    pub fn min_height(&self, honest_only: bool) -> u64 {
        (0..self.nodes.len())
            .filter(|i| !(self.offline.contains(i) || honest_only && self.byzantine.contains(i)))
            .map(|i| self.nodes[i].chain.height())
            .min()
            .unwrap_or(0)
    }

    pub fn assert_no_fork(&self) {
        for (h, hashes) in &self.committed {
            assert_eq!(hashes.len(), 1, "FORK at height {h}: {hashes:?}");
        }
        // Identical finalised history => identical state roots on every replica.
        for w in self.nodes.windows(2) {
            let common = w[0].chain.height().min(w[1].chain.height());
            for h in 1..=common {
                assert_eq!(w[0].chain.block(h).unwrap().block.hash(), w[1].chain.block(h).unwrap().block.hash());
            }
        }
    }
}
