//! Compact block propagation (launch track T5). A proposal travels as its header, parent commit,
//! signature and the *hashes* of its transactions (32 bytes each instead of ~5.3 KB). Peers rebuild
//! the block from their own mempools and fetch only the transactions they're missing.
//!
//! Everything a compact proposal claims is checked before anything is fetched: the proposal
//! signature covers the header hash, and the header commits to the transaction hashes through
//! `tx_root`. A rebuilt block is therefore exactly the one the proposer signed, and the engine then
//! validates it in full as usual.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use borsh::{BorshDeserialize, BorshSerialize};
use tessarq_core::consensus::{CommitCertificate, Proposal, ValidatorSet};
use tessarq_core::crypto::{Hash32, Signature};
use tessarq_core::merkle;
use tessarq_core::types::{commit_hash, Block, BlockHeader, SignedTx};

/// Proposals being rebuilt at once; more are dropped until some complete or are pruned.
const MAX_PENDING: usize = 32;
/// Full blocks kept to serve peers' fetches and to rebuild re-proposals without fetching.
const MAX_BLOCKS: usize = 64;
/// Transactions served per fetch request.
pub const MAX_FETCH: usize = 1000;
/// Ask again (the proposal is regossiped every second) if a fetch hasn't completed by then.
const REFETCH_AFTER: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct CompactProposal {
    pub height: u64,
    pub round: u32,
    pub pol_round: Option<u32>,
    pub header: BlockHeader,
    pub last_commit: Option<CommitCertificate>,
    pub tx_hashes: Vec<Hash32>,
    pub signature: Signature,
}

impl CompactProposal {
    pub fn of(p: &Proposal) -> CompactProposal {
        CompactProposal {
            height: p.height,
            round: p.round,
            pol_round: p.pol_round,
            header: p.block.header.clone(),
            last_commit: p.block.last_commit.clone(),
            tx_hashes: p.block.txs.iter().map(|t| t.hash()).collect(),
            signature: p.signature.clone(),
        }
    }

    pub fn block_hash(&self) -> Hash32 {
        self.header.hash()
    }

    /// Everything checkable before the transactions arrive: the scheduled proposer signed this
    /// header, and the header commits to exactly these transaction hashes and this parent commit.
    pub fn verify(&self, chain_id: &str, vset: &ValidatorSet, max_txs: usize) -> bool {
        self.tx_hashes.len() <= max_txs
            && merkle::root(&self.tx_hashes) == self.header.tx_root
            && commit_hash(&self.last_commit) == self.header.last_commit_hash
            && self.with_txs(Vec::new()).verify(chain_id, vset)
    }

    /// The full proposal. The signature covers only the header hash, so it carries over unchanged.
    fn with_txs(&self, txs: Vec<SignedTx>) -> Proposal {
        let block = Block { header: self.header.clone(), txs, last_commit: self.last_commit.clone() };
        Proposal { height: self.height, round: self.round, pol_round: self.pol_round, block, signature: self.signature.clone() }
    }
}

#[derive(Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // short-lived; one per received message
pub enum Received {
    /// Rebuilt: hand it to the consensus engine.
    Ready(Proposal),
    /// Fetch these transactions from the peer that sent the proposal.
    Fetch(Vec<Hash32>),
    /// Already delivered, still waiting on a recent fetch, or no room to track it.
    Nothing,
}

struct Pending {
    compact: CompactProposal,
    txs: Vec<Option<SignedTx>>,
    fetched_at: Instant,
}

impl Pending {
    fn missing(&self) -> Vec<Hash32> {
        self.compact.tx_hashes.iter().zip(&self.txs).filter(|(_, t)| t.is_none()).map(|(h, _)| *h).collect()
    }
}

/// Rebuilds compact proposals and remembers recent full blocks. Keys are `(block hash, round)`:
/// a re-proposal of the same block in a later round is a new proposal for the engine.
#[derive(Default)]
pub struct Reassembler {
    blocks: HashMap<Hash32, Block>,
    pending: HashMap<(Hash32, u32), Pending>,
    delivered: HashSet<(Hash32, u32, u64)>,
}

impl Reassembler {
    /// Keep a full block we proposed or rebuilt, to serve peers and rebuild its re-proposals.
    pub fn remember(&mut self, block: &Block) {
        if self.blocks.contains_key(&block.hash()) {
            return;
        }
        if self.blocks.len() >= MAX_BLOCKS {
            if let Some(oldest) = self.blocks.iter().min_by_key(|(_, b)| b.header.height).map(|(h, _)| *h) {
                self.blocks.remove(&oldest);
            }
        }
        self.blocks.insert(block.hash(), block.clone());
    }

