//! `Chain`: the replicated application the consensus engine drives. It owns the state, the
//! finalised block log with commit certificates, and the mempool.

use std::collections::HashMap;

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::consensus::{BlockApp, CommitCertificate, ValidatorSet};
use crate::crypto::{self, Address, Hash32};
use crate::genesis::Genesis;
use crate::smt;
use crate::state::{contribution_key, contribution_leaf, node_key, node_leaf, state_root_from, ContributionRecord, NodeRecord, State, StateProof, TxError};
use crate::types::{commit_hash, tx_root, Block, BlockHeader, SignedTx};

pub const MAX_MEMPOOL: usize = 10_000;
/// One account can't crowd out everyone else.
pub const MAX_PENDING_PER_SENDER: usize = 64;

/// Highest protocol version this build implements. Raise it in the release that implements a
/// new version's rules; the chain switches only when a validator quorum schedules the upgrade.
///
/// Version 2: size-based minimum fee (`economics::min_fee`).
/// Version 3: bridged assets and the committee bridge (`crate::bridge`), and the fee split
/// 21/13/66 (`economics::PLATFORM_FEE_BPS_V3`).
/// Version 4: exchange pools with one clearing price per block (`crate::exchange`, `crate::clearing`).
/// Version 5: FRX, the native router and factory, pool oracles, and the Civilisation.One country
/// registry with its treasuries (`crate::frx`).
pub const PROTOCOL_VERSION: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct FinalizedBlock {
    pub block: Block,
    pub cert: CommitCertificate,
}

/// A queued transaction with its hash and sender computed once at admission: both cost a
/// SHA3 over a ~5 KB post-quantum transaction, and admission and block building consult them
/// for every queued entry.
struct Pooled {
    hash: Hash32,
    sender: Address,
    tx: SignedTx,
}

pub struct Chain {
    pub genesis: Genesis,
    pub state: State,
    /// The most recent finalised blocks, oldest first: at least `keep_blocks` of them, and all of
    /// them when `keep_blocks` is `usize::MAX` (the default). Older ones live only in the node's
    /// on-disk block log; `block()` returns `None` for them.
    pub blocks: Vec<FinalizedBlock>,
    /// Number of finalised blocks dropped from the front of `blocks`.
    pruned: u64,
    /// How many recent blocks to keep in memory. Nodes set this so memory doesn't grow with the
    /// chain's age.
    pub keep_blocks: usize,
    /// Queued transactions in admission order; each applies cleanly on top of the ones before it.
    mempool: Vec<Pooled>,
    /// `state` plus every queued transaction, at the next block's height: admission applies a new
    /// transaction to it in place. Rebuilt lazily (one copy per block) after a block is applied.
    pending: Option<State>,
    /// Local wall clock (ms). Drivers set this before each engine call.
    pub now_ms: u64,
    /// The proposer address this chain builds blocks for (our validator key).
    pub proposer: Address,
    /// Highest protocol version this node may execute (normally `PROTOCOL_VERSION`).
    pub max_protocol_version: u32,
    validated: HashMap<Hash32, bool>,
    /// The state the most recently validated block leads to, so that applying that block once
    /// it is certified does not execute it a second time. See `Executed`.
    executed: Option<Executed>,
}

/// What executing a valid block on top of the current state gave. It is reused only for the same
/// block (`block_hash`) on the same state (`parent_root`, taken when the block was validated and
/// compared again before use), so anything that changes the chain's state in between simply
/// makes it unused, and the block is executed again.
struct Executed {
    block_hash: Hash32,
    parent_root: Hash32,
    next: State,
}

impl Chain {
    pub fn new(genesis: Genesis, proposer: Address) -> Result<Chain, String> {
        let state = State::from_genesis(&genesis)?;
        let now_ms = genesis.genesis_time_ms;
        Ok(Chain {
            genesis,
            state,
            blocks: Vec::new(),
            pruned: 0,
            keep_blocks: usize::MAX,
            mempool: Vec::new(),
            pending: None,
            now_ms,
            proposer,
            max_protocol_version: PROTOCOL_VERSION,
            validated: HashMap::new(),
            executed: None,
        })
    }

