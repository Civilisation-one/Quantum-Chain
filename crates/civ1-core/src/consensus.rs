//! Tendermint-style BFT consensus (Buchman, Kwon, Milosevic 2018, Algorithm 1) as a pure,
//! deterministic state machine. It performs no I/O: callers feed messages and timeouts in and
//! execute the returned [`Output`]s. Safety holds with < 1/3 Byzantine voting power; a block
//! committed with a >2/3 precommit certificate is final (no forks, no reorgs).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::crypto::{self, address_of, ctx, hash_borsh, hash_parts, Address, Hash32, Keypair, PublicKey, Signature};
use crate::types::Block;

// ---------------------------------------------------------------- validator set

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Validator {
    pub address: Address,
    pub public_key: PublicKey,
    pub power: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ValidatorSet {
    /// Sorted by address; addresses unique; every power > 0.
    pub validators: Vec<Validator>,
}

impl ValidatorSet {
    pub fn new(keys: Vec<(PublicKey, u64)>) -> Result<Self, &'static str> {
        let mut validators: Vec<Validator> = keys.into_iter().map(|(pk, power)| Validator { address: address_of(&pk), public_key: pk, power }).collect();
        if validators.is_empty() || validators.iter().any(|v| v.power == 0) {
            return Err("validator set must be non-empty with positive powers");
        }
        validators.sort_by_key(|v| v.address);
        if validators.windows(2).any(|w| w[0].address == w[1].address) {
            return Err("duplicate validator");
        }
        validators.iter().try_fold(0u64, |a, v| a.checked_add(v.power)).ok_or("total power overflow")?;
        Ok(ValidatorSet { validators })
    }

    pub fn total_power(&self) -> u64 {
        self.validators.iter().map(|v| v.power).sum()
    }

    /// Smallest power strictly greater than 2/3 of the total.
    pub fn quorum(&self) -> u64 {
        let total = self.total_power() as u128;
        u64::try_from((total * 2) / 3 + 1).expect("two-thirds quorum always fits in u64")
    }

    /// Smallest power strictly greater than 1/3 of the total (at least one honest validator).
    pub fn weak_quorum(&self) -> u64 {
        self.total_power() / 3 + 1
    }

    pub fn get(&self, addr: &Address) -> Option<&Validator> {
        self.validators.binary_search_by_key(addr, |v| v.address).ok().map(|i| &self.validators[i])
    }

    pub fn power_of(&self, addr: &Address) -> u64 {
        self.get(addr).map_or(0, |v| v.power)
    }

    /// Stake-weighted proposer, drawn independently for every (height, round) from a hash.
    /// A crashed validator therefore fails a round with probability equal to its power share.
    /// (Contiguous slots that advanced by one per round made a crashed validator the proposer
    /// for up to `power` consecutive rounds, stalling the chain; see `consensus_sim`.)
    pub fn proposer(&self, height: u64, round: u32) -> Address {
        let total = self.total_power();
        let draw = hash_parts(b"civ1/proposer/v1", &[&height.to_le_bytes(), &round.to_le_bytes()]);
        let mut slot = u64::from_le_bytes(draw.0[..8].try_into().unwrap()) % total;
        for v in &self.validators {
            if slot < v.power {
                return v.address;
            }
            slot -= v.power;
        }
        unreachable!("slot < total power")
    }

    pub fn hash(&self) -> Hash32 {
        hash_borsh(b"civ1/validator-set/v1", self)
    }
}