    /// A compact proposal that passed `verify`. `mempool` resolves hashes to local transactions.
    pub fn on_compact(&mut self, c: CompactProposal, mempool: impl FnOnce(&[Hash32]) -> Vec<Option<SignedTx>>, now: Instant) -> Received {
        let hash = c.block_hash();
        let key = (hash, c.round);
        if self.delivered.contains(&(hash, c.round, c.height)) {
            return Received::Nothing;
        }
        if let Some(p) = self.pending.get_mut(&key) {
            if now.duration_since(p.fetched_at) < REFETCH_AFTER {
                return Received::Nothing;
            }
            p.fetched_at = now;
            return Received::Fetch(p.missing());
        }
        let txs = match self.blocks.get(&hash) {
            Some(b) => b.txs.iter().cloned().map(Some).collect(),
            None => mempool(&c.tx_hashes),
        };
        let p = Pending { compact: c, txs, fetched_at: now };
        let missing = p.missing();
        if missing.is_empty() {
            return Received::Ready(self.finish(p));
        }
        if self.pending.len() >= MAX_PENDING {
            return Received::Nothing;
        }
        self.pending.insert(key, p);
        Received::Fetch(missing)
    }

    /// Transactions fetched from a peer: fill every waiting proposal that lists them, and return
    /// the proposals now complete. Transactions nobody asked for are ignored.
    pub fn on_txs(&mut self, txs: Vec<SignedTx>) -> Vec<Proposal> {
        let by_hash: HashMap<Hash32, SignedTx> = txs.into_iter().map(|t| (t.hash(), t)).collect();
        let mut done = Vec::new();
        for (key, p) in &mut self.pending {
            for (h, slot) in p.compact.tx_hashes.iter().zip(p.txs.iter_mut()) {
                if slot.is_none() {
                    *slot = by_hash.get(h).cloned();
                }
            }
            if p.txs.iter().all(Option::is_some) {
                done.push(*key);
            }
        }
        done.into_iter()
            .map(|k| {
                let p = self.pending.remove(&k).unwrap();
                self.finish(p)
            })
            .collect()
    }

    fn finish(&mut self, p: Pending) -> Proposal {
        let proposal = p.compact.with_txs(p.txs.into_iter().map(Option::unwrap).collect());
        self.delivered.insert((proposal.block.hash(), proposal.round, proposal.height));
        self.remember(&proposal.block);
        proposal
    }

    /// Answer a peer's fetch from remembered blocks, then the mempool.
    pub fn serve(&self, hashes: &[Hash32], mempool: impl FnOnce(&[Hash32]) -> Vec<Option<SignedTx>>) -> Vec<SignedTx> {
        let hashes = &hashes[..hashes.len().min(MAX_FETCH)];
        let known: HashMap<Hash32, &SignedTx> = self.blocks.values().flat_map(|b| b.txs.iter().map(|t| (t.hash(), t))).collect();
        let (mut out, mut rest) = (Vec::new(), Vec::new());
        for h in hashes {
            match known.get(h) {
                Some(t) => out.push((*t).clone()),
                None => rest.push(*h),
            }
        }
        out.extend(mempool(&rest).into_iter().flatten());
        out
    }

    /// Forget everything below `height` (called when a block is finalised).
    pub fn prune(&mut self, height: u64) {
        self.blocks.retain(|_, b| b.header.height >= height);
        self.pending.retain(|_, p| p.compact.height >= height);
        self.delivered.retain(|(_, _, h)| *h >= height);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessarq_core::crypto::Keypair;
    use tessarq_core::types::{tx_root, Transaction, TxPayload};

    const CHAIN: &str = "tessarq-compact-test";

    fn keys() -> Vec<Keypair> {
        (0..4).map(|i| Keypair::from_seed([i + 1; 32])).collect()
    }

    fn vset(keys: &[Keypair]) -> ValidatorSet {
        ValidatorSet::new(keys.iter().map(|k| (k.public().clone(), 10)).collect()).unwrap()
    }

    fn txs(n: usize) -> Vec<SignedTx> {
        let user = Keypair::from_seed([200; 32]);
        (0..n as u64)
            .map(|nonce| {
                Transaction {
                    chain_id: CHAIN.into(),
                    sender_public_key: user.public().clone(),
                    nonce,
                    fee: 10,
                    payload: TxPayload::Transfer { to: Hash32([7; 32]), amount: 1 },
                }
                .sign(&user)
            })
            .collect()
    }

    /// A proposal for height 1, round 0 from its scheduled proposer.
    fn proposal(keys: &[Keypair], txs: Vec<SignedTx>) -> Proposal {
        let vs = vset(keys);
        let proposer = vs.proposer(1, 0);
        let key = keys.iter().find(|k| k.address() == proposer).unwrap();
        let header = BlockHeader {
            chain_id: CHAIN.into(),
            height: 1,
            time_ms: 1,
            prev_hash: Hash32::ZERO,
            proposer,
            tx_root: tx_root(&txs),
            state_root: Hash32([1; 32]),
            last_commit_hash: commit_hash(&None),
            validator_set_hash: vs.hash(),
            protocol_version: 1,
        };
        Proposal::new(key, CHAIN, 1, 0, None, Block { header, txs, last_commit: None })
    }

    fn from(pool: &[SignedTx]) -> impl FnOnce(&[Hash32]) -> Vec<Option<SignedTx>> + '_ {
        move |hs| hs.iter().map(|h| pool.iter().find(|t| t.hash() == *h).cloned()).collect()
    }

