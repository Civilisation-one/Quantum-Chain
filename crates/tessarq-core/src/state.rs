//! Deterministic ledger state and transaction execution, including the DePIN contribution
//! lifecycle: enroll -> submit (quarantined) -> validator attestations -> accepted / rejected.
//!
//! Evidence validity and economics are kept separate (DePIN design requirement): a reward is
//! minted only after a >2/3-power validator quorum accepts a contribution, and the reward
//! schedule is a genesis parameter that may be zero.

use std::collections::{BTreeMap, BTreeSet};

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::consensus::{CommitCertificate, ValidatorSet};
use crate::crypto::{self, address_of, ctx, Address, Bytes, Hash32, PublicKey};
use crate::economics::{self, Economics, Vesting};
use crate::genesis::Genesis;
use crate::merkle;
use crate::recogniser::{self, FieldAssessment};
use crate::smt::Smt;
use crate::thinline::{EvidenceLabel, ExperimentRecord};
use crate::types::{
    AssetDefinition, AssetId, BridgeApproval, ContributionEvent, EnrollmentPayload, HeartbeatPayload, NodeClass, NodeHealth, ResourceClass, SignedTx,
    TxPayload, UpgradePlan, Verdict,
};

/// Protocol version every chain starts at.
pub const GENESIS_PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ChainParams {
    pub min_fee: u64,
    pub max_txs_per_block: u32,
    /// Contribution windows must end no earlier than this before block time...
    pub event_max_age_ms: u64,
    /// ...and no later than this after it.
    pub event_max_future_ms: u64,
    /// Attestations are accepted for this many blocks after submission.
    pub attestation_window_blocks: u64,
    pub policy_version: u32,
    /// Reward per unit of `quantity`, per resource class. Absent class => no reward.
    pub reward_per_unit: BTreeMap<ResourceClass, u64>,
    pub max_reward_per_event: u64,
    /// Accepted block timestamps may lead the validator's clock by at most this much.
    pub max_clock_drift_ms: u64,
    /// A heartbeat may request a lease no shorter than this...
    pub min_lease_ms: u64,
    /// ...and no longer than this; an unrenewed node goes offline when its lease runs out.
    pub max_lease_ms: u64,
    /// Fee recipients and split (TOKENOMICS.md).
    pub economics: Economics,
    /// An upgrade must be scheduled at least this many blocks before it activates, so operators
    /// have time to install the new binary.
    pub min_upgrade_lead_blocks: u64,
}

