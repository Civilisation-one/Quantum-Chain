//! Post-Quantum Authenticated Encryption Vault (`ML-KEM-768` / FIPS 203 + `ChaCha20-Poly1305` + `SHA3-256`).
//!
//! Encrypts confidential off-chain BiGi, LIGI, DePIN, and Knowledge raw evidence blobs to a
//! recipient's post-quantum `ML-KEM-768` encapsulation key while binding caller Associated Data
//! (`aad`) and producing a canonical `SHA3-256` `plaintext_commitment` suitable for on-chain anchoring.

use borsh::{BorshDeserialize, BorshSerialize};
use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce, Tag};
use ml_kem::kem::{Decapsulate, KeyExport};
use ml_kem::{B32, Ciphertext, DecapsulationKey, EncapsulationKey, MlKem768, Seed};
use serde::{Deserialize, Serialize};

use crate::crypto::{self, Hash32};

pub const ML_KEM_768_EK_LEN: usize = 1184;
pub const ML_KEM_768_CT_LEN: usize = 1088;
pub const ML_KEM_SEED_LEN: usize = 64;
pub const AEAD_TAG_LEN: usize = 16;

pub mod vault_ctx {
    pub const PLAINTEXT_COMMITMENT: &[u8] = b"civ1/pq-vault/plaintext/v1";
    pub const ENVELOPE_COMMITMENT: &[u8] = b"civ1/pq-vault/envelope/v1";
    pub const AEAD_KEY_KDF: &[u8] = b"civ1/pq-vault/aead-key/v1";
}

/// FIPS 203 ML-KEM-768 keypair backed by a 64-byte `(d || z)` seed.
#[derive(Clone)]
pub struct PqKemKeypair {
    dk: DecapsulationKey<MlKem768>,
    seed: [u8; ML_KEM_SEED_LEN],
}

impl PqKemKeypair {
    pub fn from_seed(seed: [u8; ML_KEM_SEED_LEN]) -> Self {
        let s = Seed::try_from(seed.as_slice()).expect("64-byte seed");
        let dk = DecapsulationKey::<MlKem768>::from_seed(s);
        Self { dk, seed }
    }

    pub fn generate() -> Result<Self, String> {
        let mut seed = [0u8; ML_KEM_SEED_LEN];
        getrandom::fill(&mut seed).map_err(|e| format!("RNG error: {e}"))?;
        Ok(Self::from_seed(seed))
    }

    pub fn seed_bytes(&self) -> &[u8; ML_KEM_SEED_LEN] {
        &self.seed
    }

    pub fn encapsulation_key_bytes(&self) -> Vec<u8> {
        self.dk.encapsulation_key().to_bytes().to_vec()
    }
}

/// Portable JSON key file representation for ML-KEM-768 keys.
#[derive(Clone, Serialize, Deserialize)]
pub struct PqKemKeyFile {
    pub algorithm: String,
    pub encapsulation_key_hex: String,
    pub seed_hex: String,
}

impl PqKemKeyFile {
    pub fn from_keypair(kp: &PqKemKeypair) -> Self {
        Self {
            algorithm: "ML-KEM-768".to_string(),
            encapsulation_key_hex: hex::encode(kp.encapsulation_key_bytes()),
            seed_hex: hex::encode(kp.seed_bytes()),
        }
    }

    pub fn to_keypair(&self) -> Result<PqKemKeypair, String> {
        if self.algorithm != "ML-KEM-768" {
            return Err(format!("unsupported KEM algorithm `{}`", self.algorithm));
        }
        let raw = hex::decode(self.seed_hex.trim()).map_err(|e| format!("invalid seed hex: {e}"))?;
        let seed: [u8; ML_KEM_SEED_LEN] = raw.try_into().map_err(|_| "ML-KEM seed must be 64 bytes".to_string())?;
        let kp = PqKemKeypair::from_seed(seed);
        if hex::encode(kp.encapsulation_key_bytes()) != self.encapsulation_key_hex.trim().to_ascii_lowercase() {
            return Err("encapsulation_key_hex does not match seed".to_string());
        }
        Ok(kp)
    }
}

