//! Deterministic ledger state and transaction execution, including the DePIN contribution
//! lifecycle: enroll -> submit (quarantined) -> validator attestations -> accepted / rejected.
//!
//! Evidence validity and economics are kept separate (DePIN design requirement): a reward is
//! minted only after a >2/3-power validator quorum accepts a contribution, and the reward
//! schedule is a genesis parameter that may be zero.

use std::collections::{BTreeMap, BTreeSet};

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

mod assets;
mod frx;
mod pools;

pub use frx::{Civ1CountryRecord, DexListing, QuoteLeg, RouteQuote};

use crate::bridge::{AssetBalance, AssetInfo, BridgeCommittee, DepositClaim, DepositRecord, ProposalVotes, Withdrawal};
use crate::consensus::{CommitCertificate, ValidatorSet};
use crate::crypto::{self, address_of, ctx, Address, Hash32, PublicKey};
use crate::economics::{self, Economics, Vesting};
use crate::exchange::{LpPosition, PendingOrder, Pool};
use crate::frx::{Country, Decision, FrxPool, FrxVotes, Queued, RouteLeg};
use crate::genesis::Genesis;
use crate::merkle;
use crate::nexus::{
    self, sensor_approval_key, BigiRecord, BigiTelemetry, ConsentGateReceipt, EntityKind, EntityRecord, IsolationRecord, KnowledgeEntry, LigiRecord,
    LigiTelemetry, M13HybridRecord, SensorApproval, SpreadingRisk, VSha3946Validator,
};
use crate::recogniser::{self, FieldAssessment};
use crate::smt::Smt;
use crate::thinline::{EvidenceLabel, ExperimentRecord};
use crate::types::{ContributionEvent, EnrollmentPayload, HeartbeatPayload, NodeClass, NodeHealth, ResourceClass, SignedTx, TxPayload, UpgradePlan, Verdict};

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

    pub fn remove(&mut self, k: &Hash32) -> Option<V> {
        self.dirty.insert(*k);
        self.map.remove(k)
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
    crypto::hash_parts(b"civ1/state-root/v1", &[&meta_leaf.0, &tree_root.0])
}

/// Position of a state entry in the tree.
pub fn tree_key(tag: u8, key: &Hash32) -> Hash32 {
    crypto::hash_parts(b"civ1/state-key/v1", &[&[tag], &key.0])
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
    /// Protocol version 3: bridged assets and the committee bridge (`crate::bridge`). Empty on
    /// chains that never used them, so they add nothing to the state tree until then.
    pub assets: Tracked<AssetInfo>,
    /// Keyed by `bridge::balance_key(owner, asset)`.
    pub asset_balances: Tracked<AssetBalance>,
    /// At most one entry, under `bridge::committee_key()`.
    pub bridge: Tracked<BridgeCommittee>,
    /// Validator votes on open bridge proposals, keyed by proposal id.
    pub bridge_proposals: Tracked<ProposalVotes>,
    /// Height at which each decided bridge proposal took effect, keyed by proposal id.
    pub bridge_decided: Tracked<u64>,
    /// Committee confirmations of deposits not yet minted, keyed by `bridge::claim_key`.
    pub deposit_claims: Tracked<DepositClaim>,
    /// Minted deposits, keyed by `bridge::deposit_key`: a deposit is minted at most once.
    pub deposits: Tracked<DepositRecord>,
    /// Burns waiting for release from the vault, keyed by `bridge::withdrawal_key`.
    pub withdrawals: Tracked<Withdrawal>,
    /// Protocol version 4: exchange pools keyed by asset, and LP positions keyed by
    /// `exchange::position_key`.
    pub pools: Tracked<Pool>,
    pub lp_positions: Tracked<LpPosition>,
    /// Swap orders of the current block, cleared in `finish_block` (always empty between blocks,
    /// so not part of the state tree).
    pub pending_orders: Vec<PendingOrder>,
    /// Protocol version 5 (`crate::frx`): the factory's pool records keyed by asset, the
    /// Civilisation.One countries keyed by `frx::country_key`, route legs waiting for the next
    /// block, and FRX governance (open votes, the timelock queue and decisions, keyed by proposal
    /// id). Empty before version 5.
    pub frx_pools: Tracked<FrxPool>,
    pub countries: Tracked<Country>,
    pub route_legs: Tracked<RouteLeg>,
    pub frx_proposals: Tracked<FrxVotes>,
    pub frx_queue: Tracked<Queued>,
    pub frx_decided: Tracked<Decision>,
    /// Nexus of Unity: H/A/M/S entities, pre-approved LIGI sensor connections, validated telemetry,
    /// global knowledge ledger entries, and ImmuneOS node isolation records.
    pub entities: Tracked<EntityRecord>,
    pub sensor_approvals: Tracked<SensorApproval>,
    pub ligi_telemetry: Tracked<LigiRecord>,
    pub knowledge_records: Tracked<KnowledgeEntry>,
    pub isolated_nodes: Tracked<IsolationRecord>,
    pub bigi_telemetry: Tracked<BigiRecord>,
    pub m13_hybrids: Tracked<M13HybridRecord>,
    /// Authenticated index of the entry maps, kept in step after every transaction.
    tree: Smt,
}