    #[test]
    fn a_compact_proposal_is_under_a_tenth_of_the_full_one() {
        let p = proposal(&keys(), txs(500));
        let (compact, full) = (borsh::object_length(&CompactProposal::of(&p)).unwrap(), borsh::object_length(&p).unwrap());
        assert!(compact * 10 < full, "compact {compact} B vs full {full} B");
        assert!(compact * 50 < full, "expected ~2%: compact {compact} B vs full {full} B");
    }

    #[test]
    fn verification_happens_before_any_fetch() {
        let ks = keys();
        let vs = vset(&ks);
        let c = CompactProposal::of(&proposal(&ks, txs(5)));
        assert!(c.verify(CHAIN, &vs, 500));
        assert!(!c.verify("other-chain", &vs, 500));
        assert!(!c.verify(CHAIN, &vs, 4), "more transactions than a block may hold");

        let mut swapped = c.clone();
        swapped.tx_hashes[0] = Hash32([9; 32]);
        assert!(!swapped.verify(CHAIN, &vs, 500), "hashes must match the signed tx_root");
        let mut dropped = c.clone();
        dropped.tx_hashes.pop();
        assert!(!dropped.verify(CHAIN, &vs, 500));
        let mut header = c.clone();
        header.header.state_root = Hash32([2; 32]);
        assert!(!header.verify(CHAIN, &vs, 500), "signature covers the header");
        let mut round = c.clone();
        round.round = 1;
        assert!(!round.verify(CHAIN, &vs, 500), "signature covers the round");
    }

    #[test]
    fn rebuilds_from_the_mempool_without_fetching() {
        let t = txs(20);
        let p = proposal(&keys(), t.clone());
        let mut r = Reassembler::default();
        let now = Instant::now();
        assert_eq!(r.on_compact(CompactProposal::of(&p), from(&t), now), Received::Ready(p.clone()));
        // Regossip of the same proposal is ignored.
        assert_eq!(r.on_compact(CompactProposal::of(&p), from(&t), now), Received::Nothing);
    }

    #[test]
    fn fetches_only_what_is_missing_and_ignores_wrong_transactions() {
        let t = txs(10);
        let p = proposal(&keys(), t.clone());
        let mut r = Reassembler::default();
        let now = Instant::now();
        let Received::Fetch(missing) = r.on_compact(CompactProposal::of(&p), from(&t[..7]), now) else { panic!("expected a fetch") };
        assert_eq!(missing, t[7..].iter().map(|x| x.hash()).collect::<Vec<_>>());

        // Unrelated transactions don't complete it; a partial answer doesn't either.
        assert!(r
            .on_txs(
                txs(3)
                    .into_iter()
                    .map(|mut x| {
                        x.tx.fee = 11;
                        x
                    })
                    .collect()
            )
            .is_empty());
        assert!(r.on_txs(t[7..9].to_vec()).is_empty());
        // Too soon to ask again; later, only the still-missing one is requested.
        assert_eq!(r.on_compact(CompactProposal::of(&p), from(&[]), now), Received::Nothing);
        assert_eq!(r.on_compact(CompactProposal::of(&p), from(&[]), now + REFETCH_AFTER), Received::Fetch(vec![t[9].hash()]));
        assert_eq!(r.on_txs(vec![t[9].clone()]), vec![p.clone()]);
        assert_eq!(r.on_compact(CompactProposal::of(&p), from(&[]), now), Received::Nothing, "already delivered");
    }

    #[test]
    fn a_re_proposal_of_a_known_block_is_delivered_without_fetching() {
        let ks = keys();
        let t = txs(4);
        let p = proposal(&ks, t.clone());
        let mut r = Reassembler::default();
        r.remember(&p.block);
        let vs = vset(&ks);
        let proposer = vs.proposer(1, 1);
        let key = ks.iter().find(|k| k.address() == proposer).unwrap();
        let again = Proposal::new(key, CHAIN, 1, 1, Some(0), p.block.clone());
        assert_eq!(r.on_compact(CompactProposal::of(&again), from(&[]), Instant::now()), Received::Ready(again));
    }

    #[test]
    fn serves_fetches_and_forgets_old_heights() {
        let t = txs(6);
        let p = proposal(&keys(), t[..4].to_vec());
        let mut r = Reassembler::default();
        r.remember(&p.block);
        let ask: Vec<Hash32> = t.iter().map(|x| x.hash()).collect();
        // Four from the remembered block, one from the mempool, one unknown.
        assert_eq!(r.serve(&ask, from(&t[4..5])), t[..5].to_vec());
        r.prune(2);
        assert!(r.serve(&ask, from(&[])).is_empty());
    }

    #[test]
    fn pending_proposals_are_bounded() {
        let ks = keys();
        let mut r = Reassembler::default();
        let now = Instant::now();
        for i in 0..MAX_PENDING + 5 {
            let mut t = txs(1);
            t[0].tx.fee = 100 + i as u64; // a distinct block each time
            let p = proposal(&ks, t);
            let got = r.on_compact(CompactProposal::of(&p), from(&[]), now);
            assert_eq!(matches!(got, Received::Fetch(_)), i < MAX_PENDING, "proposal {i}");
        }
    }
}