    /// Resume from a state snapshot at height `state.height` instead of re-executing `blocks`,
    /// which must be exactly the finalised blocks 1..=state.height (streamed, so the log never has
    /// to fit in memory; only the last `keep_blocks` are kept). The blocks must link from genesis by
    /// hash, each certified for its own header, and the last header's state root and validator set
    /// must equal the snapshot's, so a stale, foreign or corrupt snapshot is refused. Only the last
    /// commit certificate is verified, not every one: this detects corruption, not a whole history
    /// forged by someone who can write the node's data directory. Full replay (no snapshot) checks
    /// every certificate. Only valid on a fresh chain (height 0); on `Err` it stays fresh.
    pub fn restore(&mut self, state: State, blocks: impl IntoIterator<Item = Result<FinalizedBlock, String>>) -> Result<(), String> {
        if self.height() != 0 || !self.blocks.is_empty() {
            return Err("restore needs a fresh chain".into());
        }
        if state.chain_id != self.genesis.chain_id {
            return Err(format!("snapshot is for chain {:?}, not {:?}", state.chain_id, self.genesis.chain_id));
        }
        let keep = self.keep_blocks.max(1);
        let mut tail: std::collections::VecDeque<FinalizedBlock> = std::collections::VecDeque::new();
        let (mut prev, mut n) = (self.genesis.hash(), 0u64);
        for fb in blocks {
            let fb = fb?;
            n += 1;
            let (h, hash) = (&fb.block.header, fb.block.hash());
            if n > state.height || h.height != n || h.prev_hash != prev || fb.cert.height != h.height || fb.cert.block_hash != hash {
                return Err(format!("block log does not link at height {n} (snapshot at height {})", state.height));
            }
            prev = hash;
            if tail.len() == keep {
                tail.pop_front();
            }
            tail.push_back(fb);
        }
        if n != state.height {
            return Err(format!("snapshot is at height {}, but the log has {n} blocks", state.height));
        }
        if let Some(last) = tail.back() {
            let h = &last.block.header;
            if state.last_block_hash != prev || state.state_root() != h.state_root || state.validators.hash() != h.validator_set_hash {
                return Err(format!("snapshot does not match block {}", state.height));
            }
            last.cert.verify(&state.chain_id, &state.validators).map_err(|e| format!("block {}: {e}", state.height))?;
        }
        self.pruned = n - tail.len() as u64;
        self.state = state;
        self.blocks = tail.into();
        self.mempool.clear();
        self.pending = None;
        self.validated.clear();
        self.executed = None;
        Ok(())
    }

    pub fn height(&self) -> u64 {
        self.state.height
    }

    /// `Some(reason)` when the next block needs a protocol version this node doesn't implement.
    /// The node must stop: it can neither validate nor safely propose from that height on.
    pub fn upgrade_halt(&self) -> Option<String> {
        let next = self.state.height + 1;
        let required = self.state.protocol_version_at(next);
        (required > self.max_protocol_version).then(|| {
            format!(
                "block {next} requires protocol version {required}, but this binary supports up to {}: install a release that implements version {required} and restart",
                self.max_protocol_version
            )
        })
    }

    pub fn validator_set(&self) -> &ValidatorSet {
        &self.state.validators
    }

    pub fn last_commit(&self) -> Option<CommitCertificate> {
        self.blocks.last().map(|b| b.cert.clone())
    }

    /// A finalised block, if it is still held in memory (see `keep_blocks`).
    pub fn block(&self, height: u64) -> Option<&FinalizedBlock> {
        height.checked_sub(self.pruned + 1).and_then(|i| self.blocks.get(i as usize))
    }

    pub fn mempool_len(&self) -> usize {
        self.mempool.len()
    }

    /// The queued transactions with these hashes, in the same order (`None` where not queued).
    /// Peers use it to rebuild a compact block proposal from their own mempool.
    pub fn mempool_txs(&self, hashes: &[Hash32]) -> Vec<Option<SignedTx>> {
        let index: HashMap<&Hash32, &SignedTx> = self.mempool.iter().map(|p| (&p.hash, &p.tx)).collect();
        hashes.iter().map(|h| index.get(h).map(|tx| (*tx).clone())).collect()
    }

