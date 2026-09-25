//! `Chain`: the replicated application the consensus engine drives. It owns the state, the
//! finalised block log with commit certificates, and the mempool.

use std::collections::HashMap;

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::consensus::{BlockApp, CommitCertificate, ValidatorSet};
use crate::crypto::{Address, Hash32};
use crate::genesis::Genesis;
use crate::merkle::{self, MerkleProof};
use crate::state::{contribution_leaf, ContributionRecord, State, TxError};
use crate::types::{commit_hash, tx_root, Block, BlockHeader, SignedTx};

pub const MAX_MEMPOOL: usize = 10_000;

/// Highest protocol version this build implements. Raise it in the release that implements a
/// new version's rules; the chain switches only when a validator quorum schedules the upgrade.
pub const PROTOCOL_VERSION: u32 = 1;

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
    pub blocks: Vec<FinalizedBlock>,
    mempool: Vec<Pooled>,
    /// Local wall clock (ms). Drivers set this before each engine call.
    pub now_ms: u64,
    /// The proposer address this chain builds blocks for (our validator key).
    pub proposer: Address,
    /// Highest protocol version this node may execute (normally `PROTOCOL_VERSION`).
    pub max_protocol_version: u32,
    validated: HashMap<Hash32, bool>,
}

impl Chain {
    pub fn new(genesis: Genesis, proposer: Address) -> Result<Chain, String> {
        let state = State::from_genesis(&genesis)?;
        let now_ms = genesis.genesis_time_ms;
        Ok(Chain {
            genesis,
            state,
            blocks: Vec::new(),
            mempool: Vec::new(),
            now_ms,
            proposer,
            max_protocol_version: PROTOCOL_VERSION,
            validated: HashMap::new(),
        })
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

    pub fn block(&self, height: u64) -> Option<&FinalizedBlock> {
        height.checked_sub(1).and_then(|i| self.blocks.get(i as usize))
    }

    pub fn mempool_len(&self) -> usize {
        self.mempool.len()
    }

    /// Admission: the transaction must execute successfully against the current state plus the
    /// sender's already-queued transactions, as if it were included in the next block. A
    /// transaction that would fail (balance, payload rules, node signatures, freshness, nonce gap)
    /// is refused with its execution error instead of being queued and silently dropped later.
    pub fn submit_tx(&mut self, tx: SignedTx) -> Result<Hash32, TxError> {
        let hash = tx.hash();
        if self.mempool.iter().any(|p| p.hash == hash) {
            return Ok(hash);
        }
        if self.mempool.len() >= MAX_MEMPOOL {
            return Err(TxError::Rejected("mempool full"));
        }
        if tx.tx.chain_id != self.state.chain_id {
            return Err(TxError::ChainId);
        }
        if !tx.verify_signature() {
            return Err(TxError::Signature);
        }
        let sender = tx.tx.sender();
        self.dry_run(sender, &tx)?;
        self.mempool.push(Pooled { hash, sender, tx });
        Ok(hash)
    }

    /// Execute `tx` on a scratch copy of the state, after the sender's queued transactions in
    /// nonce order, at the next block's height and earliest possible time.
    fn dry_run(&self, sender: Address, tx: &SignedTx) -> Result<(), TxError> {
        let height = self.state.height + 1;
        let time_ms = self.now_ms.max(self.state.last_time_ms + 1);
        let mut queued: Vec<&SignedTx> = self.mempool.iter().filter(|p| p.sender == sender).map(|p| &p.tx).collect();
        queued.sort_by_key(|t| t.tx.nonce);
        let mut scratch = self.state.clone();
        scratch.begin_block(height);
        for t in queued {
            let _ = scratch.apply_tx(t, time_ms, height);
        }
        scratch.apply_tx(tx, time_ms, height)
    }

    fn execute(&self, base: &State, txs: &[SignedTx], time_ms: u64, height: u64) -> Result<State, TxError> {
        let mut s = base.clone();
        s.begin_block(height);
        for tx in txs {
            s.apply_tx(tx, time_ms, height)?;
        }
        s.height = height;
        s.last_time_ms = time_ms;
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
        let next = self.execute(s, &block.txs, h.time_ms, h.height).map_err(|e| format!("tx failed: {e}"))?;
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
        let mut next = self.check_block(&fb.block, false)?;
        next.last_block_hash = fb.block.hash(); // not part of the state root
        self.state = next;
        let included: std::collections::HashSet<Hash32> = fb.block.txs.iter().map(|t| t.hash()).collect();
        let state = &self.state;
        self.mempool.retain(|p| !included.contains(&p.hash) && p.tx.tx.nonce >= state.account(&p.sender).nonce);
        self.validated.clear();
        self.blocks.push(fb);
        Ok(())
    }

    pub fn build(&mut self, height: u64, last_commit: Option<CommitCertificate>) -> Block {
        let time_ms = self.now_ms.max(self.state.last_time_ms + 1);
        let mut pending: Vec<&Pooled> = self.mempool.iter().collect();
        pending.sort_by_key(|p| (p.sender, p.tx.tx.nonce));
        let mut state = self.state.clone();
        state.begin_block(height);
        let mut txs = Vec::new();
        for p in pending {
            if txs.len() >= self.state.params.max_txs_per_block as usize {
                break;
            }
            let mut trial = state.clone();
            if trial.apply_tx(&p.tx, time_ms, height).is_ok() {
                state = trial;
                txs.push(p.tx.clone());
            }
        }
        state.height = height;
        state.last_time_ms = time_ms;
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
        let ok = self.validate(block).is_ok();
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
    pub proof: MerkleProof,
}

impl ReceiptProof {
    /// Checks: >2/3 of the genesis validator power finalised `header`, and `record` is a leaf
    /// of that header's state root. Proves inclusion and finality, not physical truth of the
    /// underlying claim (that is what the validator attestations inside `record` express).
    pub fn verify(&self, genesis: &Genesis) -> Result<(), String> {
        let vset = genesis.validator_set()?;
        if self.header.chain_id != genesis.chain_id || self.header.validator_set_hash != vset.hash() {
            return Err("header is for a different chain or validator set".into());
        }
        if self.cert.height != self.header.height || self.cert.block_hash != self.header.hash() {
            return Err("certificate does not certify this header".into());
        }
        self.cert.verify(&genesis.chain_id, &vset).map_err(|e| e.to_string())?;
        if !merkle::verify(&self.header.state_root, &contribution_leaf(&self.record), &self.proof) {
            return Err("record is not included in the certified state root".into());
        }
        Ok(())
    }
}
