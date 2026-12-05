//! Hardware Security Module (PKCS#11) & Post-Quantum (`aegisnet-hsm`) integration for `civ1-node`.
//!
//! Wraps `HsmAtomicSigner` (monotonic `u64` counter), `SoftwareMlDsa65`, `atomic_sign_hybrid`,
//! and `SignedTimeline` append-only audit logs.

use std::path::Path;

use aegisnet_hsm::{
    atomic_sign_hybrid, verify_json, Channel, HsmAtomicSigner, SignedTimeline, SoftwareMlDsa65,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HsmSignedEvent {
    pub state_counter: u64,
    pub classical_sig_hex: Option<String>,
    pub ml_dsa_sig_hex: String,
    pub ml_dsa_pubkey_hex: String,
    pub timeline_len: u64,
}

/// Manages node-level HSM atomic signing (when PKCS#11 is configured) + ML-DSA-65 + SignedTimeline.
pub struct HsmAuditBridge {
    hsm: Option<HsmAtomicSigner>,
    pq: SoftwareMlDsa65,
    timeline: SignedTimeline,
    software_counter: u64,
}

impl HsmAuditBridge {
    /// Initialize with an optional PKCS#11 HSM library path, PIN, and key label.
    pub fn new(pkcs11_lib: Option<&Path>, pin: Option<&str>, key_label: Option<&str>) -> Result<Self, String> {
        let hsm = match (pkcs11_lib, pin, key_label) {
            (Some(lib), Some(p), Some(lbl)) => {
                let lib_str = lib.to_str().ok_or_else(|| "non-UTF-8 PKCS#11 path".to_string())?;
                let signer = HsmAtomicSigner::new(lib_str, p, lbl).map_err(|e| format!("HSM init failed: {e}"))?;
                Some(signer)
            }
            (None, None, None) => None,
            _ => return Err("HSM requires pkcs11_lib, pin, and key_label together".into()),
        };
        Ok(Self {
            hsm,
            pq: SoftwareMlDsa65::generate(),
            timeline: SignedTimeline::generate(),
            software_counter: 0,
        })
    }

    pub fn has_hsm(&self) -> bool {
        self.hsm.is_some()
    }

    pub fn timeline_public_key(&self) -> Vec<u8> {
        self.timeline.public_key_bytes()
    }

    pub fn timeline_len(&self) -> u64 {
        self.timeline.len()
    }

    /// Sign `payload` with monotonic counter binding (hybrid HSM + ML-DSA-65 if HSM is attached,
    /// or software ML-DSA-65 otherwise) and append to the tamper-evident `SignedTimeline`.
    pub fn sign_and_record(&mut self, channel: Channel, payload: &[u8]) -> Result<HsmSignedEvent, String> {
        let (state_counter, classical_sig_hex, ml_dsa_sig_hex) = if let Some(hsm) = self.hsm.as_mut() {
            let hybrid = atomic_sign_hybrid(hsm, &self.pq, payload).map_err(|e| format!("hybrid sign failed: {e}"))?;
            (
                hybrid.classical.state_counter,
                Some(hex::encode(&hybrid.classical.signature)),
                hex::encode(&hybrid.ml_dsa.signature),
            )
        } else {
            self.software_counter = self
                .software_counter
                .checked_add(1)
                .ok_or_else(|| "software counter exhausted".to_string())?;
            let pq_sig = self
                .pq
                .sign_bound(self.software_counter, payload)
                .map_err(|e| format!("ML-DSA sign failed: {e}"))?;
            (self.software_counter, None, hex::encode(&pq_sig.signature))
        };

        self.timeline
            .append(channel, payload)
            .map_err(|e| format!("timeline append failed: {e}"))?;

        Ok(HsmSignedEvent {
            state_counter,
            classical_sig_hex,
            ml_dsa_sig_hex,
            ml_dsa_pubkey_hex: hex::encode(self.pq.public_key_bytes()),
            timeline_len: self.timeline.len(),
        })
    }

    pub fn export_timeline_json(&self) -> Result<String, String> {
        self.timeline.records_json().map_err(|e| format!("timeline export failed: {e}"))
    }

    pub fn verify_timeline(&self) -> Result<(), String> {
        let pk = self.timeline.public_key_bytes();
        self.timeline.verify(&pk).map_err(|e| format!("timeline verify failed: {e}"))
    }

    pub fn verify_exported_json(json_str: &str, trusted_pubkey: &[u8], expected_len: u64) -> Result<(), String> {
        verify_json(json_str, trusted_pubkey, expected_len).map_err(|e| format!("timeline JSON verify failed: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_bridge_records_and_verifies_timeline() {
        let mut bridge = HsmAuditBridge::new(None, None, None).unwrap();
        assert!(!bridge.has_hsm());

        let e1 = bridge.sign_and_record(Channel::A2m, b"sensor-approval-1").unwrap();
        assert_eq!(e1.state_counter, 1);
        assert!(e1.classical_sig_hex.is_none());
        assert_eq!(e1.timeline_len, 1);

        let e2 = bridge.sign_and_record(Channel::M2m, b"ligi-telemetry-2").unwrap();
        assert_eq!(e2.state_counter, 2);
        assert_eq!(e2.timeline_len, 2);

        bridge.verify_timeline().unwrap();
        let json = bridge.export_timeline_json().unwrap();
        let pk = bridge.timeline_public_key();
        HsmAuditBridge::verify_exported_json(&json, &pk, 2).unwrap();
        assert!(HsmAuditBridge::verify_exported_json(&json, &pk, 3).is_err());
    }
}