    /// Admission: the transaction must execute successfully on top of the current state and every
    /// queued transaction, as if it were included in the next block. A transaction that would fail
    /// (balance, payload rules, node signatures, freshness, nonce gap) is refused with its
    /// execution error instead of being queued and silently dropped later.
    pub fn submit_tx(&mut self, tx: SignedTx) -> Result<Hash32, TxError> {
        let hash = tx.hash();
        if self.mempool.iter().any(|p| p.hash == hash) {
            return Ok(hash);
        }
        if self.mempool.len() >= MAX_MEMPOOL {
            return Err(TxError::Rejected("mempool full"));
        }
        let sender = tx.tx.sender();
        if self.mempool.iter().filter(|p| p.sender == sender).count() >= MAX_PENDING_PER_SENDER {
            return Err(TxError::Rejected("too many pending transactions from this sender"));
        }
        if tx.tx.chain_id != self.state.chain_id {
            return Err(TxError::ChainId);
        }
        if !tx.verify_signature() {
            return Err(TxError::Signature);
        }
        let (height, time_ms) = self.next_block_slot();
        // Nothing reads a root or a proof from the pending state, so its tree is never updated.
        self.pending_state().apply_tx_deferred(&tx, time_ms, height)?; // atomic: unchanged on Err
        self.mempool.push(Pooled { hash, sender, tx });
        Ok(hash)
    }

    /// Height and earliest timestamp of the block the mempool is feeding.
    fn next_block_slot(&self) -> (u64, u64) {
        (self.state.height + 1, self.now_ms.max(self.state.last_time_ms + 1))
    }

    /// The pending state, rebuilt after a block: queued transactions are replayed in admission
    /// order and any that no longer apply (stale, superseded, or behind one that failed) are
    /// evicted, so the mempool always matches what the pending state contains.
    fn pending_state(&mut self) -> &mut State {
        if self.pending.is_none() {
            let (height, time_ms) = self.next_block_slot();
            let mut pending = self.state.clone();
            pending.begin_block(height);
            self.mempool.retain(|p| pending.apply_tx_deferred(&p.tx, time_ms, height).is_ok());
            self.pending = Some(pending);
        }
        self.pending.as_mut().unwrap()
    }

    fn execute(&self, base: &State, block: &Block) -> Result<State, TxError> {
        let h = &block.header;
        let mut s = base.clone();
        s.begin_block(h.height);
        for tx in &block.txs {
            s.apply_tx_deferred(tx, h.time_ms, h.height)?;
        }
        // Brings the state tree up to date, once for everything the block wrote.
        s.finish_block(h.height, h.time_ms, h.proposer, block.last_commit.as_ref());
        Ok(s)
    }

    fn check_block(&self, block: &Block, live: bool) -> Result<State, String> {
        let h = &block.header;
        let s = &self.state;
        if h.chain_id != s.chain_id || h.height != s.height + 1 || h.prev_hash != s.last_block_hash {
            return Err("header does not extend our chain".into());
        }
        if h.time_ms <= s.last_time_ms {
            return Err("timestamp not monotonic".into());
        }
        if live && h.time_ms > self.now_ms + s.params.max_clock_drift_ms {
            return Err("timestamp too far in the future".into());
        }
        let required = s.protocol_version_at(h.height);
        if required > self.max_protocol_version {
            return Err(format!("block requires protocol version {required}; this binary supports up to {}", self.max_protocol_version));
        }
        if h.protocol_version != required {
            return Err(format!("block claims protocol version {}, but height {} requires {required}", h.protocol_version, h.height));
        }
        if h.validator_set_hash != s.validators.hash() || s.validators.get(&h.proposer).is_none() {
            return Err("bad validator set or proposer".into());
        }
        if block.txs.len() > s.params.max_txs_per_block as usize || h.tx_root != tx_root(&block.txs) {
            return Err("bad transaction list".into());
        }
        if h.last_commit_hash != commit_hash(&block.last_commit) {
            return Err("last commit hash mismatch".into());
        }
        match (&block.last_commit, h.height) {
            (None, 1) => {}
            (Some(c), _) if h.height > 1 => {
                if c.height != h.height - 1 || c.block_hash != h.prev_hash {
                    return Err("last commit certifies the wrong block".into());
                }
                c.verify(&s.chain_id, &s.validators).map_err(|e| format!("last commit: {e}"))?;
            }
            _ => return Err("missing or unexpected last commit".into()),
        }
        // Signatures this node has not checked yet (a block from a peer while catching up, or
        // from its own log at start-up) are checked on all cores first; `execute` then finds
        // them remembered. Nothing is decided here: `execute` makes every check itself.
        crypto::verify_all(&s.signature_jobs(&block.txs));
        let next = self.execute(s, block).map_err(|e| format!("tx failed: {e}"))?;
        if next.state_root() != h.state_root {
            return Err("state root mismatch".into());
        }
        Ok(next)
    }

