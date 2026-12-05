//! Nexus of Unity (`H/A/M/S`), `ConsentGate` (Envelope 1.1.0), LIGI Reality Verification,
//! AegisNet ImmuneOS isolation, VSha-3946 ethical validation, and Global Knowledge Ledger types.

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::crypto::{self, address_of, ctx, hash_borsh, Address, Hash32, Keypair, PublicKey, Signature};
use crate::thinline::EvidenceLabel;

/// Gravity constant in micro-m/s^2 (9.81 m/s^2 = 9_810_000).
pub const GRAVITY_Z_MICRO: i64 = 9_810_000;
/// Physics validation tolerance in micro-m/s^2 (0.05 m/s^2 = 50_000).
pub const GRAVITY_TOLERANCE_MICRO: i64 = 50_000;

pub const ENVELOPE_SCHEMA_VERSION: &str = "1.1.0";

pub mod nexus_ctx {
    pub const CONSENT_GATE: &[u8] = b"civ1/consent-gate/v1";
    pub const ENVELOPE: &[u8] = b"civ1/envelope/v1";
    pub const LIGI_TELEMETRY: &[u8] = b"civ1/ligi/telemetry/v1";
}

/// H/A/M/S ontological entity classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Human,
    Agent,
    Machine,
    System,
}

impl std::str::FromStr for EntityKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "h" | "human" => Ok(Self::Human),
            "a" | "agent" => Ok(Self::Agent),
            "m" | "machine" => Ok(Self::Machine),
            "s" | "system" => Ok(Self::System),
            _ => Err(format!("unknown entity kind `{s}` (expected human, agent, machine, or system)")),
        }
    }
}

/// Communication interface matrix direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum InterfaceDirection {
    H2A,
    H2M,
    H2S,
    H2H,
    A2M,
    A2S,
    A2A,
    M2S,
    M2M,
    S2A,
    S2S,
}

impl InterfaceDirection {
    pub fn requires_human_consent(self) -> bool {
        matches!(self, Self::H2A | Self::H2M | Self::H2S | Self::H2H)
    }

    pub fn requires_root_authority_grant(self) -> bool {
        matches!(self, Self::A2M | Self::A2S | Self::S2A)
    }
}

impl std::str::FromStr for InterfaceDirection {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_uppercase().as_str() {
            "H2A" => Ok(Self::H2A),
            "H2M" => Ok(Self::H2M),
            "H2S" => Ok(Self::H2S),
            "H2H" => Ok(Self::H2H),
            "A2M" => Ok(Self::A2M),
            "A2S" => Ok(Self::A2S),
            "A2A" => Ok(Self::A2A),
            "M2S" => Ok(Self::M2S),
            "M2M" => Ok(Self::M2M),
            "S2A" => Ok(Self::S2A),
            "S2S" => Ok(Self::S2S),
            _ => Err(format!("unknown interface direction `{s}`")),
        }
    }
}

/// On-chain H/A/M/S entity registration.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct EntityRecord {
    pub address: Address,
    pub kind: EntityKind,
    pub metadata_hash: Hash32,
    pub registered_height: u64,
    pub active: bool,
}

/// Cryptographic ConsentGate receipt with SHA3-256 digest and ML-DSA-65 signature.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ConsentGateReceipt {
    pub receipt_hash: Hash32,
    pub interface: InterfaceDirection,
    pub granter_public_key: PublicKey,
    pub grantee: Address,
    pub scope: String,
    /// Expiry in epoch ms; 0 means non-expiring.
    pub expires_at_ms: u64,
    /// Required for autonomous A2M / A2S / S2A authority grants.
    pub root_authority_grant: Option<Hash32>,
    pub signature: Signature,
}

impl ConsentGateReceipt {
    pub fn compute_hash(
        interface: InterfaceDirection,
        granter: &Address,
        grantee: &Address,
        scope: &str,
        expires_at_ms: u64,
        root_authority_grant: &Option<Hash32>,
    ) -> Hash32 {
        hash_borsh(
            nexus_ctx::CONSENT_GATE,
            &(interface, granter, grantee, scope, expires_at_ms, root_authority_grant),
        )
    }

    pub fn issue(
        granter: &Keypair,
        interface: InterfaceDirection,
        grantee: Address,
        scope: impl Into<String>,
        expires_at_ms: u64,
        root_authority_grant: Option<Hash32>,
    ) -> Self {
        let scope = scope.into();
        let granter_addr = granter.address();
        let receipt_hash = Self::compute_hash(interface, &granter_addr, &grantee, &scope, expires_at_ms, &root_authority_grant);
        let signature = granter.sign(nexus_ctx::CONSENT_GATE, &receipt_hash.0);
        Self {
            receipt_hash,
            interface,
            granter_public_key: granter.public().clone(),
            grantee,
            scope,
            expires_at_ms,
            root_authority_grant,
            signature,
        }
    }

