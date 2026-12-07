//! Transactions, blocks and the DePIN protocol objects they carry.

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::amm::SwapDirection;
use crate::bridge::{AssetId, BridgeProposal, EthAddress};
use crate::consensus::CommitCertificate;
use crate::crypto::{self, address_of, ctx, hash_borsh, Address, Hash32, Keypair, PublicKey, Signature};
use crate::frx::{FrxProposal, Token};
use crate::merkle;
use crate::nexus::{BigiTelemetry, ConsentGateReceipt, EntityKind, LigiTelemetry};
use crate::recogniser::FieldObservation;
use crate::thinline::{EvidenceLabel, ExperimentRecord};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceClass {
    Compute,
    Storage,
    Network,
    Sensor,
    Research,
}

impl std::str::FromStr for ResourceClass {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        serde_json::from_value(serde_json::Value::String(s.to_string())).map_err(|_| format!("unknown resource class `{s}`"))
    }
}

/// A node's place in the Civilisation.One network model. **Proposed taxonomy, awaiting the
/// owner's confirmation** (Developer 8 task 8.02); it records what the operator declares and
/// grants no permissions by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeClass {
    Centre,
    Country,
    Member,
    Observer,
}

impl std::str::FromStr for NodeClass {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        serde_json::from_value(serde_json::Value::String(s.to_string())).map_err(|_| format!("unknown node class `{s}` (centre, country, member or observer)"))
    }
}

/// Payload that both the operator (tx sender) and the node key sign, mirroring DePIN
/// protocol v1's dual-signature enrollment.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct EnrollmentPayload {
    pub chain_id: String,
    pub operator: Address,
    pub node_id: Address,
    pub resource: ResourceClass,
    pub capability: String,
    pub node_class: NodeClass,
    /// Self-declared: a test or simulated node, never presented as deployed capacity.
    pub simulated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeHealth {
    Healthy,
    Degraded,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct HeartbeatPayload {
    pub chain_id: String,
    pub node_id: Address,
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub lease_duration_ms: u64,
    pub health: NodeHealth,
}

impl HeartbeatPayload {
    pub fn sign(&self, node: &Keypair) -> Signature {
        node.sign(ctx::HEARTBEAT, &borsh::to_vec(self).unwrap())
    }
}

impl EnrollmentPayload {
    pub fn sign_by_node(&self, node: &Keypair) -> Signature {
        node.sign(ctx::ENROLL, &borsh::to_vec(self).unwrap())
    }
}

/// A bounded, node-signed claim that a resource delivered a measurable service.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ContributionEvent {
    pub node_id: Address,
    /// Strictly increasing per node; consumed even when the claim is later rejected.
    pub sequence: u64,
    pub resource: ResourceClass,
    pub started_at_ms: u64,
    pub ended_at_ms: u64,
    pub quantity: u64,
    pub unit: String,
    /// SHA3-256 commitment to the raw evidence bytes (kept off-chain).
    pub evidence_hash: Hash32,
    pub policy_version: u32,
    /// Optional field samples, assessed on-chain by the deterministic recogniser.
    pub observation: Option<FieldObservation>,
}

impl ContributionEvent {
    pub fn id(&self, chain_id: &str) -> Hash32 {
        hash_borsh(b"civ1/depin/event-id/v1", &(chain_id, self))
    }

    pub(crate) fn sign_bytes(&self, chain_id: &str) -> Vec<u8> {
        borsh::to_vec(&(chain_id, self)).unwrap()
    }

    pub fn sign(&self, chain_id: &str, node: &Keypair) -> Signature {
        node.sign(ctx::EVENT, &self.sign_bytes(chain_id))
    }

    pub fn verify(&self, chain_id: &str, node_pk: &PublicKey, sig: &Signature) -> bool {
        crypto::verify(node_pk, ctx::EVENT, &self.sign_bytes(chain_id), sig)
    }
}

pub fn evidence_hash(evidence: &[u8]) -> Hash32 {
    crypto::hash(b"civ1/depin/evidence/v1", evidence)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Accept,
    Reject,
}