    /// Full validation of a proposed block (re-executes every transaction).
    pub fn validate(&self, block: &Block) -> Result<(), String> {
        self.check_block(block, true).map(|_| ())
    }

    /// Append a finalised block after verifying its certificate and re-executing it.
    /// Used both by consensus and when replaying the on-disk log at start-up.
    pub fn apply_finalized(&mut self, fb: FinalizedBlock) -> Result<(), String> {
        if fb.cert.height != fb.block.header.height || fb.cert.block_hash != fb.block.hash() {
            return Err("certificate does not match block".into());
        }
        fb.cert.verify(&self.state.chain_id, &self.state.validators).map_err(|e| e.to_string())?;
        let hash = fb.block.hash();
        // A block this node validated as a proposal was executed then, on this same state, and
        // passed every check `check_block` makes here. Its result is used instead of executing
        // it again. Any other block (one received while catching up, or read from the log) is
        // checked and executed now.
        let mut next = match self.executed.take() {
            Some(e) if e.block_hash == hash && e.parent_root == self.state.state_root() => e.next,
            _ => self.check_block(&fb.block, false)?,
        };
        next.last_block_hash = hash; // not part of the state root
        self.state = next;
        let included: std::collections::HashSet<Hash32> = fb.block.txs.iter().map(|t| t.hash()).collect();
        let state = &self.state;
        self.mempool.retain(|p| !included.contains(&p.hash) && p.tx.tx.nonce >= state.account(&p.sender).nonce);
        self.pending = None;
        self.validated.clear();
        self.blocks.push(fb);
        // Drop old blocks in batches, so pruning costs O(1) per block.
        if self.blocks.len() > self.keep_blocks.saturating_mul(2) {
            let drop = self.blocks.len() - self.keep_blocks.max(1);
            self.blocks.drain(..drop);
            self.pruned += drop as u64;
        }
        Ok(())
    }

    pub fn build(&mut self, height: u64, last_commit: Option<CommitCertificate>) -> Block {
        let time_ms = self.now_ms.max(self.state.last_time_ms + 1);
        let mut state = self.state.clone();
        state.begin_block(height);
        let mut txs = Vec::new();
        // Admission order keeps each sender's nonces in sequence and dependencies (e.g. an
        // attestation after its contribution) in place. apply_tx is atomic, so a transaction that
        // fails here is skipped without copying the state for every trial.
        for p in &self.mempool {
            if txs.len() >= self.state.params.max_txs_per_block as usize {
                break;
            }
            if state.apply_tx_deferred(&p.tx, time_ms, height).is_ok() {
                txs.push(p.tx.clone());
            }
        }
        state.finish_block(height, time_ms, self.proposer, last_commit.as_ref());
        let state_root = state.state_root();
        let header = BlockHeader {
            chain_id: self.state.chain_id.clone(),
            height,
            time_ms,
            prev_hash: self.state.last_block_hash,
            proposer: self.proposer,
            tx_root: tx_root(&txs),
            state_root,
            last_commit_hash: commit_hash(&last_commit),
            validator_set_hash: self.state.validators.hash(),
            // A node that can't run the required version stamps its own maximum instead, so
            // upgraded validators reject the proposal rather than accept old-rule execution.
            protocol_version: state.protocol_version.min(self.max_protocol_version),
        };
        Block { header, txs, last_commit }
    }

