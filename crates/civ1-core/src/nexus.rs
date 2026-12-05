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
    pub const BIGI_TELEMETRY: &[u8] = b"civ1/bigi/telemetry/v1";
    pub const M13_HYBRID: &[u8] = b"civ1/m13/hybrid/v1";
}

/// BiGi v8.0.3 fixed-point scale (1.0 = 1_000_000).
pub const BIGI_SCALE: i64 = 1_000_000;
/// T8 quality/provenance floor (0.50 = 500_000 ppm); below this fails closed.
pub const BIGI_MIN_PROVENANCE_PPM: u32 = 500_000;
/// Section 3.1 provenance dampening gate (0.75 = 750_000 ppm).
pub const BIGI_DAMPEN_PROVENANCE_PPM: u32 = 750_000;
/// Maximum valid provenance (1.00 = 1_000_000 ppm); blocks out-of-range bugs (e.g. 4.98).
pub const BIGI_MAX_PROVENANCE_PPM: u32 = 1_000_000;
/// Section 3.3 Cytokine / VFE dampener factor (0.65 = 650_000 ppm).
pub const BIGI_CYTOKINE_DAMPENER_PPM: i64 = 650_000;
/// T7 VFE thermal halt ceiling (60.0 C = 60_000 milli-C).
pub const BIGI_MAX_TEMP_MILLI_C: i64 = 60_000;
/// T7 thermal sensor fail-closed floor (-40.0 C = -40_000 milli-C).
pub const BIGI_MIN_TEMP_MILLI_C: i64 = -40_000;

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

/// Deterministic integer Padé rational approximation of `tanh(x)` in micro-units (`[-1_000_000, 1_000_000]`).
/// Uses `tanh(x) ~= x * (27 + x^2) / (27 + 9 * x^2)` for `|x| < 3.0`, saturating at `±1.0` for `|x| >= 3.0`.
pub fn fixed_tanh_micro(x_micro: i64) -> i64 {
    const S: i128 = BIGI_SCALE as i128;
    let x = x_micro as i128;
    if x >= 3 * S {
        return BIGI_SCALE;
    }
    if x <= -3 * S {
        return -BIGI_SCALE;
    }
    let x2 = (x * x) / S; // x^2 scaled by 1e6
    let num = x * (27 * S + x2); // scaled by 1e12
    let den = 27 * S + 9 * x2; // scaled by 1e6
    let out = num / den; // scaled by 1e6
    out.clamp(-S, S) as i64
}

/// BiGi v8.0.3 Epitope Spreading risk across the 6 biological channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpreadingRisk {
    Low,
    Moderate,
    High,
}

/// BiGi v8.0.3 Tolerance Layer action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToleranceAction {
    Pass,
    PassWithDampening,
    QuarantineReview,
}

/// Post-Quantum resilient BiGi stream telemetry (`BiGi_Data_Stream_Specification_v8.0.3` + T10/T11 fixes).
/// Carries 6 deterministic fixed-point biological/environmental channels:
/// `[alpha, beta, focus, ion_voltage, cellular_stress, immune_marker]`.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct BigiTelemetry {
    pub stream_id: String,
    pub device_id: String,
    /// Honest EEG source mode (`PROXY_NO_BCI` or `LIVE_BCI`).
    pub eeg_mode: String,
    /// Exact integer epoch ms included in signed & hashed bytes (fixes T10).
    pub timestamp_ms: u64,
    pub raw_channels_micro: [i64; 6],
    pub channel_anomalies: [bool; 6],
    /// Provenance score in parts-per-million (`500_000..=1_000_000`).
    pub provenance_ppm: u32,
    /// Number of corroborated cross-validation channels (`0..=6`) for Molecular Mimicry filtering.
    pub corroborated_channels: u8,
    pub volatility_high: bool,
    /// Device thermal reading in milli-Celsius (for T7 VFE thermal halt check).
    pub temp_milli_c: i64,
    pub vfe_micro: u64,
    pub state_hash: Hash32,
}