/// A protocol upgrade: from `activation_height` on, blocks follow protocol `version`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct UpgradePlan {
    pub version: u32,
    pub activation_height: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TxPayload {
    Transfer {
        to: Address,
        amount: u64,
    },
    /// Sender is the operator; `node_signature` proves control of the node key.
    EnrollNode {
        node_public_key: PublicKey,
        resource: ResourceClass,
        capability: String,
        node_class: NodeClass,
        simulated: bool,
        node_signature: Signature,
    },
    /// Only the enrolling operator may revoke.
    RevokeNode {
        node_id: Address,
    },
    /// Any funded account may relay; authenticity comes from the node signature.
    SubmitContribution {
        event: ContributionEvent,
        node_signature: Signature,
    },
    /// Validator-only: verdict on a quarantined contribution.
    Attest {
        event_id: Hash32,
        verdict: Verdict,
        label: EvidenceLabel,
    },
    /// Anchor a Thin Line experiment record (commitments only).
    RecordExperiment {
        record: ExperimentRecord,
    },
    /// The enrolled node renews its bounded lease and reports health. Any funded account may
    /// relay. Appended last so existing variants keep their borsh tags.
    Heartbeat {
        heartbeat: HeartbeatPayload,
        node_signature: Signature,
    },
    /// Validator-only. `Some(plan)` supports scheduling that upgrade; `None` supports cancelling
    /// the scheduled one. Takes effect once signals for the same target reach >2/3 of power.
    SignalUpgrade {
        plan: Option<UpgradePlan>,
    },
    /// Protocol v3. Move a bridged asset between Civ1 accounts.
    TransferAsset {
        asset: AssetId,
        to: Address,
        amount: u64,
    },
    /// Protocol v3, bridge committee members only: confirm a deposit into the vault. The asset is
    /// minted to `to` once `threshold` members have confirmed the same deposit, recipient and amount.
    ConfirmDeposit {
        asset: AssetId,
        deposit_id: u64,
        to: Address,
        amount: u64,
    },
    /// Protocol v3. Burn a bridged asset for release from the vault to `eth_recipient`.
    Withdraw {
        asset: AssetId,
        amount: u64,
        eth_recipient: EthAddress,
    },
    /// Protocol v3, any single bridge committee member: stop minting and withdrawing an asset.
    /// Only a validator quorum can resume it.
    PauseAsset {
        asset: AssetId,
    },
    /// Protocol v3, validators only: vote for a bridge proposal; it takes effect at >2/3 of power.
    VoteBridge {
        proposal: BridgeProposal,
    },
    /// Protocol v4. A swap order: `amount_in` is held until the end of the block, when every order
    /// on the pool fills at one price (or is refunded in full if it would get less than `min_out`).
    Swap {
        asset: AssetId,
        direction: SwapDirection,
        amount_in: u64,
        min_out: u64,
        /// The order is refused if included after this height.
        expires_at_height: u64,
    },
    /// Protocol v4. Deposit both sides at the pool's ratio; unused amounts stay with the sender.
    AddLiquidity {
        asset: AssetId,
        civ1: u64,
        asset_amount: u64,
        min_shares: u64,
    },
    /// Protocol v4. Burn LP shares for both sides. Always allowed, even when the pool is paused.
    RemoveLiquidity {
        asset: AssetId,
        shares: u64,
        min_civ1: u64,
        min_asset: u64,
    },
    /// Protocol v5, the FRX router: trade `input` for `output`. CIV1 to an asset (or back) is one
    /// `Swap`; asset to asset goes through CIV1, the second leg filling in the next block. If the
    /// second leg can't fill (below `min_out`, a bound, or a pause), the CIV1 goes to the sender.
    RouteSwap {
        input: Token,
        output: Token,
        amount_in: u64,
        min_out: u64,
        /// The order is refused if included after this height.
        expires_at_height: u64,
    },
    /// Protocol v5, any single validator or bridge committee member: pause a pool at once. Only a
    /// validator decision (`VoteFrx`) reopens it. Exits stay open.
    PausePool {
        asset: AssetId,
    },
    /// Protocol v5, validators only: vote for an FRX or country-registry proposal; it is decided at
    /// >2/3 of power and takes effect after its timelock (`frx::FrxAction::delay`).
    VoteFrx {
        proposal: FrxProposal,
    },
    /// Nexus of Unity: register an H/A/M/S entity identity on-chain.
    RegisterEntity {
        kind: EntityKind,
        metadata_hash: Hash32,
    },
    /// LIGI / ConsentGate: pre-approve a device sensor connection before telemetry submission.
    ApproveSensorConnection {
        node_id: Address,
        device_id: String,
        device_platform: String,
        sensor_types: Vec<String>,
        gate: ConsentGateReceipt,
    },
    /// LIGI / Reality Verification: submit signed fixed-point sensor telemetry (requires prior approval).
    SubmitLigiTelemetry {
        node_id: Address,
        telemetry: LigiTelemetry,
        gate_receipt_id: Hash32,
        node_signature: Signature,
    },
    /// Global Knowledge Ledger: anchor an immutable, verifiable knowledge record.
    RecordKnowledge {
        record_id: Hash32,
        content_hash: Hash32,
        domain: String,
        title: String,
        label: EvidenceLabel,
        gate_receipt_id: Option<Hash32>,
    },
    /// AegisNet ImmuneOS: restore an isolated node after remediation (validator or operator + ConsentGate).
    UnisolateNode {
        node_id: Address,
        reason: String,
        gate: Option<ConsentGateReceipt>,
    },
    /// BiGi v8.0.3 + M13 Hybridization: submit post-quantum signed BiGi telemetry (optionally hybridized with a LIGI record).
    SubmitBigiTelemetry {
        node_id: Address,
        telemetry: BigiTelemetry,
        ligi_record_id: Option<Hash32>,
        gate_receipt_id: Hash32,
        node_signature: Signature,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Transaction {
    pub chain_id: String,
    pub sender_public_key: PublicKey,
    pub nonce: u64,
    pub fee: u64,
    pub payload: TxPayload,
}

impl Transaction {
    pub fn sender(&self) -> Address {
        address_of(&self.sender_public_key)
    }

    pub fn sign(self, key: &Keypair) -> SignedTx {
        let signature = key.sign(ctx::TX, &borsh::to_vec(&self).unwrap());
        SignedTx { tx: self, signature }
    }

    /// Sign, raising `fee` to the minimum the chain requires for this transaction's size under
    /// `protocol_version` (`economics::min_fee`). The fee is a fixed-width field, so changing it
    /// doesn't change the size.
    pub fn sign_with_min_fee(mut self, key: &Keypair, flat_min: u64, protocol_version: u32) -> SignedTx {
        let probe = self.clone().sign(key);
        let need = crate::economics::min_fee(flat_min, protocol_version, borsh::object_length(&probe).unwrap());
        if self.fee >= need {
            return probe;
        }
        self.fee = need;
        self.sign(key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct SignedTx {
    pub tx: Transaction,
    pub signature: Signature,
}

impl SignedTx {
    pub fn hash(&self) -> Hash32 {
        hash_borsh(b"civ1/tx-hash/v1", self)
    }

    pub fn verify_signature(&self) -> bool {
        crypto::verify(&self.tx.sender_public_key, ctx::TX, &borsh::to_vec(&self.tx).unwrap(), &self.signature)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct BlockHeader {
    pub chain_id: String,
    pub height: u64,
    pub time_ms: u64,
    pub prev_hash: Hash32,
    pub proposer: Address,
    pub tx_root: Hash32,
    /// Root of the state *after* executing this block's transactions.
    pub state_root: Hash32,
    pub last_commit_hash: Hash32,
    pub validator_set_hash: Hash32,
    /// Protocol version whose rules produced this block; must equal the version the chain
    /// requires at `height`.
    pub protocol_version: u32,
}

impl BlockHeader {
    pub fn hash(&self) -> Hash32 {
        hash_borsh(b"civ1/block/v1", self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Block {
    pub header: BlockHeader,
    pub txs: Vec<SignedTx>,
    /// Commit certificate for the parent block (None only at height 1).
    pub last_commit: Option<CommitCertificate>,
}

impl Block {
    pub fn hash(&self) -> Hash32 {
        self.header.hash()
    }
}

pub fn tx_root(txs: &[SignedTx]) -> Hash32 {
    merkle::root(&txs.iter().map(|t| t.hash()).collect::<Vec<_>>())
}

pub fn commit_hash(c: &Option<CommitCertificate>) -> Hash32 {
    match c {
        Some(c) => hash_borsh(b"civ1/commit/v1", c),
        None => Hash32::ZERO,
    }
}