    /// Receipt proof for a contribution against the latest finalised header.
    pub fn receipt_proof(&self, event_id: &Hash32) -> Option<ReceiptProof> {
        let fb = self.blocks.last()?;
        let (record, proof) = self.state.prove_contribution(event_id)?;
        Some(ReceiptProof { header: fb.block.header.clone(), cert: fb.cert.clone(), record, proof })
    }

    /// Proof of a node record (enrolment, class, lease, last heartbeat receipt) against the latest
    /// finalised header.
    pub fn node_proof(&self, node_id: &Address) -> Option<NodeProof> {
        let fb = self.blocks.last()?;
        let (record, proof) = self.state.prove_node(node_id)?;
        Some(NodeProof { header: fb.block.header.clone(), cert: fb.cert.clone(), record, proof })
    }
}

impl BlockApp for Chain {
    fn build_block(&mut self, height: u64, last_commit: Option<CommitCertificate>) -> Block {
        self.build(height, last_commit)
    }

    fn validate_block(&mut self, block: &Block) -> bool {
        let hash = block.hash();
        if let Some(v) = self.validated.get(&hash) {
            return *v;
        }
        let ok = match self.check_block(block, true) {
            Ok(next) => {
                self.executed = Some(Executed { block_hash: hash, parent_root: self.state.state_root(), next });
                true
            }
            Err(_) => false,
        };
        self.validated.insert(hash, ok);
        ok
    }

    fn commit_block(&mut self, block: &Block, cert: &CommitCertificate) {
        self.apply_finalized(FinalizedBlock { block: block.clone(), cert: cert.clone() })
            .expect("consensus committed a block that fails validation: local state is corrupt");
    }
}

/// Everything a light client needs to check a DePIN receipt against genesis alone.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ReceiptProof {
    pub header: BlockHeader,
    pub cert: CommitCertificate,
    pub record: ContributionRecord,
    pub proof: StateProof,
}

impl ReceiptProof {
    /// Checks: >2/3 of the genesis validator power finalised `header`, and `record` is a leaf
    /// of that header's state root. Proves inclusion and finality, not physical truth of the
    /// underlying claim (that is what the validator attestations inside `record` express).
    pub fn verify(&self, genesis: &Genesis) -> Result<(), String> {
        verify_inclusion(genesis, &self.header, &self.cert, &contribution_key(&self.record.event_id), &contribution_leaf(&self.record), &self.proof)
    }
}

/// Everything a light client needs to check a node record against genesis alone: that it was
/// enrolled, its class, and its lease and last heartbeat receipt as of a finalised block. Status
/// follows from the record and the header's time (`NodeRecord::status_at(header.time_ms)`).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct NodeProof {
    pub header: BlockHeader,
    pub cert: CommitCertificate,
    pub record: NodeRecord,
    pub proof: StateProof,
}

impl NodeProof {
    pub fn verify(&self, genesis: &Genesis) -> Result<(), String> {
        verify_inclusion(genesis, &self.header, &self.cert, &node_key(&self.record.node_id), &node_leaf(&self.record), &self.proof)
    }
}

/// >2/3 of the genesis validator power finalised `header`, and `leaf` sits at `key` in its state.
fn verify_inclusion(genesis: &Genesis, header: &BlockHeader, cert: &CommitCertificate, key: &Hash32, leaf: &Hash32, proof: &StateProof) -> Result<(), String> {
    let vset = genesis.validator_set()?;
    if header.chain_id != genesis.chain_id || header.validator_set_hash != vset.hash() {
        return Err("header is for a different chain or validator set".into());
    }
    if cert.height != header.height || cert.block_hash != header.hash() {
        return Err("certificate does not certify this header".into());
    }
    cert.verify(&genesis.chain_id, &vset).map_err(|e| e.to_string())?;
    let tree_root = smt::root_from_proof(key, leaf, &proof.siblings);
    if state_root_from(&proof.meta_leaf, &tree_root) != header.state_root {
        return Err("record is not included in the certified state root".into());
    }
    Ok(())
}