    pub fn granter_address(&self) -> Address {
        address_of(&self.granter_public_key)
    }

    /// Null-Policy fail-closed verification.
    pub fn verify(&self, now_ms: u64) -> Result<(), &'static str> {
        if self.scope.trim().is_empty() || self.scope.len() > 128 {
            return Err("invalid consent gate scope");
        }
        if self.expires_at_ms > 0 && now_ms > self.expires_at_ms {
            return Err("consent gate receipt expired");
        }
        if self.interface.requires_root_authority_grant() && self.root_authority_grant.is_none() {
            return Err("root authority grant required for autonomous interface");
        }
        let expected = Self::compute_hash(
            self.interface,
            &self.granter_address(),
            &self.grantee,
            &self.scope,
            self.expires_at_ms,
            &self.root_authority_grant,
        );
        if self.receipt_hash != expected {
            return Err("consent gate receipt hash mismatch");
        }
        if !crypto::verify(&self.granter_public_key, nexus_ctx::CONSENT_GATE, &self.receipt_hash.0, &self.signature) {
            return Err("invalid consent gate signature");
        }
        Ok(())
    }
}

/// Envelope Schema 1.1.0 for network/admission messages.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Envelope {
    pub version: String,
    pub interface: InterfaceDirection,
    pub nonce: u64,
    pub timestamp: String,
    pub gate: ConsentGateReceipt,
    pub sender_public_key: PublicKey,
    pub payload_hash: Hash32,
    pub signature: Signature,
}

impl Envelope {
    pub fn sign(
        sender: &Keypair,
        interface: InterfaceDirection,
        nonce: u64,
        timestamp: impl Into<String>,
        gate: ConsentGateReceipt,
        payload_hash: Hash32,
    ) -> Self {
        let timestamp = timestamp.into();
        let body = borsh::to_vec(&(
            ENVELOPE_SCHEMA_VERSION,
            interface,
            nonce,
            &timestamp,
            &gate.receipt_hash,
            &payload_hash,
        ))
        .unwrap();
        let signature = sender.sign(nexus_ctx::ENVELOPE, &body);
        Self {
            version: ENVELOPE_SCHEMA_VERSION.to_string(),
            interface,
            nonce,
            timestamp,
            gate,
            sender_public_key: sender.public().clone(),
            payload_hash,
            signature,
        }
    }

    pub fn verify(&self, expected_payload_hash: &Hash32, now_ms: u64) -> Result<(), &'static str> {
        if self.version != ENVELOPE_SCHEMA_VERSION {
            return Err("unsupported envelope schema version");
        }
        if self.timestamp.trim().is_empty() || !self.timestamp.contains('T') {
            return Err("invalid RFC 3339 timestamp");
        }
        if self.payload_hash != *expected_payload_hash {
            return Err("envelope payload hash mismatch");
        }
        if self.interface != self.gate.interface {
            return Err("envelope interface does not match consent gate");
        }
        self.gate.verify(now_ms)?;
        let body = borsh::to_vec(&(
            &self.version,
            self.interface,
            self.nonce,
            &self.timestamp,
            &self.gate.receipt_hash,
            &self.payload_hash,
        ))
        .map_err(|_| "envelope encode error")?;
        if !crypto::verify(&self.sender_public_key, nexus_ctx::ENVELOPE, &body, &self.signature) {
            return Err("invalid envelope signature");
        }
        Ok(())
    }
}

/// Pre-approved device sensor connection record (required before LIGI telemetry is accepted).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct SensorApproval {
    pub approval_id: Hash32,
    pub node_id: Address,
    pub operator: Address,
    pub device_id: String,
    pub device_platform: String,
    pub sensor_types: Vec<String>,
    pub gate_receipt_id: Hash32,
    pub approved_height: u64,
    pub revoked: bool,
}

pub fn sensor_approval_key(node_id: &Address, device_id: &str) -> Hash32 {
    hash_borsh(b"civ1/sensor-approval/v1", &(node_id, device_id))
}

/// Deterministic fixed-point LIGI sensor telemetry (`MOD-LIGI-001`).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct LigiTelemetry {
    pub device_id: String,
    pub device_platform: String,
    pub timestamp_ms: u64,
    pub photonic_lux_milli: i64,
    /// [x, y, z] in micro-m/s^2 (9.81 m/s^2 = 9_810_000).
    pub accel_micro: [i64; 3],
    /// [x, y, z] in micro-rad/s.
    pub gyro_micro: [i64; 3],
    pub qml_vector: Hash32,
    pub state_hash: Hash32,
}

