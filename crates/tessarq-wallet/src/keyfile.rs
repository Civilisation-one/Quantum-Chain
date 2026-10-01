//! Key files: the CLI's format, shared with the browser wallet so keys move freely between them.
//!
//! A key file holds an ML-DSA-65 key's 32-byte seed, either in plaintext (local testnets only) or
//! encrypted with Argon2id (64 MiB, 3 passes) and XChaCha20-Poly1305, with the public key as the
//! associated data so a ciphertext can't be moved to a different key file.

use serde::{Deserialize, Serialize};
use tessarq_core::crypto::{random_bytes, Keypair, PublicKey};

/// Argon2id cost: 64 MiB, 3 passes (OWASP-recommended range).
pub const KDF_M_COST_KIB: u32 = 64 * 1024;
pub const KDF_T_COST: u32 = 3;
pub const MIN_PASSWORD_LEN: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedSeed {
    pub kdf: String,
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub salt: String,
    pub cipher: String,
    pub nonce: String,
    pub ciphertext: String,
}

fn derive_key(password: &str, salt: &[u8], m: u32, t: u32, p: u32) -> Result<[u8; 32], String> {
    let params = argon2::Params::new(m, t, p, Some(32)).map_err(|e| e.to_string())?;
    let mut key = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| e.to_string())?;
    Ok(key)
}

/// Encrypt a 32-byte secret under `password`, bound to `aad` (the key's public identity) so the
/// ciphertext can't be moved to another key file.
pub fn encrypt_secret(secret: &[u8; 32], aad: &[u8], password: &str) -> Result<EncryptedSeed, String> {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    if password.len() < MIN_PASSWORD_LEN {
        return Err("key password must be at least 12 characters".into());
    }
    let salt: [u8; 16] = random_bytes();
    let nonce: [u8; 24] = random_bytes();
    let key = derive_key(password, &salt, KDF_M_COST_KIB, KDF_T_COST, 1)?;
    let cipher = chacha20poly1305::XChaCha20Poly1305::new(&key.into());
    let ciphertext = cipher.encrypt(&nonce.into(), Payload { msg: secret, aad }).map_err(|_| "encryption failed".to_string())?;
    Ok(EncryptedSeed {
        kdf: "argon2id".into(),
        m_cost_kib: KDF_M_COST_KIB,
        t_cost: KDF_T_COST,
        p_cost: 1,
        salt: hex::encode(salt),
        cipher: "xchacha20poly1305".into(),
        nonce: hex::encode(nonce),
        ciphertext: hex::encode(ciphertext),
    })
}

pub fn decrypt_secret(e: &EncryptedSeed, aad: &[u8], password: &str) -> Result<[u8; 32], String> {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    if e.kdf != "argon2id" || e.cipher != "xchacha20poly1305" {
        return Err(format!("unsupported key encryption {}/{}", e.kdf, e.cipher));
    }
    // Bound what a crafted file can make us spend: at most 1 GiB and 16 passes.
    if e.m_cost_kib > 1024 * 1024 || e.t_cost > 16 || e.p_cost > 16 {
        return Err("key file asks for an unreasonable key-derivation cost".into());
    }
    let unhex = |h: &str| hex::decode(h).map_err(|_| "corrupt encrypted key file".to_string());
    let (salt, nonce, ct) = (unhex(&e.salt)?, unhex(&e.nonce)?, unhex(&e.ciphertext)?);
    let nonce: [u8; 24] = nonce.try_into().map_err(|_| "corrupt encrypted key file")?;
    let key = derive_key(password, &salt, e.m_cost_kib, e.t_cost, e.p_cost)?;
    let cipher = chacha20poly1305::XChaCha20Poly1305::new(&key.into());
    let plain = cipher.decrypt(&nonce.into(), Payload { msg: &ct, aad }).map_err(|_| "wrong key password, or the key file was modified".to_string())?;
    plain.try_into().map_err(|_| "corrupt encrypted key file".to_string())
}

/// A key file: exactly one of `seed` (plaintext) or `encrypted_seed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_seed: Option<EncryptedSeed>,
    pub public_key: PublicKey,
    pub address: String,
}

impl KeyFile {
    pub fn plaintext(k: &Keypair) -> KeyFile {
        KeyFile { seed: Some(hex::encode(k.seed())), encrypted_seed: None, public_key: k.public().clone(), address: k.address().to_hex() }
    }

    pub fn encrypted(k: &Keypair, password: &str) -> Result<KeyFile, String> {
        Ok(KeyFile {
            seed: None,
            encrypted_seed: Some(encrypt_secret(&k.seed(), &k.public().0, password)?),
            public_key: k.public().clone(),
            address: k.address().to_hex(),
        })
    }

    /// The key pair, decrypting with `password` if the file is encrypted.
    pub fn unlock(&self, password: Option<&str>) -> Result<Keypair, String> {
        let seed: [u8; 32] = match (&self.seed, &self.encrypted_seed) {
            (Some(hexseed), None) => hex::decode(hexseed).ok().and_then(|b| b.try_into().ok()).ok_or("key seed must be 32 hex bytes")?,
            (None, Some(e)) => {
                let password = password.ok_or("key file is encrypted: a password is needed")?;
                decrypt_secret(e, &self.public_key.0, password)?
            }
            _ => return Err("key file must contain exactly one of `seed` or `encrypted_seed`".into()),
        };
        let kp = Keypair::from_seed(seed);
        if kp.public() != &self.public_key {
            return Err("key file public key does not match its seed".into());
        }
        Ok(kp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reparse(kf: &KeyFile) -> KeyFile {
        serde_json::from_str(&serde_json::to_string(kf).unwrap()).unwrap()
    }

    #[test]
    fn encrypted_key_round_trip_and_failures() {
        let k = Keypair::from_seed([5; 32]);
        let kf = KeyFile::encrypted(&k, "correct horse battery").unwrap();
        assert!(kf.seed.is_none(), "no plaintext seed in an encrypted file");
        assert_eq!(reparse(&kf).unlock(Some("correct horse battery")).unwrap().public(), k.public());
        assert!(kf.unlock(Some("wrong password!!")).unwrap_err().contains("wrong key password"));
        assert!(kf.unlock(None).unwrap_err().contains("encrypted"));

        let mut moved = reparse(&kf);
        moved.public_key = Keypair::from_seed([6; 32]).public().clone();
        assert!(moved.unlock(Some("correct horse battery")).is_err(), "ciphertext bound to its public key");

        let mut costly = reparse(&kf);
        costly.encrypted_seed.as_mut().unwrap().m_cost_kib = 64 * 1024 * 1024;
        assert!(costly.unlock(Some("correct horse battery")).unwrap_err().contains("unreasonable"));

        assert!(KeyFile::encrypted(&k, "short").is_err(), "minimum password length");
        assert_eq!(KeyFile::plaintext(&k).unlock(None).unwrap().public(), k.public());
    }
}