// ---------------------------------------------------------------- messages

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoteKind {
    Prevote,
    Precommit,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Vote {
    pub kind: VoteKind,
    pub height: u64,
    pub round: u32,
    /// `None` is a nil vote.
    pub block_hash: Option<Hash32>,
    pub validator: Address,
    pub signature: Signature,
}

impl Vote {
    fn sign_bytes(chain_id: &str, kind: VoteKind, height: u64, round: u32, block_hash: &Option<Hash32>, validator: &Address) -> Vec<u8> {
        borsh::to_vec(&(chain_id, kind, height, round, block_hash, validator)).unwrap()
    }

    pub fn new(key: &Keypair, chain_id: &str, kind: VoteKind, height: u64, round: u32, block_hash: Option<Hash32>) -> Vote {
        let validator = key.address();
        let signature = key.sign(ctx::VOTE, &Self::sign_bytes(chain_id, kind, height, round, &block_hash, &validator));
        Vote { kind, height, round, block_hash, validator, signature }
    }

    pub fn verify(&self, chain_id: &str, vset: &ValidatorSet) -> bool {
        let Some(v) = vset.get(&self.validator) else { return false };
        let msg = Self::sign_bytes(chain_id, self.kind, self.height, self.round, &self.block_hash, &self.validator);
        crypto::verify(&v.public_key, ctx::VOTE, &msg, &self.signature)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Proposal {
    pub height: u64,
    pub round: u32,
    /// Round in which this block previously gathered a >2/3 prevote quorum ("valid round").
    pub pol_round: Option<u32>,
    pub block: Block,
    pub signature: Signature,
}

impl Proposal {
    fn sign_bytes(chain_id: &str, height: u64, round: u32, pol_round: Option<u32>, block_hash: &Hash32) -> Vec<u8> {
        borsh::to_vec(&(chain_id, height, round, pol_round, block_hash)).unwrap()
    }

    pub fn new(key: &Keypair, chain_id: &str, height: u64, round: u32, pol_round: Option<u32>, block: Block) -> Proposal {
        let signature = key.sign(ctx::PROPOSAL, &Self::sign_bytes(chain_id, height, round, pol_round, &block.hash()));
        Proposal { height, round, pol_round, block, signature }
    }

    /// Signed by the scheduled proposer for (height, round), and internally consistent.
    pub fn verify(&self, chain_id: &str, vset: &ValidatorSet) -> bool {
        let proposer = vset.proposer(self.height, self.round);
        let Some(v) = vset.get(&proposer) else { return false };
        let h = &self.block.header;
        if h.height != self.height || h.chain_id != chain_id {
            return false;
        }
        // A fresh block must be built by this round's proposer. A re-proposal (`pol_round`) carries
        // the earlier round's valid block unchanged, so its header names whoever built it then;
        // it can only win prevotes with a >2/3 polka at `pol_round`, which the engine checks.
        let builder_ok = match self.pol_round {
            None => h.proposer == proposer,
            Some(_) => vset.get(&h.proposer).is_some(),
        };
        if !builder_ok {
            return false;
        }
        if self.pol_round.is_some_and(|vr| vr >= self.round) {
            return false;
        }
        let msg = Self::sign_bytes(chain_id, self.height, self.round, self.pol_round, &self.block.hash());
        crypto::verify(&v.public_key, ctx::PROPOSAL, &msg, &self.signature)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct CommitCertificate {
    pub height: u64,
    pub round: u32,
    pub block_hash: Hash32,
    pub precommits: Vec<Vote>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CertError {
    #[error("vote does not match certificate")]
    Mismatch,
    #[error("duplicate or unknown validator")]
    BadValidator,
    #[error("invalid vote signature")]
    BadSignature,
    #[error("insufficient voting power: {0} < {1}")]
    NoQuorum(u64, u64),
}

impl CommitCertificate {
    /// Independent finality check: >2/3 of validator power signed a precommit for this block.
    pub fn verify(&self, chain_id: &str, vset: &ValidatorSet) -> Result<(), CertError> {
        let mut seen = BTreeSet::new();
        let mut power = 0u64;
        for v in &self.precommits {
            if v.kind != VoteKind::Precommit || v.height != self.height || v.round != self.round || v.block_hash != Some(self.block_hash) {
                return Err(CertError::Mismatch);
            }
            if !seen.insert(v.validator) || vset.get(&v.validator).is_none() {
                return Err(CertError::BadValidator);
            }
            if !v.verify(chain_id, vset) {
                return Err(CertError::BadSignature);
            }
            power += vset.power_of(&v.validator);
        }
        if power < vset.quorum() {
            return Err(CertError::NoQuorum(power, vset.quorum()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)] // proposals are rare relative to votes; boxing buys nothing here
pub enum Message {
    Proposal(Proposal),
    Vote(Vote),
}

impl Message {
    pub fn height(&self) -> u64 {
        match self {
            Message::Proposal(p) => p.height,
            Message::Vote(v) => v.height,
        }
    }
}

/// Two conflicting signed votes from one validator: slashable evidence.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Equivocation {
    pub first: Vote,
    pub second: Vote,
}

// ---------------------------------------------------------------- engine

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Step {
    NewHeight,
    Propose,
    Prevote,
    Precommit,
}

#[derive(Clone, Debug)]
pub enum Output {
    Broadcast(Message),
    ScheduleTimeout {
        height: u64,
        round: u32,
        step: Step,
        after_ms: u64,
    },
    Committed {
        height: u64,
        block_hash: Hash32,
    },
    Evidence(Equivocation),
    /// A validly signed message from a height beyond what we buffer: we should sync.
    Behind {
        height: u64,
    },
}

/// Application hooks the engine drives.
pub trait BlockApp {
    fn build_block(&mut self, height: u64, last_commit: Option<CommitCertificate>) -> Block;
    fn validate_block(&mut self, block: &Block) -> bool;
    fn commit_block(&mut self, block: &Block, cert: &CommitCertificate);
}

#[derive(Clone, Debug)]
pub struct Timeouts {
    pub propose_ms: u64,
    pub prevote_ms: u64,
    pub precommit_ms: u64,
    pub round_delta_ms: u64,
    pub commit_ms: u64,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts { propose_ms: 3000, prevote_ms: 1000, precommit_ms: 1000, round_delta_ms: 500, commit_ms: 1000 }
    }
}

/// round -> validator -> that validator's distinct signed votes. An equivocator's conflicting
/// votes are all kept (and each counts toward its own value, as in the algorithm's message
/// counting); otherwise honest nodes that saw different halves of an equivocation could lock on
/// values the others can never see justified, which deadlocks the network.
type VoteBook = BTreeMap<u32, BTreeMap<Address, Vec<Vote>>>;

/// Bound on conflicting votes kept per validator/round/kind (memory-exhaustion guard).
const MAX_VOTES_PER_SLOT: usize = 4;

pub struct Engine {
    chain_id: String,
    key: Option<Keypair>,
    vset: ValidatorSet,
    timeouts: Timeouts,
    pub height: u64,
    pub round: u32,
    pub step: Step,
    locked: Option<(u32, Hash32)>,
    valid: Option<(u32, Hash32)>,
    blocks: HashMap<Hash32, Block>,
    proposals: BTreeMap<u32, Proposal>,
    prevotes: VoteBook,
    precommits: VoteBook,
    validity: HashMap<Hash32, bool>,
    prevote_timer: BTreeSet<u32>,
    precommit_timer: BTreeSet<u32>,
    polka_seen: BTreeSet<u32>,
    last_commit: Option<CommitCertificate>,
    future: Vec<Message>,
    evidence_seen: BTreeSet<(Address, VoteKind, u32)>,
    out: Vec<Output>,
}

const FUTURE_WINDOW: u64 = 2;
const MAX_FUTURE: usize = 10_000;

impl Engine {
    /// `height` is the next height to decide; `last_commit` certifies height - 1.
    pub fn new(chain_id: String, key: Option<Keypair>, vset: ValidatorSet, timeouts: Timeouts, height: u64, last_commit: Option<CommitCertificate>) -> Self {
        Engine {
            chain_id,
            key,
            vset,
            timeouts,
            height,
            round: 0,
            step: Step::NewHeight,
            locked: None,
            valid: None,
            blocks: HashMap::new(),
            proposals: BTreeMap::new(),
            prevotes: BTreeMap::new(),
            precommits: BTreeMap::new(),
            validity: HashMap::new(),
            prevote_timer: BTreeSet::new(),
            precommit_timer: BTreeSet::new(),
            polka_seen: BTreeSet::new(),
            last_commit,
            future: Vec::new(),
            evidence_seen: BTreeSet::new(),
            out: Vec::new(),
        }
    }

    pub fn validator_set(&self) -> &ValidatorSet {
        &self.vset
    }

    pub fn last_commit(&self) -> Option<&CommitCertificate> {
        self.last_commit.as_ref()
    }

    fn me(&self) -> Option<Address> {
        self.key.as_ref().map(|k| k.address()).filter(|a| self.vset.get(a).is_some())
    }

    /// Begin consensus at the current height.
    pub fn start(&mut self, app: &mut dyn BlockApp) -> Vec<Output> {
        self.start_round(0, app);
        self.drive(app)
    }

    pub fn on_message(&mut self, msg: Message, app: &mut dyn BlockApp) -> Vec<Output> {
        self.ingest(msg);
        self.drive(app)
    }

    pub fn on_timeout(&mut self, height: u64, round: u32, step: Step, app: &mut dyn BlockApp) -> Vec<Output> {
        if height == self.height {
            match step {
                Step::NewHeight if self.step == Step::NewHeight => self.start_round(0, app),
                Step::Propose if round == self.round && self.step == Step::Propose => self.cast(VoteKind::Prevote, None),
                Step::Prevote if round == self.round && self.step == Step::Prevote => self.cast(VoteKind::Precommit, None),
                Step::Precommit if round == self.round => self.start_round(round + 1, app),
                _ => {}
            }
        }
        self.drive(app)
    }

    /// Adopt a block finalised elsewhere (catch-up sync). The certificate is verified here.
    pub fn apply_synced(&mut self, block: Block, cert: CommitCertificate, app: &mut dyn BlockApp) -> Result<Vec<Output>, String> {
        if block.header.height != self.height || cert.height != self.height {
            return Err(format!("synced block height {} != engine height {}", block.header.height, self.height));
        }
        if cert.block_hash != block.hash() {
            return Err("certificate does not certify this block".into());
        }
        cert.verify(&self.chain_id, &self.vset).map_err(|e| e.to_string())?;
        if !app.validate_block(&block) {
            return Err("synced block failed validation".into());
        }
        self.finalize(block, cert, app);
        Ok(self.drive(app))
    }

    /// Gossip retransmission: re-send every proposal and vote (ours and relayed) held for the
    /// current height. Liveness after message loss or a healed partition depends on the driver
    /// calling this periodically; older rounds are included because a re-proposed locked block
    /// is only acceptable once its proof-of-lock round's prevotes are known; relaying other
    /// validators' votes is also what lets one honest node observe an equivocation.
    pub fn rebroadcast(&self) -> Vec<Output> {
        if self.step == Step::NewHeight {
            return Vec::new();
        }
        let proposals = self.proposals.values().map(|p| Message::Proposal(p.clone()));
        let votes = self.prevotes.values().chain(self.precommits.values()).flat_map(|m| m.values().flatten().cloned().map(Message::Vote));
        proposals.chain(votes).map(Output::Broadcast).collect()
    }

    /// Human-readable consensus state for logs and debugging.
    pub fn summary(&self) -> String {
        let tally = |book: &VoteBook| {
            book.iter()
                .map(|(r, m)| {
                    let mut t: BTreeMap<String, u64> = BTreeMap::new();
                    for v in m.values().flatten() {
                        *t.entry(v.block_hash.map_or("nil".into(), |h| format!("{h:?}"))).or_default() += self.vset.power_of(&v.validator);
                    }
                    format!("r{r}:{t:?}")
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        format!(
            "h={} r={} {:?} locked={:?} valid={:?} proposals={:?} prevotes[{}] precommits[{}]",
            self.height,
            self.round,
            self.step,
            self.locked,
            self.valid,
            self.proposals.iter().map(|(r, p)| (*r, p.block.hash(), p.pol_round)).collect::<Vec<_>>(),
            tally(&self.prevotes),
            tally(&self.precommits)
        )
    }

    // ------------------------------------------------------------ internals

    fn ingest(&mut self, msg: Message) {
        let h = msg.height();
        if h < self.height {
            return;
        }
        if h > self.height {
            let sig_ok = match &msg {
                Message::Proposal(p) => p.verify(&self.chain_id, &self.vset),
                Message::Vote(v) => v.verify(&self.chain_id, &self.vset),
            };
            if !sig_ok {
                return;
            }
            if h <= self.height + FUTURE_WINDOW && self.future.len() < MAX_FUTURE {
                self.future.push(msg);
            } else {
                self.out.push(Output::Behind { height: h });
            }
            return;
        }
        match msg {
            Message::Proposal(p) => {
                if self.proposals.contains_key(&p.round) || !p.verify(&self.chain_id, &self.vset) {
                    return;
                }
                self.blocks.insert(p.block.hash(), p.block.clone());
                self.proposals.insert(p.round, p);
            }
            Message::Vote(v) => {
                let book = match v.kind {
                    VoteKind::Prevote => &mut self.prevotes,
                    VoteKind::Precommit => &mut self.precommits,
                };
                let slot = book.entry(v.round).or_default().entry(v.validator).or_default();
                if slot.iter().any(|e| e.block_hash == v.block_hash) || slot.len() >= MAX_VOTES_PER_SLOT {
                    return;
                }
                if !v.verify(&self.chain_id, &self.vset) {
                    return;
                }
                if let Some(first) = slot.first() {
                    if self.evidence_seen.insert((v.validator, v.kind, v.round)) {
                        self.out.push(Output::Evidence(Equivocation { first: first.clone(), second: v.clone() }));
                    }
                }
                slot.push(v);
            }
        }
    }

    fn is_valid(&mut self, hash: &Hash32, app: &mut dyn BlockApp) -> bool {
        if let Some(v) = self.validity.get(hash) {
            return *v;
        }
        let Some(block) = self.blocks.get(hash) else { return false };
        let ok = app.validate_block(block);
        self.validity.insert(*hash, ok);
        ok
    }

    fn power_for(&self, book: &VoteBook, round: u32, target: Option<Option<Hash32>>) -> u64 {
        book.get(&round).map_or(0, |votes| {
            votes.iter().filter(|(_, vs)| vs.iter().any(|v| target.is_none_or(|t| v.block_hash == t))).map(|(a, _)| self.vset.power_of(a)).sum()
        })
    }

    fn start_round(&mut self, round: u32, app: &mut dyn BlockApp) {
        self.round = round;
        self.step = Step::Propose;
        let proposer = self.vset.proposer(self.height, round);
        if self.me() == Some(proposer) {
            let (pol_round, block) = match self.valid.and_then(|(r, h)| self.blocks.get(&h).map(|b| (r, b.clone()))) {
                Some((r, b)) => (Some(r), b),
                None => (None, app.build_block(self.height, self.last_commit.clone())),
            };
            let key = self.key.as_ref().expect("proposer has key");
            let p = Proposal::new(key, &self.chain_id, self.height, round, pol_round, block);
            self.out.push(Output::Broadcast(Message::Proposal(p.clone())));
            self.ingest(Message::Proposal(p));
        }
        let after_ms = self.timeouts.propose_ms + round as u64 * self.timeouts.round_delta_ms;
        self.out.push(Output::ScheduleTimeout { height: self.height, round, step: Step::Propose, after_ms });
    }

    fn cast(&mut self, kind: VoteKind, block_hash: Option<Hash32>) {
        self.step = match kind {
            VoteKind::Prevote => Step::Prevote,
            VoteKind::Precommit => Step::Precommit,
        };
        if let (Some(_), Some(key)) = (self.me(), self.key.as_ref()) {
            let v = Vote::new(key, &self.chain_id, kind, self.height, self.round, block_hash);
            self.out.push(Output::Broadcast(Message::Vote(v.clone())));
            self.ingest(Message::Vote(v));
        }
    }

    fn finalize(&mut self, block: Block, cert: CommitCertificate, app: &mut dyn BlockApp) {
        app.commit_block(&block, &cert);
        self.out.push(Output::Committed { height: self.height, block_hash: cert.block_hash });
        self.height += 1;
        self.round = 0;
        self.step = Step::NewHeight;
        self.locked = None;
        self.valid = None;
        self.blocks.clear();
        self.proposals.clear();
        self.prevotes.clear();
        self.precommits.clear();
        self.validity.clear();
        self.prevote_timer.clear();
        self.precommit_timer.clear();
        self.polka_seen.clear();
        self.evidence_seen.clear();
        self.last_commit = Some(cert);
        self.out.push(Output::ScheduleTimeout { height: self.height, round: 0, step: Step::NewHeight, after_ms: self.timeouts.commit_ms });
        let future = std::mem::take(&mut self.future);
        for m in future {
            self.ingest(m);
        }
    }

    /// Evaluate the algorithm's upon-rules until none fires, then drain outputs.
    fn drive(&mut self, app: &mut dyn BlockApp) -> Vec<Output> {
        while self.step_rules(app) {}
        std::mem::take(&mut self.out)
    }

    fn step_rules(&mut self, app: &mut dyn BlockApp) -> bool {
        let q = self.vset.quorum();
        let r = self.round;

        // Commit: a known block v and >2/3 precommits for id(v) in any round.
        let commit = self.precommits.iter().find_map(|(cr, votes)| {
            let ids: BTreeSet<Hash32> = votes.values().flatten().filter_map(|v| v.block_hash).collect();
            ids.into_iter().find(|id| self.blocks.contains_key(id) && self.power_for(&self.precommits, *cr, Some(Some(*id))) >= q).map(|id| (*cr, id))
        });
        if let Some((cr, id)) = commit {
            if self.is_valid(&id, app) {
                let precommits = self.precommits[&cr].values().flatten().filter(|v| v.block_hash == Some(id)).cloned().collect();
                let cert = CommitCertificate { height: self.height, round: cr, block_hash: id, precommits };
                let block = self.blocks[&id].clone();
                self.finalize(block, cert, app);
                return true;
            }
        }
        if self.step == Step::NewHeight {
            return false;
        }

        // Round skip: >1/3 of power already active in a later round.
        let later = self.prevotes.range(r + 1..).chain(self.precommits.range(r + 1..)).map(|(rr, _)| *rr).collect::<BTreeSet<_>>();
        for rr in later {
            let senders: BTreeSet<Address> = self.prevotes.get(&rr).into_iter().chain(self.precommits.get(&rr)).flat_map(|m| m.keys().copied()).collect();
            if senders.iter().map(|a| self.vset.power_of(a)).sum::<u64>() >= self.vset.weak_quorum() {
                self.start_round(rr, app);
                return true;
            }
        }

        if self.step == Step::Propose {
            if let Some(p) = self.proposals.get(&r).cloned() {
                let id = p.block.hash();
                match p.pol_round {
                    None => {
                        let ok = self.is_valid(&id, app) && self.locked.is_none_or(|(_, h)| h == id);
                        self.cast(VoteKind::Prevote, ok.then_some(id));
                        return true;
                    }
                    Some(vr) if self.power_for(&self.prevotes, vr, Some(Some(id))) >= q => {
                        let ok = self.is_valid(&id, app) && self.locked.is_none_or(|(lr, h)| lr <= vr || h == id);
                        self.cast(VoteKind::Prevote, ok.then_some(id));
                        return true;
                    }
                    _ => {}
                }
            }
        }

        if self.step >= Step::Prevote && !self.polka_seen.contains(&r) {
            if let Some(p) = self.proposals.get(&r) {
                let id = p.block.hash();
                if self.power_for(&self.prevotes, r, Some(Some(id))) >= q && self.is_valid(&id, app) {
                    self.polka_seen.insert(r);
                    if self.step == Step::Prevote {
                        self.locked = Some((r, id));
                        self.cast(VoteKind::Precommit, Some(id));
                    }
                    self.valid = Some((r, id));
                    return true;
                }
            }
        }

        if self.step == Step::Prevote {
            if self.power_for(&self.prevotes, r, Some(None)) >= q {
                self.cast(VoteKind::Precommit, None);
                return true;
            }
            if self.power_for(&self.prevotes, r, None) >= q && self.prevote_timer.insert(r) {
                let after_ms = self.timeouts.prevote_ms + r as u64 * self.timeouts.round_delta_ms;
                self.out.push(Output::ScheduleTimeout { height: self.height, round: r, step: Step::Prevote, after_ms });
                return true;
            }
        }

        if self.power_for(&self.precommits, r, None) >= q && self.precommit_timer.insert(r) {
            let after_ms = self.timeouts.precommit_ms + r as u64 * self.timeouts.round_delta_ms;
            self.out.push(Output::ScheduleTimeout { height: self.height, round: r, step: Step::Precommit, after_ms });
            return true;
        }
        false
    }
}