impl BigiTelemetry {
    pub fn compute_state_hash(&self) -> Hash32 {
        hash_borsh(
            nexus_ctx::BIGI_TELEMETRY,
            &(
                &self.stream_id,
                &self.device_id,
                &self.eeg_mode,
                self.timestamp_ms,
                self.raw_channels_micro,
                self.channel_anomalies,
                self.provenance_ppm,
                self.corroborated_channels,
                self.volatility_high,
                self.temp_milli_c,
                self.vfe_micro,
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

/// Deterministic on-chain evaluation of a BiGi stream under the v8.0.3 Tolerance Layer.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct BigiAssessment {
    pub tanh_activated_micro: [i64; 6],
    /// Uses `raw_channels_micro[2]` (`focus`), fixing T11 (`beta` index bug).
    pub biological_complexity_micro: i64,
    pub effective_provenance_ppm: u32,
    pub spreading_risk: SpreadingRisk,
    pub tolerance_action: ToleranceAction,
}

/// Evaluate BiGi v8.0.3 Tolerance Layer rules deterministically:
/// - T7 VFE thermal veto (`-40.0 C ..= 60.0 C`)
/// - T8 quality/provenance gate (`0.50 ..= 1.00`)
/// - Section 3.1 Molecular Mimicry penalty + `< 0.75` provenance dampening
/// - Section 3.2 Epitope Spreading containment (`>= 3` anomalous channels -> `QuarantineReview`)
/// - Section 3.3 Cytokine dampener (`0.65x`) before `fixed_tanh_micro`
pub fn evaluate_bigi_tolerance(t: &BigiTelemetry) -> Result<BigiAssessment, &'static str> {
    if t.stream_id.trim().is_empty() || t.stream_id.len() > 128 {
        return Err("invalid BiGi stream_id");
    }
    if t.eeg_mode.trim().is_empty() || t.eeg_mode.len() > 64 {
        return Err("invalid BiGi eeg_mode");
    }
    if t.corroborated_channels > 6 {
        return Err("BiGi corroborated_channels must be 0..=6");
    }
    if !(BIGI_MIN_TEMP_MILLI_C..=BIGI_MAX_TEMP_MILLI_C).contains(&t.temp_milli_c) {
        return Err("vfe_veto: thermal sensor out of safe operating bounds");
    }
    if t.provenance_ppm > BIGI_MAX_PROVENANCE_PPM {
        return Err("BiGi provenance_ppm out of range (> 1.0)");
    }
    if t.provenance_ppm < BIGI_MIN_PROVENANCE_PPM {
        return Err("BiGi provenance_ppm below 0.50 minimum quality gate");
    }

    // Molecular Mimicry Filter: uncorroborated "too-perfect" provenance (>0.95 with 0 corroboration) gets a 0.25 penalty.
    let mut effective_provenance_ppm = t.provenance_ppm;
    if t.provenance_ppm > 950_000 && t.corroborated_channels == 0 {
        effective_provenance_ppm = effective_provenance_ppm.saturating_sub(250_000);
    }

    let needs_dampening = t.volatility_high || effective_provenance_ppm < BIGI_DAMPEN_PROVENANCE_PPM;
    let mut tanh_activated_micro = [0i64; 6];
    for (i, &raw) in t.raw_channels_micro.iter().enumerate() {
        let pre_tanh = if needs_dampening {
            ((raw as i128 * BIGI_CYTOKINE_DAMPENER_PPM as i128) / BIGI_SCALE as i128) as i64
        } else {
            raw
        };
        tanh_activated_micro[i] = fixed_tanh_micro(pre_tanh);
    }

    let anomaly_count = t.channel_anomalies.iter().filter(|&&a| a).count();
    let spreading_risk = match anomaly_count {
        0 | 1 => SpreadingRisk::Low,
        2 => SpreadingRisk::Moderate,
        _ => SpreadingRisk::High,
    };

    let tolerance_action = if spreading_risk == SpreadingRisk::High {
        ToleranceAction::QuarantineReview
    } else if needs_dampening {
        ToleranceAction::PassWithDampening
    } else {
        ToleranceAction::Pass
    };

    Ok(BigiAssessment {
        tanh_activated_micro,
        biological_complexity_micro: t.raw_channels_micro[2],
        effective_provenance_ppm,
        spreading_risk,
        tolerance_action,
    })
}

/// Stored on-chain BiGi record.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct BigiRecord {
    pub id: Hash32,
    pub node_id: Address,
    pub approval_id: Hash32,
    pub telemetry: BigiTelemetry,
    pub assessment: BigiAssessment,
    pub m13_hybrid_id: Option<Hash32>,
    pub height: u64,
}

/// M13 Post-Quantum Hybridization of 6 BiGi + 6 LiGi streams (`Bio -> BiGi -> M13 -> LIGI`).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct M13HybridRecord {
    pub id: Hash32,
    pub node_id: Address,
    pub bigi_state_hash: Hash32,
    pub ligi_state_hash: Hash32,
    pub bigi_tanh_micro: [i64; 6],
    pub ligi_channels: [i64; 6],
    pub m13_commitment: Hash32,
    pub height: u64,
}