const SNAPSHOT_MAGIC: &[u8; 8] = b"CIV1SNAP";
/// Raise whenever `State`'s snapshot body changes; nodes then fall back to replaying the log.
pub const SNAPSHOT_FORMAT: u32 = 6;
const SNAPSHOT_DOMAIN: &[u8] = b"civ1/snapshot/v1";
const SNAPSHOT_HEADER_LEN: usize = 8 + 4 + 32;

const TAG_META: u8 = 0;
const TAG_ACCOUNT: u8 = 1;
const TAG_NODE: u8 = 2;
const TAG_CONTRIBUTION: u8 = 3;
const TAG_EXPERIMENT: u8 = 4;
const TAG_ASSET: u8 = 5;
const TAG_ASSET_BALANCE: u8 = 6;
const TAG_BRIDGE: u8 = 7;
const TAG_BRIDGE_PROPOSAL: u8 = 8;
const TAG_BRIDGE_DECIDED: u8 = 9;
const TAG_DEPOSIT_CLAIM: u8 = 10;
const TAG_DEPOSIT: u8 = 11;
const TAG_WITHDRAWAL: u8 = 12;
const TAG_POOL: u8 = 13;
const TAG_LP_POSITION: u8 = 14;
const TAG_FRX_POOL: u8 = 15;
const TAG_COUNTRY: u8 = 16;
const TAG_ROUTE_LEG: u8 = 17;
const TAG_FRX_PROPOSAL: u8 = 18;
const TAG_FRX_QUEUE: u8 = 19;
const TAG_FRX_DECIDED: u8 = 20;
const TAG_ENTITY: u8 = 21;
const TAG_SENSOR_APPROVAL: u8 = 22;
const TAG_LIGI_TELEMETRY: u8 = 23;
const TAG_KNOWLEDGE: u8 = 24;
const TAG_ISOLATED_NODE: u8 = 25;
const TAG_BIGI_TELEMETRY: u8 = 26;
const TAG_M13_HYBRID: u8 = 27;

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
            return Err(format!("genesis allocates {total_supply} units; the supply is exactly {} (1B CIV1)", economics::TOTAL_SUPPLY));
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
            total_supply,
            burned: 0,
            collected_fees: 0,
            protocol_version: GENESIS_PROTOCOL_VERSION,
            scheduled_upgrade: None,
            upgrade_signals: BTreeMap::new(),
            assets: Tracked::default(),
            asset_balances: Tracked::default(),
            bridge: Tracked::default(),
            bridge_proposals: Tracked::default(),
            bridge_decided: Tracked::default(),
            deposit_claims: Tracked::default(),
            deposits: Tracked::default(),
            withdrawals: Tracked::default(),
            pools: Tracked::default(),
            lp_positions: Tracked::default(),
            pending_orders: Vec::new(),
            frx_pools: Tracked::default(),
            countries: Tracked::default(),
            route_legs: Tracked::default(),
            frx_proposals: Tracked::default(),
            frx_queue: Tracked::default(),
            frx_decided: Tracked::default(),
            entities: Tracked::default(),
            sensor_approvals: Tracked::default(),
            ligi_telemetry: Tracked::default(),
            knowledge_records: Tracked::default(),
            isolated_nodes: Tracked::default(),
            bigi_telemetry: Tracked::default(),
            m13_hybrids: Tracked::default(),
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

    /// Start-of-block transition: activate a scheduled upgrade whose height has arrived, then
    /// carry out FRX decisions whose timelock has ended. Every execution path (block building,
    /// validation, admission dry-runs) calls this first.
    pub fn begin_block(&mut self, height: u64) {
        if let Some(u) = self.scheduled_upgrade.filter(|u| height >= u.activation_height) {
            self.protocol_version = u.version;
            self.scheduled_upgrade = None;
            self.migrate_to(u.version, height);
        }
        self.run_frx_queue(height);
        self.flush();
    }

    /// One-time state changes a protocol version makes when it activates, at the same height on
    /// every replica.
    fn migrate_to(&mut self, version: u32, height: u64) {
        if version == 3 {
            // TOKENOMICS.md fee split 21/13/66 (was 30/13/57).
            self.params.economics.platform_fee_bps = economics::PLATFORM_FEE_BPS_V3;
        }
        if version == crate::frx::PROTOCOL {
            self.migrate_to_frx(height);
        }
    }

    /// End-of-block transition, run by every execution path after the block's transactions:
    /// split the collected fees (TOKENOMICS.md) and advance height and time. Validators' share goes
    /// to the signers of `last_commit` (the parent block's certificate) pro rata by power, or to
    /// the whole set at height 1; every rounding remainder goes to the proposer.
    pub fn finish_block(&mut self, height: u64, time_ms: u64, proposer: Address, last_commit: Option<&CommitCertificate>) {
        self.frx_accumulate(time_ms);
        self.clear_orders(time_ms, height);
        self.frx_guard();
        self.flush();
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
        let meta = (
            (&self.chain_id, self.height, self.last_time_ms, &self.params, &self.validators, self.total_supply, self.burned, self.collected_fees),
            (self.protocol_version, &self.scheduled_upgrade, &self.upgrade_signals),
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
        sync(&mut self.tree, TAG_BRIDGE, &mut self.bridge);
        sync(&mut self.tree, TAG_BRIDGE_PROPOSAL, &mut self.bridge_proposals);
        sync(&mut self.tree, TAG_BRIDGE_DECIDED, &mut self.bridge_decided);
        sync(&mut self.tree, TAG_DEPOSIT_CLAIM, &mut self.deposit_claims);
        sync(&mut self.tree, TAG_DEPOSIT, &mut self.deposits);
        sync(&mut self.tree, TAG_WITHDRAWAL, &mut self.withdrawals);
        sync(&mut self.tree, TAG_POOL, &mut self.pools);
        sync(&mut self.tree, TAG_LP_POSITION, &mut self.lp_positions);
        sync(&mut self.tree, TAG_FRX_POOL, &mut self.frx_pools);
        sync(&mut self.tree, TAG_COUNTRY, &mut self.countries);
        sync(&mut self.tree, TAG_ROUTE_LEG, &mut self.route_legs);
        sync(&mut self.tree, TAG_FRX_PROPOSAL, &mut self.frx_proposals);
        sync(&mut self.tree, TAG_FRX_QUEUE, &mut self.frx_queue);
        sync(&mut self.tree, TAG_FRX_DECIDED, &mut self.frx_decided);
        sync(&mut self.tree, TAG_ENTITY, &mut self.entities);
        sync(&mut self.tree, TAG_SENSOR_APPROVAL, &mut self.sensor_approvals);
        sync(&mut self.tree, TAG_LIGI_TELEMETRY, &mut self.ligi_telemetry);
        sync(&mut self.tree, TAG_KNOWLEDGE, &mut self.knowledge_records);
        sync(&mut self.tree, TAG_ISOLATED_NODE, &mut self.isolated_nodes);
        sync(&mut self.tree, TAG_BIGI_TELEMETRY, &mut self.bigi_telemetry);
        sync(&mut self.tree, TAG_M13_HYBRID, &mut self.m13_hybrids);
    }

    fn is_flushed(&self) -> bool {
        self.accounts.dirty.is_empty()
            && self.nodes.dirty.is_empty()
            && self.contributions.dirty.is_empty()
            && self.experiments.dirty.is_empty()
            && self.assets.dirty.is_empty()
            && self.asset_balances.dirty.is_empty()
            && self.bridge.dirty.is_empty()
            && self.bridge_proposals.dirty.is_empty()
            && self.bridge_decided.dirty.is_empty()
            && self.deposit_claims.dirty.is_empty()
            && self.deposits.dirty.is_empty()
            && self.withdrawals.dirty.is_empty()
            && self.pools.dirty.is_empty()
            && self.lp_positions.dirty.is_empty()
            && self.frx_pools.dirty.is_empty()
            && self.countries.dirty.is_empty()
            && self.route_legs.dirty.is_empty()
            && self.frx_proposals.dirty.is_empty()
            && self.frx_queue.dirty.is_empty()
            && self.frx_decided.dirty.is_empty()
            && self.entities.dirty.is_empty()
            && self.sensor_approvals.dirty.is_empty()
            && self.ligi_telemetry.dirty.is_empty()
            && self.knowledge_records.dirty.is_empty()
            && self.isolated_nodes.dirty.is_empty()
            && self.bigi_telemetry.dirty.is_empty()
            && self.m13_hybrids.dirty.is_empty()
    }

    /// Every (tree key, leaf) pair of the state, for rebuilding the tree from the maps.
    fn all_leaves(&self) -> Vec<(Hash32, Hash32)> {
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
        leaves(&mut entries, TAG_BRIDGE, &self.bridge);
        leaves(&mut entries, TAG_BRIDGE_PROPOSAL, &self.bridge_proposals);
        leaves(&mut entries, TAG_BRIDGE_DECIDED, &self.bridge_decided);
        leaves(&mut entries, TAG_DEPOSIT_CLAIM, &self.deposit_claims);
        leaves(&mut entries, TAG_DEPOSIT, &self.deposits);
        leaves(&mut entries, TAG_WITHDRAWAL, &self.withdrawals);
        leaves(&mut entries, TAG_POOL, &self.pools);
        leaves(&mut entries, TAG_LP_POSITION, &self.lp_positions);
        leaves(&mut entries, TAG_FRX_POOL, &self.frx_pools);
        leaves(&mut entries, TAG_COUNTRY, &self.countries);
        leaves(&mut entries, TAG_ROUTE_LEG, &self.route_legs);
        leaves(&mut entries, TAG_FRX_PROPOSAL, &self.frx_proposals);
        leaves(&mut entries, TAG_FRX_QUEUE, &self.frx_queue);
        leaves(&mut entries, TAG_FRX_DECIDED, &self.frx_decided);
        leaves(&mut entries, TAG_ENTITY, &self.entities);
        leaves(&mut entries, TAG_SENSOR_APPROVAL, &self.sensor_approvals);
        leaves(&mut entries, TAG_LIGI_TELEMETRY, &self.ligi_telemetry);
        leaves(&mut entries, TAG_KNOWLEDGE, &self.knowledge_records);
        leaves(&mut entries, TAG_ISOLATED_NODE, &self.isolated_nodes);
        leaves(&mut entries, TAG_BIGI_TELEMETRY, &self.bigi_telemetry);
        leaves(&mut entries, TAG_M13_HYBRID, &self.m13_hybrids);
        entries
    }

    /// O(1): the tree is kept current after every transaction; only the small metadata leaf is
    /// hashed here.
    pub fn state_root(&self) -> Hash32 {
        debug_assert!(self.is_flushed(), "state tree not flushed");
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
        state_root_from(&self.meta_leaf(), &Smt::from_entries(self.all_leaves()).root())
    }

    /// Serialise the state between blocks for an on-disk snapshot: `SNAPSHOT_MAGIC`, the format
    /// version, a SHA3 checksum of the body, then the body. The state tree isn't stored; it's
    /// rebuilt from the maps on load.
    pub fn encode_snapshot(&self) -> Vec<u8> {
        assert!(self.collected_fees == 0 && self.pending_orders.is_empty(), "snapshots are taken between blocks");
        let body = borsh::to_vec(&(
            (&self.chain_id, self.height, &self.last_block_hash, self.last_time_ms, &self.params, &self.validators),
            (&self.accounts.map, &self.nodes.map, &self.contributions.map, &self.experiments.map),
            (self.total_supply, self.burned, self.protocol_version, &self.scheduled_upgrade, &self.upgrade_signals),
            (
                (&self.assets.map, &self.asset_balances.map, &self.bridge.map, &self.bridge_proposals.map),
                (&self.bridge_decided.map, &self.deposit_claims.map, &self.deposits.map, &self.withdrawals.map),
            ),
            (&self.pools.map, &self.lp_positions.map),
            ((&self.frx_pools.map, &self.countries.map, &self.route_legs.map), (&self.frx_proposals.map, &self.frx_queue.map, &self.frx_decided.map)),
            (&self.entities.map, &self.sensor_approvals.map, &self.ligi_telemetry.map, &self.knowledge_records.map, &self.isolated_nodes.map),
            (&self.bigi_telemetry.map, &self.m13_hybrids.map),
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
            return Err("not a Civ1 state snapshot".into());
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
            (u64, u64, u32, Option<UpgradePlan>, BTreeMap<Address, Option<UpgradePlan>>),
            (
                (BTreeMap<Hash32, AssetInfo>, BTreeMap<Hash32, AssetBalance>, BTreeMap<Hash32, BridgeCommittee>, BTreeMap<Hash32, ProposalVotes>),
                (BTreeMap<Hash32, u64>, BTreeMap<Hash32, DepositClaim>, BTreeMap<Hash32, DepositRecord>, BTreeMap<Hash32, Withdrawal>),
            ),
            (BTreeMap<Hash32, Pool>, BTreeMap<Hash32, LpPosition>),
            (
                (BTreeMap<Hash32, FrxPool>, BTreeMap<Hash32, Country>, BTreeMap<Hash32, RouteLeg>),
                (BTreeMap<Hash32, FrxVotes>, BTreeMap<Hash32, Queued>, BTreeMap<Hash32, Decision>),
            ),
            (
                BTreeMap<Hash32, EntityRecord>,
                BTreeMap<Hash32, SensorApproval>,
                BTreeMap<Hash32, LigiRecord>,
                BTreeMap<Hash32, KnowledgeEntry>,
                BTreeMap<Hash32, IsolationRecord>,
            ),
            (BTreeMap<Hash32, BigiRecord>, BTreeMap<Hash32, M13HybridRecord>),
        );
        let (
            (chain_id, height, last_block_hash, last_time_ms, params, validators),
            (accounts, nodes, contributions, experiments),
            (total_supply, burned, protocol_version, scheduled_upgrade, upgrade_signals),
            ((assets, asset_balances, bridge, bridge_proposals), (bridge_decided, deposit_claims, deposits, withdrawals)),
            (pools, lp_positions),
            ((frx_pools, countries, route_legs), (frx_proposals, frx_queue, frx_decided)),
            (entities, sensor_approvals, ligi_telemetry, knowledge_records, isolated_nodes),
            (bigi_telemetry, m13_hybrids),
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
            total_supply,
            burned,
            collected_fees: 0,
            protocol_version,
            scheduled_upgrade,
            upgrade_signals,
            assets: Tracked::from(assets),
            asset_balances: Tracked::from(asset_balances),
            bridge: Tracked::from(bridge),
            bridge_proposals: Tracked::from(bridge_proposals),
            bridge_decided: Tracked::from(bridge_decided),
            deposit_claims: Tracked::from(deposit_claims),
            deposits: Tracked::from(deposits),
            withdrawals: Tracked::from(withdrawals),
            pools: Tracked::from(pools),
            lp_positions: Tracked::from(lp_positions),
            pending_orders: Vec::new(),
            frx_pools: Tracked::from(frx_pools),
            countries: Tracked::from(countries),
            route_legs: Tracked::from(route_legs),
            frx_proposals: Tracked::from(frx_proposals),
            frx_queue: Tracked::from(frx_queue),
            frx_decided: Tracked::from(frx_decided),
            entities: Tracked::from(entities),
            sensor_approvals: Tracked::from(sensor_approvals),
            ligi_telemetry: Tracked::from(ligi_telemetry),
            knowledge_records: Tracked::from(knowledge_records),
            isolated_nodes: Tracked::from(isolated_nodes),
            bigi_telemetry: Tracked::from(bigi_telemetry),
            m13_hybrids: Tracked::from(m13_hybrids),
            tree: Smt::default(),
        };
        s.rebuild_tree();
        Ok(s)
    }

    fn rebuild_tree(&mut self) {
        self.tree = Smt::from_entries(self.all_leaves());
    }

    pub fn account(&self, a: &Address) -> Account {
        self.accounts.get(a).cloned().unwrap_or_default()
    }

    /// The signatures `apply_tx` will check for these transactions, as far as they can be known
    /// before any of them is applied: every transaction's own signature, and the node signature
    /// of an enrolment, a heartbeat or a contribution. `crypto::verify_all` checks them on all
    /// cores before the block is executed. This only saves time. Each job must be built from the
    /// same bytes as the check in the handler it mirrors; if one ever differs, or is missing
    /// (a node enrolled earlier in the same block isn't in this state yet), the handler's own
    /// check simply does the work, as it would have anyway.
    pub fn signature_jobs<'a>(&'a self, txs: &'a [SignedTx]) -> Vec<crypto::SigJob<'a>> {
        let mut jobs = Vec::with_capacity(txs.len());
        for stx in txs {
            let tx = &stx.tx;
            jobs.push(crypto::SigJob { public_key: &tx.sender_public_key, context: ctx::TX, message: borsh::to_vec(tx).unwrap(), signature: &stx.signature });
            match &tx.payload {
                TxPayload::EnrollNode { node_public_key, resource, capability, node_class, simulated, node_signature } => {
                    let payload = EnrollmentPayload {
                        chain_id: self.chain_id.clone(),
                        operator: tx.sender(),
                        node_id: address_of(node_public_key),
                        resource: *resource,
                        capability: capability.clone(),
                        node_class: *node_class,
                        simulated: *simulated,
                    };
                    jobs.push(crypto::SigJob {
                        public_key: node_public_key,
                        context: ctx::ENROLL,
                        message: borsh::to_vec(&payload).unwrap(),
                        signature: node_signature,
                    });
                }
                TxPayload::Heartbeat { heartbeat, node_signature } => {
                    if let Some(node) = self.nodes.get(&heartbeat.node_id) {
                        jobs.push(crypto::SigJob {
                            public_key: &node.public_key,
                            context: ctx::HEARTBEAT,
                            message: borsh::to_vec(heartbeat).unwrap(),
                            signature: node_signature,
                        });
                    }
                }
                TxPayload::SubmitContribution { event, node_signature } => {
                    if let Some(node) = self.nodes.get(&event.node_id) {
                        jobs.push(crypto::SigJob {
                            public_key: &node.public_key,
                            context: ctx::EVENT,
                            message: event.sign_bytes(&self.chain_id),
                            signature: node_signature,
                        });
                    }
                }
                _ => {}
            }
        }
        jobs
    }

    /// Validate and apply one transaction atomically: on `Err` the state is unchanged.
    /// Block building and mempool admission rely on this to apply transactions in place instead of
    /// on copies, so every handler must finish all checks before its first write (tested by
    /// `tests/atomicity.rs`).
    pub fn apply_tx(&mut self, stx: &SignedTx, block_time_ms: u64, height: u64) -> Result<(), TxError> {
        let r = self.apply_tx_deferred(stx, block_time_ms, height);
        // Also on Err: a handler may have touched (not changed) an entry before rejecting.
        self.flush();
        r
    }

    /// `apply_tx`, leaving the state tree for later: the entries written are only marked, and the
    /// tree is brought up to date by the next `begin_block`, `finish_block` or `apply_tx`. For
    /// applying a block's transactions one after another, where nothing reads a root or a proof
    /// in between: an entry written by many of them is then rehashed once, not once per write.
    /// The tree depends only on its entries, not on the order or number of updates
    /// (`smt` tests), so the root after `finish_block` is the same either way. Atomic like
    /// `apply_tx`: on `Err` the entries are unchanged.
    pub fn apply_tx_deferred(&mut self, stx: &SignedTx, block_time_ms: u64, height: u64) -> Result<(), TxError> {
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
                self.check_recipient(to)?;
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
                let id = crypto::hash_borsh(b"civ1/thinline/experiment/v1", &(&self.chain_id, record));
                if self.experiments.contains_key(&id) {
                    return Err(Rejected("experiment already recorded"));
                }
                self.experiments.insert(id, ExperimentEntry { id, submitter: sender, height, record: record.clone() });
                Ok(())
            }
            TxPayload::SignalUpgrade { plan } => self.signal_upgrade(sender, *plan, height),
            TxPayload::TransferAsset { asset, to, amount } => self.transfer_asset(sender, asset, to, *amount),
            TxPayload::ConfirmDeposit { asset, deposit_id, to, amount } => self.confirm_deposit(sender, asset, *deposit_id, to, *amount, now, height),
            TxPayload::Withdraw { asset, amount, eth_recipient } => self.withdraw(sender, asset, *amount, eth_recipient, now, height),
            TxPayload::PauseAsset { asset } => self.pause_asset(sender, asset),
            TxPayload::VoteBridge { proposal } => self.vote_bridge(sender, proposal, height),
            TxPayload::Swap { asset, direction, amount_in, min_out, expires_at_height } => {
                self.swap(sender, spendable, asset, *direction, *amount_in, *min_out, *expires_at_height, height)
            }
            TxPayload::AddLiquidity { asset, civ1, asset_amount, min_shares } => {
                self.add_liquidity(sender, spendable, asset, *civ1, *asset_amount, *min_shares)
            }
            TxPayload::RemoveLiquidity { asset, shares, min_civ1, min_asset } => self.remove_liquidity(sender, asset, *shares, *min_civ1, *min_asset),
            TxPayload::RouteSwap { input, output, amount_in, min_out, expires_at_height } => {
                self.route_swap(sender, spendable, *input, *output, *amount_in, *min_out, *expires_at_height, height)
            }
            TxPayload::PausePool { asset } => self.pause_pool(sender, asset),
            TxPayload::VoteFrx { proposal } => self.vote_frx(sender, proposal, height),
            TxPayload::RegisterEntity { kind, metadata_hash } => self.register_entity(sender, *kind, *metadata_hash, height),
            TxPayload::ApproveSensorConnection { node_id, device_id, device_platform, sensor_types, gate } => {
                self.approve_sensor_connection(sender, *node_id, device_id, device_platform, sensor_types, gate, now, height)
            }
            TxPayload::SubmitLigiTelemetry { node_id, telemetry, gate_receipt_id, node_signature } => {
                self.submit_ligi_telemetry(*node_id, telemetry, *gate_receipt_id, node_signature, height)
            }
            TxPayload::RecordKnowledge { record_id, content_hash, domain, title, label, gate_receipt_id } => {
                self.record_knowledge(sender, *record_id, *content_hash, domain, title, *label, *gate_receipt_id, height)
            }
            TxPayload::UnisolateNode { node_id, reason, gate } => self.unisolate_node(sender, *node_id, reason, gate.as_ref(), now, height),
            TxPayload::SubmitBigiTelemetry { node_id, telemetry, ligi_record_id, gate_receipt_id, node_signature } => {
                self.submit_bigi_telemetry(*node_id, telemetry, *ligi_record_id, *gate_receipt_id, node_signature, height)
            }
        }
    }

    fn register_entity(&mut self, sender: Address, kind: EntityKind, metadata_hash: Hash32, height: u64) -> Result<(), TxError> {
        self.entities.insert(sender, EntityRecord { address: sender, kind, metadata_hash, registered_height: height, active: true });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn approve_sensor_connection(
        &mut self,
        sender: Address,
        node_id: Address,
        device_id: &str,
        device_platform: &str,
        sensor_types: &[String],
        gate: &ConsentGateReceipt,
        now_ms: u64,
        height: u64,
    ) -> Result<(), TxError> {
        if device_id.trim().is_empty() || device_id.len() > 128 {
            return Err(Rejected("invalid device_id"));
        }
        if device_platform.trim().is_empty() || device_platform.len() > 64 {
            return Err(Rejected("invalid device_platform"));
        }
        if sensor_types.is_empty() || sensor_types.len() > 32 {
            return Err(Rejected("sensor_types must contain 1..=32 entries"));
        }
        let node = self.nodes.get(&node_id).ok_or(Rejected("unknown node"))?;
        if node.revoked {
            return Err(Rejected("node is revoked"));
        }
        if node.operator != sender {
            return Err(Rejected("only node operator may approve sensor connections"));
        }
        VSha3946Validator::validate_sensor_approval(gate, &sender, &node_id, now_ms).map_err(Rejected)?;
        let approval_id = sensor_approval_key(&node_id, device_id);
        self.sensor_approvals.insert(
            approval_id,
            SensorApproval {
                approval_id,
                node_id,
                operator: sender,
                device_id: device_id.to_string(),
                device_platform: device_platform.to_string(),
                sensor_types: sensor_types.to_vec(),
                gate_receipt_id: gate.receipt_hash,
                approved_height: height,
                revoked: false,
            },
        );
        Ok(())
    }

    fn submit_ligi_telemetry(
        &mut self,
        node_id: Address,
        telemetry: &LigiTelemetry,
        gate_receipt_id: Hash32,
        node_signature: &crate::crypto::Signature,
        height: u64,
    ) -> Result<(), TxError> {
        if self.isolated_nodes.get(&node_id).is_some_and(|r| r.active) {
            return Err(Rejected("node is isolated by AegisNet ImmuneOS"));
        }
        let node = self.nodes.get(&node_id).ok_or(Rejected("unknown node"))?;
        if node.revoked {
            return Err(Rejected("node is revoked"));
        }
        let approval_id = sensor_approval_key(&node_id, &telemetry.device_id);
        let approval = self.sensor_approvals.get(&approval_id).ok_or(Rejected("sensor connection not pre-approved"))?;
        if approval.revoked {
            return Err(Rejected("sensor connection approval revoked"));
        }
        if approval.gate_receipt_id != gate_receipt_id {
            return Err(Rejected("consent gate receipt mismatch for approved sensor"));
        }
        if telemetry.state_hash != telemetry.compute_state_hash() {
            return Err(Rejected("telemetry state_hash mismatch"));
        }
        if !telemetry.verify_signature(&node.public_key, node_signature) {
            return Err(Rejected("invalid node signature on LIGI telemetry"));
        }
        let (physics_valid, validation_state) = nexus::validate_ligi_physics(telemetry);
        let id = crypto::hash_borsh(b"civ1/ligi/record/v1", &(&node_id, &telemetry.state_hash, height));
        self.ligi_telemetry.insert(
            id,
            LigiRecord { id, node_id, approval_id, telemetry: telemetry.clone(), physics_valid, validation_state: validation_state.to_string(), height },
        );
        if !physics_valid {
            self.isolated_nodes.insert(
                node_id,
                IsolationRecord { node_id, reason: "PHYSICS_ANOMALY_DETECTED".to_string(), height, evidence_hash: telemetry.state_hash, active: true },
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn record_knowledge(
        &mut self,
        sender: Address,
        record_id: Hash32,
        content_hash: Hash32,
        domain: &str,
        title: &str,
        label: EvidenceLabel,
        gate_receipt_id: Option<Hash32>,
        height: u64,
    ) -> Result<(), TxError> {
        if domain.trim().is_empty() || domain.len() > 64 {
            return Err(Rejected("invalid knowledge domain"));
        }
        if title.trim().is_empty() || title.len() > 256 {
            return Err(Rejected("invalid knowledge title"));
        }
        if self.knowledge_records.contains_key(&record_id) {
            return Err(Rejected("knowledge record already exists"));
        }
        let entity_kind = self.entities.get(&sender).map_or(EntityKind::Human, |e| e.kind);
        self.knowledge_records.insert(
            record_id,
            KnowledgeEntry {
                record_id,
                author: sender,
                entity_kind,
                content_hash,
                domain: domain.to_string(),
                title: title.to_string(),
                label,
                gate_receipt_id,
                height,
            },
        );
        Ok(())
    }

    fn unisolate_node(
        &mut self,
        sender: Address,
        node_id: Address,
        reason: &str,
        gate: Option<&ConsentGateReceipt>,
        now_ms: u64,
        height: u64,
    ) -> Result<(), TxError> {
        if reason.trim().is_empty() || reason.len() > 256 {
            return Err(Rejected("invalid unisolation reason"));
        }
        let rec = self.isolated_nodes.get(&node_id).ok_or(Rejected("node is not isolated"))?.clone();
        if !rec.active {
            return Err(Rejected("node is already unisolated"));
        }
        let is_validator = self.validators.get(&sender).is_some();
        if !is_validator {
            let node = self.nodes.get(&node_id).ok_or(Rejected("unknown node"))?;
            if node.operator != sender {
                return Err(Rejected("only validator or node operator may unisolate"));
            }
            let g = gate.ok_or(Rejected("operator unisolation requires ConsentGate receipt"))?;
            g.verify(now_ms).map_err(Rejected)?;
            if g.granter_address() != sender || g.grantee != node_id || g.scope != "immune:unisolate" {
                return Err(Rejected("invalid unisolation ConsentGate scope or parties"));
            }
        }
        self.isolated_nodes.insert(node_id, IsolationRecord { node_id, reason: reason.to_string(), height, evidence_hash: rec.evidence_hash, active: false });
        Ok(())
    }

    fn submit_bigi_telemetry(
        &mut self,
        node_id: Address,
        telemetry: &BigiTelemetry,
        ligi_record_id: Option<Hash32>,
        gate_receipt_id: Hash32,
        node_signature: &crate::crypto::Signature,
        height: u64,
    ) -> Result<(), TxError> {
        if self.isolated_nodes.get(&node_id).is_some_and(|r| r.active) {
            return Err(Rejected("node is isolated by AegisNet ImmuneOS"));
        }
        let node = self.nodes.get(&node_id).ok_or(Rejected("unknown node"))?;
        if node.revoked {
            return Err(Rejected("node is revoked"));
        }
        let approval_id = sensor_approval_key(&node_id, &telemetry.device_id);
        let approval = self.sensor_approvals.get(&approval_id).ok_or(Rejected("sensor connection not pre-approved"))?;
        if approval.revoked {
            return Err(Rejected("sensor connection approval revoked"));
        }
        if approval.gate_receipt_id != gate_receipt_id {
            return Err(Rejected("consent gate receipt mismatch for approved sensor"));
        }
        if telemetry.state_hash != telemetry.compute_state_hash() {
            return Err(Rejected("BiGi telemetry state_hash mismatch"));
        }
        if !telemetry.verify_signature(&node.public_key, node_signature) {
            return Err(Rejected("invalid node signature on BiGi telemetry"));
        }
        let assessment = nexus::evaluate_bigi_tolerance(telemetry).map_err(Rejected)?;
        let ligi_rec = match ligi_record_id {
            Some(lid) => {
                let lr = self.ligi_telemetry.get(&lid).ok_or(Rejected("referenced LIGI record not found"))?;
                if lr.node_id != node_id || !lr.physics_valid {
                    return Err(Rejected("referenced LIGI record must belong to this node and pass physics check"));
                }
                Some(lr.telemetry.clone())
            }
            None => None,
        };

        let m13_hybrid_id = ligi_rec.map(|ligi| {
            let m13 = nexus::hybridize_m13(node_id, telemetry, &assessment, &ligi, height);
            let mid = m13.id;
            self.m13_hybrids.insert(mid, m13);
            mid
        });

        let id = crypto::hash_borsh(b"civ1/bigi/record/v1", &(&node_id, &telemetry.state_hash, height));
        self.bigi_telemetry
            .insert(id, BigiRecord { id, node_id, approval_id, telemetry: telemetry.clone(), assessment: assessment.clone(), m13_hybrid_id, height });

        // Epitope Spreading + VFE spike triggers AegisNet ImmuneOS quarantine isolation
        if assessment.spreading_risk == SpreadingRisk::High && telemetry.vfe_micro > 50_000 {
            self.isolated_nodes.insert(
                node_id,
                IsolationRecord {
                    node_id,
                    reason: "BIGI_EPITOPE_SPREADING_AND_VFE_SPIKE".to_string(),
                    height,
                    evidence_hash: telemetry.state_hash,
                    active: true,
                },
            );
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
        let receipt = crypto::hash_borsh(b"civ1/depin/heartbeat-receipt/v1", heartbeat);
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