/// Sealed post-quantum evidence envelope (`ML-KEM-768` + `ChaCha20-Poly1305` + `SHA3-256`).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct PqSealedEnvelope {
    pub kem_ciphertext: Vec<u8>,
    pub aead_nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
    /// Canonical SHA3-256 commitment to the unencrypted evidence bytes (for on-chain anchoring).
    pub plaintext_commitment: Hash32,
}

impl PqSealedEnvelope {
    pub fn envelope_commitment(&self) -> Hash32 {
        crypto::hash_borsh(vault_ctx::ENVELOPE_COMMITMENT, self)
    }
}

pub fn plaintext_commitment(plaintext: &[u8]) -> Hash32 {
    crypto::hash(vault_ctx::PLAINTEXT_COMMITMENT, plaintext)
}

fn derive_aead_key(shared_secret: &[u8], kem_ct: &[u8], nonce: &[u8; 12], aad: &[u8]) -> [u8; 32] {
    crypto::hash_parts(vault_ctx::AEAD_KEY_KDF, &[shared_secret, kem_ct, nonce, aad]).0
}

/// Seal `plaintext` to `recipient_ek_bytes` (`1184`-byte FIPS 203 ML-KEM-768 encapsulation key),
/// authenticating `aad` (e.g. `node_id || stream_id || chain_id`).
pub fn seal_evidence(recipient_ek_bytes: &[u8], aad: &[u8], plaintext: &[u8]) -> Result<PqSealedEnvelope, String> {
    let mut m_bytes = [0u8; 32];
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut m_bytes).map_err(|e| format!("RNG error: {e}"))?;
    getrandom::fill(&mut nonce_bytes).map_err(|e| format!("RNG error: {e}"))?;
    seal_evidence_deterministic(recipient_ek_bytes, aad, plaintext, m_bytes, nonce_bytes)
}

/// Deterministic variant of [`seal_evidence`] with explicit randomness (`m_bytes`, `nonce_bytes`) for KAT/unit tests.
pub fn seal_evidence_deterministic(
    recipient_ek_bytes: &[u8],
    aad: &[u8],
    plaintext: &[u8],
    m_bytes: [u8; 32],
    aead_nonce: [u8; 12],
) -> Result<PqSealedEnvelope, String> {
    if recipient_ek_bytes.len() != ML_KEM_768_EK_LEN {
        return Err(format!("expected {ML_KEM_768_EK_LEN}-byte ML-KEM-768 encapsulation key, got {}", recipient_ek_bytes.len()));
    }
    let ek_arr = recipient_ek_bytes.try_into().map_err(|_| "invalid encapsulation key slice".to_string())?;
    let ek = EncapsulationKey::<MlKem768>::new(ek_arr).map_err(|_| "invalid ML-KEM-768 encapsulation key".to_string())?;

    let m = B32::from(m_bytes);
    let (kem_ct, shared_secret) = ek.encapsulate_deterministic(&m);
    let kem_ciphertext = kem_ct.to_vec();

    let key_bytes = derive_aead_key(shared_secret.as_slice(), &kem_ciphertext, &aead_nonce, aad);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&key_bytes));

    let mut buffer = plaintext.to_vec();
    let tag = cipher
        .encrypt_in_place_detached(Nonce::from_slice(&aead_nonce), aad, &mut buffer)
        .map_err(|_| "ChaCha20-Poly1305 encryption failed".to_string())?;
    buffer.extend_from_slice(tag.as_slice());

    Ok(PqSealedEnvelope {
        kem_ciphertext,
        aead_nonce,
        ciphertext: buffer,
        plaintext_commitment: plaintext_commitment(plaintext),
    })
}