pub fn hybridize_m13(
    node_id: Address,
    bigi: &BigiTelemetry,
    bigi_eval: &BigiAssessment,
    ligi: &LigiTelemetry,
    height: u64,
) -> M13HybridRecord {
    let ligi_channels = [
        ligi.accel_micro[0],
        ligi.accel_micro[1],
        ligi.accel_micro[2],
        ligi.gyro_micro[0],
        ligi.gyro_micro[1],
        ligi.photonic_lux_milli,
    ];
    let m13_commitment = hash_borsh(
        nexus_ctx::M13_HYBRID,
        &(
            &node_id,
            &bigi.state_hash,
            &ligi.state_hash,
            bigi_eval.tanh_activated_micro,
            ligi_channels,
        ),
    );
    let id = hash_borsh(b"civ1/m13/record/v1", &(&node_id, &m13_commitment, height));
    M13HybridRecord {
        id,
        node_id,
        bigi_state_hash: bigi.state_hash,
        ligi_state_hash: ligi.state_hash,
        bigi_tanh_micro: bigi_eval.tanh_activated_micro,
        ligi_channels,
        m13_commitment,
        height,
    }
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
        if !(gate.scope.starts_with("sensor:") || gate.scope.starts_with("bigi:")) {
            return Err("VSha-3946: consent gate scope must start with `sensor:` or `bigi:`");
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

    #[test]
    fn bigi_v803_tolerance_and_m13_hybridization_are_deterministic_and_pqc_bound() {
        let node = Keypair::from_seed([7; 32]);
        let mut bigi = BigiTelemetry {
            stream_id: "cardiac_ion_voltage_3946".into(),
            device_id: "SUPER_NODE_0_S25_ULTRA".into(),
            eeg_mode: "PROXY_NO_BCI".into(),
            timestamp_ms: 1_750_000_001_000,
            raw_channels_micro: [11_330_000, 24_110_000, 1_004_300, -724_000, 310_000, 120_000],
            channel_anomalies: [false, false, false, false, false, false],
            provenance_ppm: 870_000,
            corroborated_channels: 2,
            volatility_high: false,
            temp_milli_c: 44_000,
            vfe_micro: 32_400,
            state_hash: Hash32::ZERO,
        };
        // T10 fix: state_hash is independently verifiable from payload fields alone
        bigi.state_hash = bigi.compute_state_hash();
        let sig = bigi.sign(&node);
        assert!(bigi.verify_signature(node.public(), &sig));

        let eval = evaluate_bigi_tolerance(&bigi).unwrap();
        // T11 fix: biological_complexity_micro uses focus (index 2 = 1_004_300), not beta (index 1)
        assert_eq!(eval.biological_complexity_micro, 1_004_300);
        assert_eq!(eval.spreading_risk, SpreadingRisk::Low);
        assert_eq!(eval.tolerance_action, ToleranceAction::Pass);

        // T7 thermal veto (> 60.0 C) fails closed
        let mut overheated = bigi.clone();
        overheated.temp_milli_c = 61_000;
        assert!(evaluate_bigi_tolerance(&overheated).is_err());

        // T8 quality gate (< 0.50 or > 1.00 like 4.98) fails closed
        let mut low_q = bigi.clone();
        low_q.provenance_ppm = 300_000;
        assert!(evaluate_bigi_tolerance(&low_q).is_err());
        let mut bug_q = bigi.clone();
        bug_q.provenance_ppm = 4_980_000;
        assert!(evaluate_bigi_tolerance(&bug_q).is_err());

        // Epitope spreading: >= 3 channel anomalies -> QuarantineReview
        let mut spreading = bigi.clone();
        spreading.channel_anomalies = [true, true, true, false, false, false];
        let eval_spread = evaluate_bigi_tolerance(&spreading).unwrap();
        assert_eq!(eval_spread.spreading_risk, SpreadingRisk::High);
        assert_eq!(eval_spread.tolerance_action, ToleranceAction::QuarantineReview);

        // M13 hybridization of 6 BiGi + 6 LiGi streams
        let mut ligi = LigiTelemetry {
            device_id: "SUPER_NODE_0_S25_ULTRA".into(),
            device_platform: "android-termux".into(),
            timestamp_ms: 1_750_000_001_000,
            photonic_lux_milli: 250_000,
            accel_micro: [0, 0, 9_810_000],
            gyro_micro: [0, 0, 0],
            qml_vector: Hash32([3; 32]),
            state_hash: Hash32::ZERO,
        };
        ligi.state_hash = ligi.compute_state_hash();
        let m13 = hybridize_m13(node.address(), &bigi, &eval, &ligi, 5);
        assert_ne!(m13.m13_commitment, Hash32::ZERO);
        assert_eq!(m13.bigi_tanh_micro, eval.tanh_activated_micro);
        assert_eq!(m13.ligi_channels[2], 9_810_000);
    }
}