impl LigiTelemetry {
    pub fn compute_state_hash(&self) -> Hash32 {
        hash_borsh(
            nexus_ctx::LIGI_TELEMETRY,
            &(
                &self.device_id,
                &self.device_platform,
                self.timestamp_ms,
                self.photonic_lux_milli,
                self.accel_micro,
                self.gyro_micro,
                self.qml_vector,
            ),
        )
    }

    pub fn sign(&self, node: &Keypair) -> Signature {
        node.sign(ctx::EVENT, &borsh::to_vec(self).unwrap())
    }

    pub fn verify_signature(&self, node_pk: &PublicKey, sig: &Signature) -> bool {
        crypto::verify(node_pk, ctx::EVENT, &borsh::to_vec(self).unwrap(), sig)
    }
}

/// Stored LIGI telemetry record on-chain.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct LigiRecord {
    pub id: Hash32,
    pub node_id: Address,
    pub approval_id: Hash32,
    pub telemetry: LigiTelemetry,
    pub physics_valid: bool,
    pub validation_state: String,
    pub height: u64,
}

/// Deterministic integer fixed-point physics check (`MOD-ASI-005`).
pub fn validate_ligi_physics(telemetry: &LigiTelemetry) -> (bool, &'static str) {
    let z = telemetry.accel_micro[2];
    let dev = z.abs_diff(GRAVITY_Z_MICRO);
    if dev <= GRAVITY_TOLERANCE_MICRO as u64 {
        (true, "STABLE_REALITY")
    } else {
        (false, "PHYSICS_ANOMALY_DETECTED")
    }
}

/// AegisNet ImmuneOS v8.0.3-sovereign node isolation record.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct IsolationRecord {
    pub node_id: Address,
    pub reason: String,
    pub height: u64,
    pub evidence_hash: Hash32,
    pub active: bool,
}

/// Global decentralized knowledge ledger entry.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct KnowledgeEntry {
    pub record_id: Hash32,
    pub author: Address,
    pub entity_kind: EntityKind,
    pub content_hash: Hash32,
    pub domain: String,
    pub title: String,
    pub label: EvidenceLabel,
    pub gate_receipt_id: Option<Hash32>,
    pub height: u64,
}

/// VSha-3946 Ethical & Ontological Protocol validator.
pub struct VSha3946Validator;

impl VSha3946Validator {
    pub fn validate_sensor_approval(
        gate: &ConsentGateReceipt,
        operator: &Address,
        node_id: &Address,
        now_ms: u64,
    ) -> Result<(), &'static str> {
        gate.verify(now_ms)?;
        if gate.granter_address() != *operator {
            return Err("VSha-3946: consent gate granter must be node operator");
        }
        if gate.grantee != *node_id {
            return Err("VSha-3946: consent gate grantee must be target node");
        }
        if !gate.scope.starts_with("sensor:") {
            return Err("VSha-3946: consent gate scope must start with `sensor:`");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_gate_and_envelope_roundtrip_and_null_policy() {
        let operator = Keypair::from_seed([1; 32]);
        let node = Keypair::from_seed([2; 32]);
        let gate = ConsentGateReceipt::issue(
            &operator,
            InterfaceDirection::H2M,
            node.address(),
            "sensor:connect",
            2_000_000,
            None,
        );
        assert!(gate.verify(1_000_000).is_ok());
        assert!(gate.verify(3_000_000).is_err(), "expired gate rejected");

        let payload_hash = Hash32([7; 32]);
        let env = Envelope::sign(
            &operator,
            InterfaceDirection::H2M,
            1,
            "2026-12-05T21:00:00Z",
            gate.clone(),
            payload_hash,
        );
        assert!(env.verify(&payload_hash, 1_000_000).is_ok());
        assert!(env.verify(&Hash32([8; 32]), 1_000_000).is_err(), "payload mismatch rejected");

        // Autonomous A2M without Root Authority Grant must fail-closed.
        let bad_a2m = ConsentGateReceipt::issue(
            &operator,
            InterfaceDirection::A2M,
            node.address(),
            "sensor:connect",
            0,
            None,
        );
        assert!(bad_a2m.verify(1_000_000).is_err());
    }

    #[test]
    fn ligi_physics_validation_is_deterministic() {
        let mut t = LigiTelemetry {
            device_id: "SUPER_NODE_0_S25_ULTRA".into(),
            device_platform: "android-termux".into(),
            timestamp_ms: 1000,
            photonic_lux_milli: 250_000,
            accel_micro: [0, 0, 9_810_000],
            gyro_micro: [0, 0, 0],
            qml_vector: Hash32([1; 32]),
            state_hash: Hash32::ZERO,
        };
        t.state_hash = t.compute_state_hash();
        assert_eq!(validate_ligi_physics(&t), (true, "STABLE_REALITY"));

        t.accel_micro[2] = 12_000_000;
        assert_eq!(validate_ligi_physics(&t), (false, "PHYSICS_ANOMALY_DETECTED"));
    }
}