impl Default for ChainParams {
    fn default() -> Self {
        ChainParams {
            min_fee: 10,
            max_txs_per_block: 500,
            event_max_age_ms: 5 * 60 * 1000,
            event_max_future_ms: 30 * 1000,
            attestation_window_blocks: 1000,
            policy_version: 1,
            reward_per_unit: [
                (ResourceClass::Compute, 100),
                (ResourceClass::Storage, 10),
                (ResourceClass::Network, 10),
                (ResourceClass::Sensor, 50),
                (ResourceClass::Research, 200),
            ]
            .into_iter()
            .collect(),
            max_reward_per_event: 1_000_000,
            max_clock_drift_ms: 10_000,
            min_lease_ms: 1_000,
            max_lease_ms: 24 * 60 * 60 * 1000,
            economics: Economics::default(),
            min_upgrade_lead_blocks: 3600,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Account {
    pub balance: u64,
    pub nonce: u64,
    /// Locked part of `balance`, released over time; only the vested remainder can be spent.
    pub vesting: Option<Vesting>,
}

impl Account {
    pub fn spendable(&self, now_ms: u64) -> u64 {
        self.balance.saturating_sub(self.vesting.map_or(0, |v| v.unvested(now_ms)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct AssetRecord {
    pub id: AssetId,
    pub definition: AssetDefinition,
    /// Outstanding bridged units on Tessarq. This changes only on bridge mint/burn.
    pub supply: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct AssetBalance {
    pub owner: Address,
    pub asset: AssetId,
    pub amount: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct BridgeDepositRecord {
    pub deposit_id: Hash32,
    pub asset: AssetId,
    pub to: Address,
    pub amount: u64,
    pub height: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct BridgeWithdrawalRecord {
    pub withdrawal_id: u64,
    pub asset: AssetId,
    pub from: Address,
    pub amount: u64,
    pub eth_recipient: Bytes,
    pub height: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct NodeRecord {
    pub node_id: Address,
    pub operator: Address,
    pub public_key: PublicKey,
    pub resource: ResourceClass,
    pub capability: String,
    pub revoked: bool,
    pub last_sequence: u64,
    pub enrolled_height: u64,
    pub heartbeat_sequence: u64,
    pub last_heartbeat_ms: Option<u64>,
    pub lease_expires_at_ms: Option<u64>,
    pub health: Option<NodeHealth>,
    pub last_heartbeat_receipt: Option<Hash32>,
    pub node_class: NodeClass,
    pub simulated: bool,
}

/// The public audit projection of a node (Developer 8 task 8.09): lifecycle status and receipts,
/// without the operator account or the node's public key. Everything on-chain is readable by
/// anyone running a full node, so this limits what public views display; it is not
/// confidentiality. `/node/{id}/proof` returns the full record, which a proof needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeView {
    pub node_id: Address,
    pub node_class: NodeClass,
    pub simulated: bool,
    pub resource: ResourceClass,
    pub capability: String,
    pub status: NodeStatus,
    /// Status is evaluated at this finalised block (height and time), so every honest node
    /// reports the same status for the same height.
    pub status_as_of_height: u64,
    pub status_as_of_ms: u64,
    pub enrolled_height: u64,
    pub lease_expires_at_ms: Option<u64>,
    pub last_heartbeat_ms: Option<u64>,
    pub heartbeat_sequence: u64,
    /// Sequence of the last accepted contribution.
    pub last_sequence: u64,
    pub last_heartbeat_receipt: Option<Hash32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    Pending,
    Active,
    Degraded,
    Offline,
    Revoked,
}

impl NodeRecord {
    pub fn public_view(&self, height: u64, time_ms: u64) -> NodeView {
        NodeView {
            node_id: self.node_id,
            node_class: self.node_class,
            simulated: self.simulated,
            resource: self.resource,
            capability: self.capability.clone(),
            status: self.status_at(time_ms),
            status_as_of_height: height,
            status_as_of_ms: time_ms,
            enrolled_height: self.enrolled_height,
            lease_expires_at_ms: self.lease_expires_at_ms,
            last_heartbeat_ms: self.last_heartbeat_ms,
            heartbeat_sequence: self.heartbeat_sequence,
            last_sequence: self.last_sequence,
            last_heartbeat_receipt: self.last_heartbeat_receipt,
        }
    }

    pub fn status_at(&self, now_ms: u64) -> NodeStatus {
        if self.revoked {
            return NodeStatus::Revoked;
        }
        let Some(expires) = self.lease_expires_at_ms else {
            return NodeStatus::Pending;
        };
        if now_ms > expires {
            return NodeStatus::Offline;
        }
        match self.health {
            Some(NodeHealth::Degraded) => NodeStatus::Degraded,
            _ => NodeStatus::Active,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContributionStatus {
    Quarantined,
    Accepted,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Attestation {
    pub validator: Address,
    pub verdict: Verdict,
    pub label: EvidenceLabel,
    pub height: u64,
}

/// The on-chain receipt for a contribution; provable against a committed state root.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ContributionRecord {
    pub event_id: Hash32,
    pub event: ContributionEvent,
    pub operator: Address,
    pub status: ContributionStatus,
    pub assessment: Option<FieldAssessment>,
    pub attestations: Vec<Attestation>,
    pub submitted_height: u64,
    pub finalized_height: Option<u64>,
    pub final_label: Option<EvidenceLabel>,
    pub reward: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ExperimentEntry {
    pub id: Hash32,
    pub submitter: Address,
    pub height: u64,
    pub record: ExperimentRecord,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TxError {
    #[error("wrong chain id")]
    ChainId,
    #[error("invalid signature")]
    Signature,
    #[error("bad nonce: expected {expected}, got {got}")]
    Nonce { expected: u64, got: u64 },
    #[error("fee below minimum {0}")]
    Fee(u64),
    #[error("insufficient balance")]
    Balance,
    #[error("{0}")]
    Rejected(&'static str),
}

use TxError::Rejected;

/// A state map that records which keys were written, so only those leaves are rehashed into the
/// state tree. Reads go through `Deref`; every write must use the methods below.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracked<V> {
    map: BTreeMap<Hash32, V>,
    dirty: BTreeSet<Hash32>,
}

impl<V> Default for Tracked<V> {
    fn default() -> Self {
        Tracked { map: BTreeMap::new(), dirty: BTreeSet::new() }
    }
}

impl<V> From<BTreeMap<Hash32, V>> for Tracked<V> {
    fn from(map: BTreeMap<Hash32, V>) -> Self {
        Tracked { map, dirty: BTreeSet::new() }
    }
}

impl<V> std::ops::Deref for Tracked<V> {
    type Target = BTreeMap<Hash32, V>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl<V> Tracked<V> {
    pub fn get_mut(&mut self, k: &Hash32) -> Option<&mut V> {
        let v = self.map.get_mut(k)?;
        self.dirty.insert(*k);
        Some(v)
    }

    pub fn insert(&mut self, k: Hash32, v: V) -> Option<V> {
        self.dirty.insert(k);
        self.map.insert(k, v)
    }

    pub fn entry_or_default(&mut self, k: Hash32) -> &mut V
    where
        V: Default,
    {
        self.dirty.insert(k);
        self.map.entry(k).or_default()
    }
}

/// Everything a light client needs, besides the header, to recompute a state root from one leaf.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct StateProof {
    /// Hash of the chain-wide metadata leaf (height, time, params, validators, supply, upgrades).
    pub meta_leaf: Hash32,
    /// Sibling hashes from the state tree's root down to the leaf.
    pub siblings: Vec<Hash32>,
}

/// State root = H(meta leaf, root of the sparse Merkle tree over accounts, nodes, contributions
/// and experiments).
pub fn state_root_from(meta_leaf: &Hash32, tree_root: &Hash32) -> Hash32 {
    crypto::hash_parts(b"tessarq/state-root/v1", &[&meta_leaf.0, &tree_root.0])
}

/// Position of a state entry in the tree.
pub fn tree_key(tag: u8, key: &Hash32) -> Hash32 {
    crypto::hash_parts(b"tessarq/state-key/v1", &[&[tag], &key.0])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub chain_id: String,
    pub height: u64,
    pub last_block_hash: Hash32,
    pub last_time_ms: u64,
    pub params: ChainParams,
    pub validators: ValidatorSet,
    pub accounts: Tracked<Account>,
    pub nodes: Tracked<NodeRecord>,
    pub contributions: Tracked<ContributionRecord>,
    pub experiments: Tracked<ExperimentEntry>,
    pub assets: Tracked<AssetRecord>,
    pub asset_balances: Tracked<AssetBalance>,
    pub bridge_deposits: Tracked<BridgeDepositRecord>,
    pub bridge_withdrawals: Tracked<BridgeWithdrawalRecord>,
    pub next_bridge_withdrawal_id: u64,
    pub total_supply: u64,
    pub burned: u64,
    /// Fees collected in the current block, split at `finish_block` (always 0 between blocks).
    pub collected_fees: u64,
    /// Protocol version in force for the current block.
    pub protocol_version: u32,
    /// Upgrade agreed by a validator quorum, waiting for its activation height.
    pub scheduled_upgrade: Option<UpgradePlan>,
    /// Each validator's current upgrade signal: `Some(plan)` to schedule, `None` to cancel.
    pub upgrade_signals: BTreeMap<Address, Option<UpgradePlan>>,
    /// Authenticated index of all consensus entry maps, kept in step after every transaction.
    tree: Smt,
}

const SNAPSHOT_MAGIC: &[u8; 8] = b"TSRQSNAP";
/// Raise whenever `State`'s snapshot body changes; nodes then fall back to replaying the log.
pub const SNAPSHOT_FORMAT: u32 = 3;
const SNAPSHOT_DOMAIN: &[u8] = b"tessarq/snapshot/v1";
const SNAPSHOT_HEADER_LEN: usize = 8 + 4 + 32;

const TAG_META: u8 = 0;
const TAG_ACCOUNT: u8 = 1;
const TAG_NODE: u8 = 2;
const TAG_CONTRIBUTION: u8 = 3;
const TAG_EXPERIMENT: u8 = 4;
const TAG_ASSET: u8 = 5;
const TAG_ASSET_BALANCE: u8 = 6;
const TAG_BRIDGE_DEPOSIT: u8 = 7;
const TAG_BRIDGE_WITHDRAWAL: u8 = 8;

pub fn state_leaf<V: BorshSerialize>(tag: u8, key: &[u8], value: &V) -> Hash32 {
    merkle::leaf_hash(&borsh::to_vec(&(tag, key, value)).unwrap())
}

pub fn node_leaf(record: &NodeRecord) -> Hash32 {
    state_leaf(TAG_NODE, &record.node_id.0, record)
}

/// Tree position of a node record.
pub fn node_key(node_id: &Address) -> Hash32 {
    tree_key(TAG_NODE, node_id)
}

pub fn contribution_leaf(record: &ContributionRecord) -> Hash32 {
    state_leaf(TAG_CONTRIBUTION, &record.event_id.0, record)
}

/// Tree position of a contribution record.
pub fn contribution_key(event_id: &Hash32) -> Hash32 {
    tree_key(TAG_CONTRIBUTION, event_id)
}

pub fn asset_balance_key(owner: &Address, asset: &AssetId) -> Hash32 {
    crypto::hash_borsh(b"tessarq/asset-balance-key/v1", &(owner, asset))
}

fn bridge_withdrawal_key(withdrawal_id: u64) -> Hash32 {
    crypto::hash_borsh(b"tessarq/bridge-withdrawal-key/v1", &withdrawal_id)
}

impl State {
    pub fn from_genesis(g: &Genesis) -> Result<State, String> {
        let validators = g.validator_set()?;
        g.params.economics.validate()?;
        let mut accounts = Tracked::default();
        let mut total_supply = 0u64;
        for a in &g.accounts {
            total_supply = total_supply.checked_add(a.balance).ok_or("genesis supply overflow")?;
            if a.vesting.is_some_and(|v| v.locked > a.balance) {
                return Err(format!("genesis account {} locks more than its balance", a.address));
            }
            if accounts.map.insert(a.address, Account { balance: a.balance, nonce: 0, vesting: a.vesting }).is_some() {
                return Err(format!("genesis account {} appears twice", a.address));
            }
        }
        if total_supply != economics::TOTAL_SUPPLY {
            return Err(format!("genesis allocates {total_supply} units; the supply is exactly {} (1B TSRQ)", economics::TOTAL_SUPPLY));
        }
        let tree = Smt::from_entries(accounts.iter().map(|(k, v)| (tree_key(TAG_ACCOUNT, k), state_leaf(TAG_ACCOUNT, &k.0, v))).collect());
        Ok(State {
            chain_id: g.chain_id.clone(),
            height: 0,
            last_block_hash: g.hash(),
            last_time_ms: g.genesis_time_ms,
            params: g.params.clone(),
            validators,
            accounts,
            nodes: Tracked::default(),
            contributions: Tracked::default(),
            experiments: Tracked::default(),
            assets: Tracked::default(),
            asset_balances: Tracked::default(),
            bridge_deposits: Tracked::default(),
            bridge_withdrawals: Tracked::default(),
            next_bridge_withdrawal_id: 0,
            total_supply,
            burned: 0,
            collected_fees: 0,
            protocol_version: GENESIS_PROTOCOL_VERSION,
            scheduled_upgrade: None,
            upgrade_signals: BTreeMap::new(),
            tree,
        })
    }

    /// Protocol version that a block at `height` must follow.
    pub fn protocol_version_at(&self, height: u64) -> u32 {
        match self.scheduled_upgrade {
            Some(u) if height >= u.activation_height => u.version,
            _ => self.protocol_version,
        }
    }

    /// Start-of-block transition: activate a scheduled upgrade whose height has arrived. Every
    /// execution path (block building, validation, admission dry-runs) calls this first.
    pub fn begin_block(&mut self, height: u64) {
        if let Some(u) = self.scheduled_upgrade.filter(|u| height >= u.activation_height) {
            self.protocol_version = u.version;
            self.scheduled_upgrade = None;
        }
    }

    /// End-of-block transition, run by every execution path after the block's transactions:
    /// split the collected fees (TOKENOMICS.md) and advance height and time. Validators' share goes
    /// to the signers of `last_commit` (the parent block's certificate) pro rata by power, or to
    /// the whole set at height 1; every rounding remainder goes to the proposer.
    pub fn finish_block(&mut self, height: u64, time_ms: u64, proposer: Address, last_commit: Option<&CommitCertificate>) {
        let fees = std::mem::take(&mut self.collected_fees);
        if fees > 0 {
            let e = self.params.economics.clone();
            let split = economics::split_fees(fees, self.total_supply, &e);
            self.accounts.entry_or_default(e.platform).balance += split.platform;
            for d in &e.developers {
                self.accounts.entry_or_default(*d).balance += split.per_developer;
            }
            self.accounts.entry_or_default(economics::insurance_fund()).balance += split.insurance;
            self.total_supply -= split.burned;
            self.burned += split.burned;

            let signers: BTreeSet<Address> = match last_commit {
                Some(c) => c.precommits.iter().filter(|v| v.block_hash == Some(c.block_hash)).map(|v| v.validator).collect(),
                None => self.validators.validators.iter().map(|v| v.address).collect(),
            };
            let weights: Vec<(Address, u64)> = signers.into_iter().map(|a| (a, self.validators.power_of(&a))).filter(|(_, p)| *p > 0).collect();
            let total: u64 = weights.iter().map(|(_, p)| p).sum();
            let mut paid = 0;
            for (a, p) in &weights {
                let share = (split.validators as u128 * *p as u128 / total.max(1) as u128) as u64;
                self.accounts.entry_or_default(*a).balance += share;
                paid += share;
            }
            self.accounts.entry_or_default(proposer).balance += split.validators - paid;
            self.flush();
        }
        self.height = height;
        self.last_time_ms = time_ms;
    }

    /// Guard for version-gated rules: `self.require_protocol(2)?` rejects a payload or rule
    /// until protocol version 2 is active.
    pub fn require_protocol(&self, version: u32) -> Result<(), TxError> {
        if self.protocol_version < version {
            return Err(Rejected("not available before a later protocol version"));
        }
        Ok(())
    }

    fn meta_leaf(&self) -> Hash32 {
        // last_block_hash is excluded: a header cannot commit to its own hash.
        //
        // A v3-capable binary must reproduce v1/v2 state roots exactly before activation. The
        // bridge withdrawal sequence therefore enters consensus metadata only once v3 is active.
        if self.protocol_version < 3 {
            let meta = (
                (&self.chain_id, self.height, self.last_time_ms, &self.params, &self.validators, self.total_supply, self.burned, self.collected_fees),
                (self.protocol_version, &self.scheduled_upgrade, &self.upgrade_signals),
            );
            return state_leaf(TAG_META, b"meta", &meta);
        }
        let meta = (
            (&self.chain_id, self.height, self.last_time_ms, &self.params, &self.validators, self.total_supply, self.burned, self.collected_fees),
            (self.protocol_version, &self.scheduled_upgrade, &self.upgrade_signals, self.next_bridge_withdrawal_id),
        );
        state_leaf(TAG_META, b"meta", &meta)
    }

    /// Rehash the entries written since the last flush into the state tree.
    fn flush(&mut self) {
        fn sync<V: BorshSerialize>(tree: &mut Smt, tag: u8, m: &mut Tracked<V>) {
            for k in std::mem::take(&mut m.dirty) {
                tree.set(&tree_key(tag, &k), m.map.get(&k).map(|v| state_leaf(tag, &k.0, v)));
            }
        }
        sync(&mut self.tree, TAG_ACCOUNT, &mut self.accounts);
        sync(&mut self.tree, TAG_NODE, &mut self.nodes);
        sync(&mut self.tree, TAG_CONTRIBUTION, &mut self.contributions);
        sync(&mut self.tree, TAG_EXPERIMENT, &mut self.experiments);
        sync(&mut self.tree, TAG_ASSET, &mut self.assets);
        sync(&mut self.tree, TAG_ASSET_BALANCE, &mut self.asset_balances);
        sync(&mut self.tree, TAG_BRIDGE_DEPOSIT, &mut self.bridge_deposits);
        sync(&mut self.tree, TAG_BRIDGE_WITHDRAWAL, &mut self.bridge_withdrawals);
    }

    /// O(1): the tree is kept current after every transaction; only the small metadata leaf is
    /// hashed here.
    pub fn state_root(&self) -> Hash32 {
        debug_assert!(
            self.accounts.dirty.is_empty()
                && self.nodes.dirty.is_empty()
                && self.contributions.dirty.is_empty()
                && self.experiments.dirty.is_empty()
                && self.assets.dirty.is_empty()
                && self.asset_balances.dirty.is_empty()
                && self.bridge_deposits.dirty.is_empty()
                && self.bridge_withdrawals.dirty.is_empty(),
            "state tree not flushed"
        );
        state_root_from(&self.meta_leaf(), &self.tree.root())
    }

    pub fn prove_node(&self, node_id: &Address) -> Option<(NodeRecord, StateProof)> {
        let record = self.nodes.get(node_id)?;
        let (_, siblings) = self.tree.prove(&node_key(node_id))?;
        Some((record.clone(), StateProof { meta_leaf: self.meta_leaf(), siblings }))
    }

    pub fn prove_contribution(&self, event_id: &Hash32) -> Option<(ContributionRecord, StateProof)> {
        let record = self.contributions.get(event_id)?;
        let (_, siblings) = self.tree.prove(&tree_key(TAG_CONTRIBUTION, event_id))?;
        Some((record.clone(), StateProof { meta_leaf: self.meta_leaf(), siblings }))
    }

    /// Recompute the root from the maps alone (test and audit use): must equal `state_root`.
    pub fn state_root_from_scratch(&self) -> Hash32 {
        let mut entries = Vec::new();
        entries.extend(self.accounts.iter().map(|(k, v)| (tree_key(TAG_ACCOUNT, k), state_leaf(TAG_ACCOUNT, &k.0, v))));
        entries.extend(self.nodes.iter().map(|(k, v)| (tree_key(TAG_NODE, k), state_leaf(TAG_NODE, &k.0, v))));
        entries.extend(self.contributions.iter().map(|(k, v)| (tree_key(TAG_CONTRIBUTION, k), state_leaf(TAG_CONTRIBUTION, &k.0, v))));
        entries.extend(self.experiments.iter().map(|(k, v)| (tree_key(TAG_EXPERIMENT, k), state_leaf(TAG_EXPERIMENT, &k.0, v))));
        entries.extend(self.assets.iter().map(|(k, v)| (tree_key(TAG_ASSET, k), state_leaf(TAG_ASSET, &k.0, v))));
        entries.extend(self.asset_balances.iter().map(|(k, v)| (tree_key(TAG_ASSET_BALANCE, k), state_leaf(TAG_ASSET_BALANCE, &k.0, v))));
        entries.extend(self.bridge_deposits.iter().map(|(k, v)| (tree_key(TAG_BRIDGE_DEPOSIT, k), state_leaf(TAG_BRIDGE_DEPOSIT, &k.0, v))));
        entries.extend(self.bridge_withdrawals.iter().map(|(k, v)| (tree_key(TAG_BRIDGE_WITHDRAWAL, k), state_leaf(TAG_BRIDGE_WITHDRAWAL, &k.0, v))));
        state_root_from(&self.meta_leaf(), &Smt::from_entries(entries).root())
    }

    /// Serialise the state between blocks for an on-disk snapshot: `SNAPSHOT_MAGIC`, the format
    /// version, a SHA3 checksum of the body, then the body. The state tree isn't stored; it's
    /// rebuilt from the maps on load.
    pub fn encode_snapshot(&self) -> Vec<u8> {
        assert_eq!(self.collected_fees, 0, "snapshots are taken between blocks");
        let body = borsh::to_vec(&(
            (&self.chain_id, self.height, &self.last_block_hash, self.last_time_ms, &self.params, &self.validators),
            (&self.accounts.map, &self.nodes.map, &self.contributions.map, &self.experiments.map),
            (&self.assets.map, &self.asset_balances.map, &self.bridge_deposits.map, &self.bridge_withdrawals.map),
            (self.next_bridge_withdrawal_id, self.total_supply, self.burned, self.protocol_version, &self.scheduled_upgrade, &self.upgrade_signals),
        ))
        .expect("borsh encoding into Vec cannot fail");
        let mut out = Vec::with_capacity(SNAPSHOT_HEADER_LEN + body.len());
        out.extend_from_slice(SNAPSHOT_MAGIC);
        out.extend_from_slice(&SNAPSHOT_FORMAT.to_le_bytes());
        out.extend_from_slice(&crypto::hash(SNAPSHOT_DOMAIN, &body).0);
        out.extend(body);
        out
    }

    /// Inverse of `encode_snapshot`. Checks framing and checksum only: whether the state belongs
    /// to a given chain is `Chain::restore`'s job.
    pub fn decode_snapshot(bytes: &[u8]) -> Result<State, String> {
        if bytes.len() < SNAPSHOT_HEADER_LEN || &bytes[..8] != SNAPSHOT_MAGIC {
            return Err("not a Tessarq state snapshot".into());
        }
        let format = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        if format != SNAPSHOT_FORMAT {
            return Err(format!("snapshot format {format}; this build reads format {SNAPSHOT_FORMAT}"));
        }
        let body = &bytes[SNAPSHOT_HEADER_LEN..];
        if crypto::hash(SNAPSHOT_DOMAIN, body).0[..] != bytes[12..SNAPSHOT_HEADER_LEN] {
            return Err("snapshot checksum mismatch".into());
        }
        type Body = (
            (String, u64, Hash32, u64, ChainParams, ValidatorSet),
            (BTreeMap<Hash32, Account>, BTreeMap<Hash32, NodeRecord>, BTreeMap<Hash32, ContributionRecord>, BTreeMap<Hash32, ExperimentEntry>),
            (BTreeMap<Hash32, AssetRecord>, BTreeMap<Hash32, AssetBalance>, BTreeMap<Hash32, BridgeDepositRecord>, BTreeMap<Hash32, BridgeWithdrawalRecord>),
            (u64, u64, u64, u32, Option<UpgradePlan>, BTreeMap<Address, Option<UpgradePlan>>),
        );
        let (
            (chain_id, height, last_block_hash, last_time_ms, params, validators),
            (accounts, nodes, contributions, experiments),
            (assets, asset_balances, bridge_deposits, bridge_withdrawals),
            (next_bridge_withdrawal_id, total_supply, burned, protocol_version, scheduled_upgrade, upgrade_signals),
        ): Body = borsh::from_slice(body).map_err(|e| format!("corrupt snapshot: {e}"))?;
        let mut s = State {
            chain_id,
            height,
            last_block_hash,
            last_time_ms,
            params,
            validators,
            accounts: Tracked::from(accounts),
            nodes: Tracked::from(nodes),
            contributions: Tracked::from(contributions),
            experiments: Tracked::from(experiments),
            assets: Tracked::from(assets),
            asset_balances: Tracked::from(asset_balances),
            bridge_deposits: Tracked::from(bridge_deposits),
            bridge_withdrawals: Tracked::from(bridge_withdrawals),
            next_bridge_withdrawal_id,
            total_supply,
            burned,
            collected_fees: 0,
            protocol_version,
            scheduled_upgrade,
            upgrade_signals,
            tree: Smt::default(),
        };
        s.rebuild_tree();
        Ok(s)
    }

    fn rebuild_tree(&mut self) {
        fn leaves<V: BorshSerialize>(out: &mut Vec<(Hash32, Hash32)>, tag: u8, m: &Tracked<V>) {
            out.extend(m.iter().map(|(k, v)| (tree_key(tag, k), state_leaf(tag, &k.0, v))));
        }
        let mut entries = Vec::new();
        leaves(&mut entries, TAG_ACCOUNT, &self.accounts);
        leaves(&mut entries, TAG_NODE, &self.nodes);
        leaves(&mut entries, TAG_CONTRIBUTION, &self.contributions);
        leaves(&mut entries, TAG_EXPERIMENT, &self.experiments);
        leaves(&mut entries, TAG_ASSET, &self.assets);
        leaves(&mut entries, TAG_ASSET_BALANCE, &self.asset_balances);
        leaves(&mut entries, TAG_BRIDGE_DEPOSIT, &self.bridge_deposits);
        leaves(&mut entries, TAG_BRIDGE_WITHDRAWAL, &self.bridge_withdrawals);
        self.tree = Smt::from_entries(entries);
    }

    pub fn account(&self, a: &Address) -> Account {
        self.accounts.get(a).cloned().unwrap_or_default()
    }

    pub fn asset(&self, asset: &AssetId) -> Option<&AssetRecord> {
        self.assets.get(asset)
    }

    pub fn asset_balance(&self, owner: &Address, asset: &AssetId) -> u64 {
        self.asset_balances.get(&asset_balance_key(owner, asset)).map_or(0, |b| b.amount)
    }

    pub fn bridge_deposit(&self, deposit_id: &Hash32) -> Option<&BridgeDepositRecord> {
        self.bridge_deposits.get(deposit_id)
    }

    pub fn bridge_withdrawal(&self, withdrawal_id: u64) -> Option<&BridgeWithdrawalRecord> {
        self.bridge_withdrawals.get(&bridge_withdrawal_key(withdrawal_id))
    }

    /// Validate and apply one transaction atomically: on `Err` the state is unchanged.
    /// Block building and mempool admission rely on this to apply transactions in place instead of
    /// on copies, so every handler must finish all checks before its first write (tested by
    /// `tests/atomicity.rs`).
    pub fn apply_tx(&mut self, stx: &SignedTx, block_time_ms: u64, height: u64) -> Result<(), TxError> {
        let r = self.apply_tx_unflushed(stx, block_time_ms, height);
        // Also on Err: a handler may have touched (not changed) an entry before rejecting.
        self.flush();
        r
    }

    fn apply_tx_unflushed(&mut self, stx: &SignedTx, block_time_ms: u64, height: u64) -> Result<(), TxError> {
        let tx = &stx.tx;
        if tx.chain_id != self.chain_id {
            return Err(TxError::ChainId);
        }
        let required = economics::min_fee(self.params.min_fee, self.protocol_version, borsh::object_length(stx).unwrap_or(usize::MAX));
        if tx.fee < required {
            return Err(TxError::Fee(required));
        }
        let sender = tx.sender();
        let acct = self.account(&sender);
        if tx.nonce != acct.nonce {
            return Err(TxError::Nonce { expected: acct.nonce, got: tx.nonce });
        }
        let available = acct.spendable(block_time_ms);
        if available < tx.fee {
            return Err(TxError::Balance);
        }
        if !stx.verify_signature() {
            return Err(TxError::Signature);
        }
        // Payload checks run against the vested balance minus fee; every handler validates fully
        // before its first mutation, so an Err leaves state untouched.
        let spendable = available - tx.fee;
        self.apply_payload(sender, spendable, &tx.payload, block_time_ms, height)?;
        let a = self.accounts.entry_or_default(sender);
        a.balance -= tx.fee;
        a.nonce += 1;
        // Split among platform, developers, burn and validators when the block finishes.
        self.collected_fees += tx.fee;
        Ok(())
    }

    fn apply_payload(&mut self, sender: Address, spendable: u64, payload: &TxPayload, now: u64, height: u64) -> Result<(), TxError> {
        match payload {
            TxPayload::Transfer { to, amount } => {
                if *amount == 0 {
                    return Err(Rejected("zero transfer"));
                }
                if spendable < *amount {
                    return Err(TxError::Balance);
                }
                if *to != sender {
                    // Compute the credit before debiting anyone: apply_tx must never fail mid-write.
                    let credited = self.account(to).balance.checked_add(*amount).ok_or(Rejected("balance overflow"))?;
                    self.accounts.entry_or_default(sender).balance -= amount;
                    self.accounts.entry_or_default(*to).balance = credited;
                }
                Ok(())
            }
            TxPayload::EnrollNode { node_public_key, resource, capability, node_class, simulated, node_signature } => {
                if capability.is_empty() || capability.len() > 256 {
                    return Err(Rejected("capability must be 1..=256 bytes"));
                }
                let node_id = address_of(node_public_key);
                if node_id == sender {
                    return Err(Rejected("operator and node keys must differ"));
                }
                if self.nodes.contains_key(&node_id) {
                    return Err(Rejected("node already enrolled"));
                }
                let payload = EnrollmentPayload {
                    chain_id: self.chain_id.clone(),
                    operator: sender,
                    node_id,
                    resource: *resource,
                    capability: capability.clone(),
                    node_class: *node_class,
                    simulated: *simulated,
                };
                if !crypto::verify(node_public_key, ctx::ENROLL, &borsh::to_vec(&payload).unwrap(), node_signature) {
                    return Err(Rejected("node enrollment signature invalid"));
                }
                self.nodes.insert(
                    node_id,
                    NodeRecord {
                        node_id,
                        operator: sender,
                        public_key: node_public_key.clone(),
                        resource: *resource,
                        capability: capability.clone(),
                        revoked: false,
                        last_sequence: 0,
                        enrolled_height: height,
                        heartbeat_sequence: 0,
                        last_heartbeat_ms: None,
                        lease_expires_at_ms: None,
                        health: None,
                        last_heartbeat_receipt: None,
                        node_class: *node_class,
                        simulated: *simulated,
                    },
                );
                Ok(())
            }
            TxPayload::RevokeNode { node_id } => {
                let node = self.nodes.get_mut(node_id).ok_or(Rejected("unknown node"))?;
                if node.operator != sender {
                    return Err(Rejected("only the enrolling operator may revoke"));
                }
                if node.revoked {
                    return Err(Rejected("node already revoked"));
                }
                node.revoked = true;
                Ok(())
            }
            TxPayload::Heartbeat { heartbeat, node_signature } => self.apply_heartbeat(heartbeat, node_signature, now),
            TxPayload::SubmitContribution { event, node_signature } => self.submit_contribution(event, node_signature, now, height),
            TxPayload::Attest { event_id, verdict, label } => self.attest(sender, event_id, *verdict, *label, height),
            TxPayload::RecordExperiment { record } => {
                record.validate().map_err(Rejected)?;
                let id = crypto::hash_borsh(b"tessarq/thinline/experiment/v1", &(&self.chain_id, record));
                if self.experiments.contains_key(&id) {
                    return Err(Rejected("experiment already recorded"));
                }
                self.experiments.insert(id, ExperimentEntry { id, submitter: sender, height, record: record.clone() });
                Ok(())
            }
            TxPayload::SignalUpgrade { plan } => self.signal_upgrade(sender, *plan, height),
            TxPayload::TransferAsset { asset, to, amount } => self.transfer_asset(sender, asset, *to, *amount),
            TxPayload::RegisterAsset { asset, approvals } => self.register_asset(asset, approvals),
            TxPayload::BridgeMint { deposit_id, asset, to, amount, approvals } => self.bridge_mint(deposit_id, asset, *to, *amount, approvals, height),
            TxPayload::BridgeBurn { asset, amount, eth_recipient } => self.bridge_burn(sender, asset, *amount, eth_recipient, height),
        }
    }

    fn validate_asset_definition(asset: &AssetDefinition) -> Result<(), TxError> {
        if asset.origin_chain_id == 0 || asset.origin_contract.0.len() != 20 {
            return Err(Rejected("asset origin must have a non-zero chain id and 20-byte contract"));
        }
        if asset.symbol.is_empty() || asset.symbol.len() > 12 || !asset.symbol.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            return Err(Rejected("asset symbol must be 1..=12 uppercase ASCII letters or digits"));
        }
        if asset.decimals > 18 || asset.supply_cap == 0 {
            return Err(Rejected("asset decimals or supply cap invalid"));
        }
        Ok(())
    }

    fn verify_bridge_quorum(&self, context: &[u8], message: &[u8], approvals: &[BridgeApproval]) -> Result<(), TxError> {
        let mut seen = BTreeSet::new();
        let mut power = 0u64;
        for approval in approvals {
            if !seen.insert(approval.validator) {
                return Err(Rejected("duplicate bridge approval"));
            }
            let validator = self.validators.get(&approval.validator).ok_or(Rejected("bridge approval from non-validator"))?;
            if !crypto::verify(&validator.public_key, context, message, &approval.signature) {
                return Err(Rejected("invalid bridge approval signature"));
            }
            power = power.checked_add(validator.power).ok_or(Rejected("bridge approval power overflow"))?;
        }
        if power < self.validators.quorum() {
            return Err(Rejected("bridge approval quorum not reached"));
        }
        Ok(())
    }

    fn set_asset_balance(&mut self, owner: Address, asset: AssetId, amount: u64) {
        let key = asset_balance_key(&owner, &asset);
        if let Some(balance) = self.asset_balances.get_mut(&key) {
            balance.amount = amount;
        } else {
            self.asset_balances.insert(key, AssetBalance { owner, asset, amount });
        }
    }

    fn transfer_asset(&mut self, sender: Address, asset: &AssetId, to: Address, amount: u64) -> Result<(), TxError> {
        self.require_protocol(3)?;
        if amount == 0 {
            return Err(Rejected("zero asset transfer"));
        }
        if !self.assets.contains_key(asset) {
            return Err(Rejected("unknown asset"));
        }
        let from_balance = self.asset_balance(&sender, asset);
        if from_balance < amount {
            return Err(Rejected("insufficient asset balance"));
        }
        if to == sender {
            return Ok(());
        }
        let to_balance = self.asset_balance(&to, asset);
        let credited = to_balance.checked_add(amount).ok_or(Rejected("asset balance overflow"))?;
        self.set_asset_balance(sender, *asset, from_balance - amount);
        self.set_asset_balance(to, *asset, credited);
        Ok(())
    }

    fn register_asset(&mut self, asset: &AssetDefinition, approvals: &[BridgeApproval]) -> Result<(), TxError> {
        self.require_protocol(3)?;
        Self::validate_asset_definition(asset)?;
        let id = asset.id();
        if self.assets.contains_key(&id) {
            return Err(Rejected("asset already registered"));
        }
        let message = borsh::to_vec(&(&self.chain_id, asset)).unwrap();
        self.verify_bridge_quorum(ctx::BRIDGE_ASSET, &message, approvals)?;
        self.assets.insert(id, AssetRecord { id, definition: asset.clone(), supply: 0 });
        Ok(())
    }

    fn bridge_mint(
        &mut self,
        deposit_id: &Hash32,
        asset: &AssetId,
        to: Address,
        amount: u64,
        approvals: &[BridgeApproval],
        height: u64,
    ) -> Result<(), TxError> {
        self.require_protocol(3)?;
        if *deposit_id == Hash32::ZERO || amount == 0 {
            return Err(Rejected("invalid bridge deposit"));
        }
        if self.bridge_deposits.contains_key(deposit_id) {
            return Err(Rejected("bridge deposit already minted"));
        }
        let current_supply = self.assets.get(asset).ok_or(Rejected("unknown asset"))?.supply;
        let new_supply = current_supply.checked_add(amount).ok_or(Rejected("asset supply overflow"))?;
        if new_supply > self.assets.get(asset).unwrap().definition.supply_cap {
            return Err(Rejected("asset supply cap exceeded"));
        }
        let current_balance = self.asset_balance(&to, asset);
        let new_balance = current_balance.checked_add(amount).ok_or(Rejected("asset balance overflow"))?;
        let message = borsh::to_vec(&(&self.chain_id, deposit_id, asset, &to, amount)).unwrap();
        self.verify_bridge_quorum(ctx::BRIDGE_MINT, &message, approvals)?;

        self.assets.get_mut(asset).unwrap().supply = new_supply;
        self.set_asset_balance(to, *asset, new_balance);
        self.bridge_deposits.insert(*deposit_id, BridgeDepositRecord { deposit_id: *deposit_id, asset: *asset, to, amount, height });
        Ok(())
    }

    fn bridge_burn(&mut self, sender: Address, asset: &AssetId, amount: u64, eth_recipient: &Bytes, height: u64) -> Result<(), TxError> {
        self.require_protocol(3)?;
        if amount == 0 || eth_recipient.0.len() != 20 {
            return Err(Rejected("bridge withdrawal needs non-zero amount and 20-byte recipient"));
        }
        let current_supply = self.assets.get(asset).ok_or(Rejected("unknown asset"))?.supply;
        if current_supply < amount {
            return Err(Rejected("asset supply underflow"));
        }
        let current_balance = self.asset_balance(&sender, asset);
        if current_balance < amount {
            return Err(Rejected("insufficient asset balance"));
        }
        let withdrawal_id = self.next_bridge_withdrawal_id;
        let next_id = withdrawal_id.checked_add(1).ok_or(Rejected("bridge withdrawal id overflow"))?;
        let key = bridge_withdrawal_key(withdrawal_id);
        if self.bridge_withdrawals.contains_key(&key) {
            return Err(Rejected("bridge withdrawal id already used"));
        }

        self.assets.get_mut(asset).unwrap().supply = current_supply - amount;
        self.set_asset_balance(sender, *asset, current_balance - amount);
        self.bridge_withdrawals
            .insert(key, BridgeWithdrawalRecord { withdrawal_id, asset: *asset, from: sender, amount, eth_recipient: eth_recipient.clone(), height });
        self.next_bridge_withdrawal_id = next_id;
        Ok(())
    }

    pub fn audit_asset_supply(&self, asset: &AssetId) -> Result<(), String> {
        let record = self.assets.get(asset).ok_or_else(|| "unknown asset".to_string())?;
        let mut balances = 0u64;
        for balance in self.asset_balances.values().filter(|b| b.asset == *asset) {
            balances = balances.checked_add(balance.amount).ok_or_else(|| "asset balance sum overflow".to_string())?;
        }
        if balances != record.supply {
            return Err(format!("asset supply mismatch: registry={}, balances={balances}", record.supply));
        }
        Ok(())
    }

    fn signal_upgrade(&mut self, sender: Address, plan: Option<UpgradePlan>, height: u64) -> Result<(), TxError> {
        if self.validators.get(&sender).is_none() {
            return Err(Rejected("only validators may signal upgrades"));
        }
        match plan {
            Some(p) => {
                if self.scheduled_upgrade.is_some() {
                    return Err(Rejected("an upgrade is already scheduled"));
                }
                if p.version != self.protocol_version + 1 {
                    return Err(Rejected("upgrade must be to exactly the next protocol version"));
                }
                if p.activation_height < height.saturating_add(self.params.min_upgrade_lead_blocks) {
                    return Err(Rejected("activation height is sooner than the minimum upgrade lead time"));
                }
            }
            None if self.scheduled_upgrade.is_none() => return Err(Rejected("no scheduled upgrade to cancel")),
            None => {}
        }
        if self.upgrade_signals.get(&sender) == Some(&plan) {
            return Err(Rejected("validator already signalled this"));
        }
        self.upgrade_signals.insert(sender, plan);
        let support: u64 = self.upgrade_signals.iter().filter(|(_, s)| **s == plan).map(|(v, _)| self.validators.power_of(v)).sum();
        if support >= self.validators.quorum() {
            self.scheduled_upgrade = plan;
            self.upgrade_signals.clear();
        }
        Ok(())
    }

    fn apply_heartbeat(&mut self, heartbeat: &HeartbeatPayload, sig: &crypto::Signature, now: u64) -> Result<(), TxError> {
        let node = self.nodes.get(&heartbeat.node_id).ok_or(Rejected("unregistered node"))?;
        if node.revoked {
            return Err(Rejected("node revoked"));
        }
        if heartbeat.chain_id != self.chain_id {
            return Err(Rejected("heartbeat chain mismatch"));
        }
        if heartbeat.sequence != node.heartbeat_sequence + 1 {
            return Err(Rejected("replayed or out-of-order heartbeat"));
        }
        if heartbeat.timestamp_ms > now + self.params.event_max_future_ms
            || heartbeat.timestamp_ms + self.params.event_max_age_ms < now
            || !(self.params.min_lease_ms..=self.params.max_lease_ms).contains(&heartbeat.lease_duration_ms)
        {
            return Err(Rejected("heartbeat outside freshness or lease limits"));
        }
        if node.last_heartbeat_ms.is_some_and(|prev| heartbeat.timestamp_ms < prev) {
            return Err(Rejected("heartbeat timestamp moved backwards"));
        }
        if !crypto::verify(&node.public_key, ctx::HEARTBEAT, &borsh::to_vec(heartbeat).unwrap(), sig) {
            return Err(Rejected("heartbeat signature invalid"));
        }
        let receipt = crypto::hash_borsh(b"tessarq/depin/heartbeat-receipt/v1", heartbeat);
        let node = self.nodes.get_mut(&heartbeat.node_id).unwrap();
        node.heartbeat_sequence = heartbeat.sequence;
        node.last_heartbeat_ms = Some(heartbeat.timestamp_ms);
        node.lease_expires_at_ms = Some(heartbeat.timestamp_ms.saturating_add(heartbeat.lease_duration_ms));
        node.health = Some(heartbeat.health);
        node.last_heartbeat_receipt = Some(receipt);
        Ok(())
    }

    fn submit_contribution(&mut self, event: &ContributionEvent, sig: &crypto::Signature, now: u64, height: u64) -> Result<(), TxError> {
        let node = self.nodes.get(&event.node_id).ok_or(Rejected("unregistered node"))?;
        if node.revoked {
            return Err(Rejected("node revoked"));
        }
        if node.resource != event.resource {
            return Err(Rejected("resource class not authorised for node"));
        }
        if event.policy_version != self.params.policy_version {
            return Err(Rejected("policy version mismatch"));
        }
        if event.quantity == 0 || event.unit.is_empty() || event.unit.len() > 32 {
            return Err(Rejected("invalid measurement"));
        }
        if event.started_at_ms > event.ended_at_ms
            || event.ended_at_ms + self.params.event_max_age_ms < now
            || event.ended_at_ms > now + self.params.event_max_future_ms
        {
            return Err(Rejected("event outside freshness window"));
        }
        if event.sequence <= node.last_sequence {
            return Err(Rejected("replayed or out-of-order sequence"));
        }
        let event_id = event.id(&self.chain_id);
        if self.contributions.contains_key(&event_id) {
            return Err(Rejected("duplicate event"));
        }
        if !event.verify(&self.chain_id, &node.public_key, sig) {
            return Err(Rejected("node event signature invalid"));
        }
        let assessment = match &event.observation {
            Some(o) => Some(recogniser::assess(o).map_err(Rejected)?),
            None => None,
        };
        let operator = node.operator;
        self.nodes.get_mut(&event.node_id).unwrap().last_sequence = event.sequence;
        self.contributions.insert(
            event_id,
            ContributionRecord {
                event_id,
                event: event.clone(),
                operator,
                status: ContributionStatus::Quarantined,
                assessment,
                attestations: Vec::new(),
                submitted_height: height,
                finalized_height: None,
                final_label: None,
                reward: 0,
            },
        );
        Ok(())
    }

    fn attest(&mut self, sender: Address, event_id: &Hash32, verdict: Verdict, label: EvidenceLabel, height: u64) -> Result<(), TxError> {
        if self.validators.get(&sender).is_none() {
            return Err(Rejected("attester is not a validator"));
        }
        match verdict {
            Verdict::Accept if !label.is_acceptance_label() => return Err(Rejected("acceptance requires label >= preliminary")),
            Verdict::Reject if label != EvidenceLabel::Rejected => return Err(Rejected("rejection must use label `rejected`")),
            _ => {}
        }
        let rec = self.contributions.get(event_id).ok_or(Rejected("unknown contribution"))?;
        if rec.status != ContributionStatus::Quarantined {
            return Err(Rejected("contribution already finalised"));
        }
        if height > rec.submitted_height + self.params.attestation_window_blocks {
            return Err(Rejected("attestation window closed"));
        }
        if rec.attestations.iter().any(|a| a.validator == sender) {
            return Err(Rejected("validator already attested"));
        }
        let reward = {
            let per_unit = self.params.reward_per_unit.get(&rec.event.resource).copied().unwrap_or(0);
            per_unit.saturating_mul(rec.event.quantity).min(self.params.max_reward_per_event)
        };
        let operator = rec.operator;

        let rec = self.contributions.get_mut(event_id).unwrap();
        rec.attestations.push(Attestation { validator: sender, verdict, label, height });
        let power = |v: Verdict| rec.attestations.iter().filter(|a| a.verdict == v).map(|a| self.validators.power_of(&a.validator)).sum::<u64>();
        let (accept, reject) = (power(Verdict::Accept), power(Verdict::Reject));
        if accept >= self.validators.quorum() {
            rec.status = ContributionStatus::Accepted;
            rec.finalized_height = Some(height);
            rec.final_label = rec.attestations.iter().filter(|a| a.verdict == Verdict::Accept).map(|a| a.label).min_by_key(|l| l.strength());
            // Paid out of the rewards pool (never minted); an empty pool pays what it has.
            let pool = economics::rewards_pool();
            let paid = reward.min(self.accounts.get(&pool).map_or(0, |a| a.balance));
            rec.reward = paid;
            self.accounts.entry_or_default(pool).balance -= paid;
            self.accounts.entry_or_default(operator).balance += paid;
        } else if reject >= self.validators.weak_quorum() {
            // More than 1/3 rejecting makes a 2/3 acceptance quorum impossible.
            rec.status = ContributionStatus::Rejected;
            rec.finalized_height = Some(height);
            rec.final_label = Some(EvidenceLabel::Rejected);
        }
        Ok(())
    }
}