/// Open and authenticate a [`PqSealedEnvelope`] using the recipient's [`PqKemKeypair`].
/// Fails closed if any byte of `kem_ciphertext`, `aead_nonce`, `ciphertext`, `aad`, or `plaintext_commitment` was altered.
pub fn open_evidence(recipient: &PqKemKeypair, aad: &[u8], env: &PqSealedEnvelope) -> Result<Vec<u8>, String> {
    if env.kem_ciphertext.len() != ML_KEM_768_CT_LEN {
        return Err(format!("expected {ML_KEM_768_CT_LEN}-byte ML-KEM-768 ciphertext, got {}", env.kem_ciphertext.len()));
    }
    if env.ciphertext.len() < AEAD_TAG_LEN {
        return Err("AEAD ciphertext shorter than authentication tag".to_string());
    }
    let ct_arr: &Ciphertext<MlKem768> = env
        .kem_ciphertext
        .as_slice()
        .try_into()
        .map_err(|_| "invalid ML-KEM-768 ciphertext length".to_string())?;
    let shared_secret = recipient.dk.decapsulate(ct_arr);

    let key_bytes = derive_aead_key(shared_secret.as_slice(), &env.kem_ciphertext, &env.aead_nonce, aad);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&key_bytes));

    let split_at = env.ciphertext.len() - AEAD_TAG_LEN;
    let mut buffer = env.ciphertext[..split_at].to_vec();
    let tag = Tag::from_slice(&env.ciphertext[split_at..]);

    cipher
        .decrypt_in_place_detached(Nonce::from_slice(&env.aead_nonce), aad, &mut buffer, tag)
        .map_err(|_| "AEAD authentication failed (wrong key, tampered ciphertext, or mismatched AAD)".to_string())?;

    if plaintext_commitment(&buffer) != env.plaintext_commitment {
        return Err("plaintext_commitment mismatch".to_string());
    }
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ml_kem_768_chacha20poly1305_seal_open_and_tamper_rejection() {
        let recipient = PqKemKeypair::from_seed([0x42; 64]);
        let wrong_recipient = PqKemKeypair::from_seed([0x99; 64]);
        let ek = recipient.encapsulation_key_bytes();
        assert_eq!(ek.len(), ML_KEM_768_EK_LEN);

        let aad = b"civ1/bigi-ligi/SUPER_NODE_0_S25_ULTRA";
        let raw_evidence = b"{\"bigi_channels\":[11330000,24110000,1004300],\"ligi_lux\":250000}";

        let sealed = seal_evidence(&ek, aad, raw_evidence).unwrap();
        assert_eq!(sealed.kem_ciphertext.len(), ML_KEM_768_CT_LEN);
        assert_eq!(sealed.plaintext_commitment, plaintext_commitment(raw_evidence));

        let opened = open_evidence(&recipient, aad, &sealed).unwrap();
        assert_eq!(opened, raw_evidence);

        // Wrong recipient key fails closed (ML-KEM implicit rejection -> derived AEAD key mismatch)
        assert!(open_evidence(&wrong_recipient, aad, &sealed).is_err());

        // Mismatched AAD fails closed
        assert!(open_evidence(&recipient, b"wrong-aad", &sealed).is_err());

        // Bit-flip in AEAD ciphertext fails closed
        let mut tampered_ct = sealed.clone();
        tampered_ct.ciphertext[0] ^= 0x01;
        assert!(open_evidence(&recipient, aad, &tampered_ct).is_err());

        // Bit-flip in ML-KEM ciphertext fails closed
        let mut tampered_kem = sealed;
        tampered_kem.kem_ciphertext[10] ^= 0x80;
        assert!(open_evidence(&recipient, aad, &tampered_kem).is_err());

        // KeyFile roundtrip
        let kf = PqKemKeyFile::from_keypair(&recipient);
        let restored = kf.to_keypair().unwrap();
        assert_eq!(restored.encapsulation_key_bytes(), ek);
    }
}
