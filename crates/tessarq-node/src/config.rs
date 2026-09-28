use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tessarq_core::consensus::Timeouts;
use tessarq_core::crypto::{random_bytes, Address, Keypair, PublicKey};
use tessarq_core::genesis::Genesis;

use crate::handshake::PeerPolicy;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimeoutConfig {
    pub propose_ms: u64,
    pub prevote_ms: u64,
    pub precommit_ms: u64,
    pub round_delta_ms: u64,
    pub commit_ms: u64,
}

impl Default for TimeoutConfig {
    fn default() -> Self {
        let t = Timeouts::default();
        TimeoutConfig {
            propose_ms: t.propose_ms,
            prevote_ms: t.prevote_ms,
            precommit_ms: t.precommit_ms,
            round_delta_ms: t.round_delta_ms,
            commit_ms: t.commit_ms,
        }
    }
}

impl From<&TimeoutConfig> for Timeouts {
    fn from(c: &TimeoutConfig) -> Self {
        Timeouts { propose_ms: c.propose_ms, prevote_ms: c.prevote_ms, precommit_ms: c.precommit_ms, round_delta_ms: c.round_delta_ms, commit_ms: c.commit_ms }
    }
}

/// Node configuration. Relative paths resolve against the config file's directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeConfig {
    pub name: String,
    /// Validator key. Omit to run a non-voting full node.
    pub key_file: Option<PathBuf>,
    pub genesis_file: PathBuf,
    pub data_dir: PathBuf,
    pub p2p_listen: String,
    pub rpc_listen: String,
    /// `host:port`, or `node_id@host:port` to require that the peer proves that identity.
    pub peers: Vec<String>,
    #[serde(default)]
    pub timeouts: TimeoutConfig,
    /// Who may connect: `validators_only` (default) or `open`.
    #[serde(default)]
    pub peer_policy: PeerPolicy,
    /// Non-validator identities admitted under `validators_only` (e.g. your RPC full nodes).
    #[serde(default)]
    pub trusted_peers: Vec<Address>,
    /// File holding the password for an encrypted `key_file` (keep it readable only by the node's
    /// service user).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_password_file: Option<PathBuf>,
    /// Write a state snapshot every this many blocks, so a restart re-executes only the blocks
    /// after it. 0 disables snapshots (every restart replays the whole log).
    #[serde(default = "default_snapshot_interval")]
    pub snapshot_interval_blocks: u64,
    /// Recent finalised blocks kept in memory; older ones are read from `blocks.log` on demand, so
    /// memory doesn't grow with the chain's age.
    #[serde(default = "default_blocks_in_memory")]
    pub blocks_in_memory: usize,
}

pub const DEFAULT_BLOCKS_IN_MEMORY: usize = 1000;

fn default_blocks_in_memory() -> usize {
    DEFAULT_BLOCKS_IN_MEMORY
}

pub const DEFAULT_SNAPSHOT_INTERVAL: u64 = 1000;

fn default_snapshot_interval() -> u64 {
    DEFAULT_SNAPSHOT_INTERVAL
}

impl NodeConfig {
    pub fn load(path: &Path) -> Result<(NodeConfig, PathBuf), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cfg: NodeConfig = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        Ok((cfg, base))
    }
}

/// Argon2id + XChaCha20-Poly1305 protection of a key seed. The public key is the associated data,
/// so a ciphertext can't be moved to a different key file.
#[derive(Clone, Debug, Serialize, Deserialize)]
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

/// Argon2id cost: 64 MiB, 3 passes (OWASP-recommended range).
const KDF_M_COST_KIB: u32 = 64 * 1024;
const KDF_T_COST: u32 = 3;

/// Password source for encrypted key files outside the node (CLI): a file named by
/// `TESSARQ_KEY_PASSWORD_FILE`, else `TESSARQ_KEY_PASSWORD`.
pub fn password_from_env() -> Result<Option<String>, String> {
    if let Ok(p) = std::env::var("TESSARQ_KEY_PASSWORD_FILE") {
        return read_password_file(Path::new(&p)).map(Some);
    }
    Ok(std::env::var("TESSARQ_KEY_PASSWORD").ok())
}

pub fn read_password_file(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("password file {}: {e}", path.display()))?;
    Ok(text.trim_end_matches(['\r', '\n']).to_string())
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
    if password.len() < 12 {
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
    let unhex = |h: &str| hex::decode(h).map_err(|_| "corrupt encrypted key file".to_string());
    let (salt, nonce, ct) = (unhex(&e.salt)?, unhex(&e.nonce)?, unhex(&e.ciphertext)?);
    let nonce: [u8; 24] = nonce.try_into().map_err(|_| "corrupt encrypted key file")?;
    let key = derive_key(password, &salt, e.m_cost_kib, e.t_cost, e.p_cost)?;
    let cipher = chacha20poly1305::XChaCha20Poly1305::new(&key.into());
    let plain = cipher.decrypt(&nonce.into(), Payload { msg: &ct, aad }).map_err(|_| "wrong key password, or the key file was modified".to_string())?;
    plain.try_into().map_err(|_| "corrupt encrypted key file".to_string())
}

/// Write a file holding a secret: owner-only on Unix.
pub fn write_secret_file(path: &Path, contents: &str) -> Result<(), String> {
    std::fs::write(path, contents).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// On-disk key file. Either `seed` (plaintext, for local testnets only) or `encrypted_seed`.
#[derive(Serialize, Deserialize)]
pub struct KeyFile {
    /// 32-byte ML-DSA-65 seed in plaintext. This is the secret: prefer `encrypted_seed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_seed: Option<EncryptedSeed>,
    pub public_key: PublicKey,
    pub address: String,
}

impl KeyFile {
    pub fn from_keypair(k: &Keypair) -> KeyFile {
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

    pub fn read(path: &Path) -> Result<KeyFile, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The key pair, decrypting with `password` if the file is encrypted.
    pub fn unlock(&self, password: Option<&str>) -> Result<Keypair, String> {
        let seed: [u8; 32] = match (&self.seed, &self.encrypted_seed) {
            (Some(hexseed), None) => hex::decode(hexseed).ok().and_then(|b| b.try_into().ok()).ok_or("key seed must be 32 hex bytes")?,
            (None, Some(e)) => {
                let password = password.ok_or("key file is encrypted: set key_password_file (node) or TESSARQ_KEY_PASSWORD_FILE (CLI)")?;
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

    /// Load for the CLI: encrypted files take their password from the environment.
    pub fn load(path: &Path) -> Result<Keypair, String> {
        let kf = KeyFile::read(path)?;
        let password = if kf.encrypted_seed.is_some() { password_from_env()? } else { None };
        kf.unlock(password.as_deref()).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Plaintext key file: local testnets and development only.
    pub fn save(k: &Keypair, path: &Path) -> Result<(), String> {
        KeyFile::from_keypair(k).write(path)
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        write_secret_file(path, &serde_json::to_string_pretty(self).unwrap())
    }
}

pub fn load_genesis(path: &Path) -> Result<Genesis, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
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

        let mut tampered = reparse(&kf);
        let e = tampered.encrypted_seed.as_mut().unwrap();
        let mut ct = hex::decode(&e.ciphertext).unwrap();
        ct[0] ^= 1;
        e.ciphertext = hex::encode(ct);
        assert!(tampered.unlock(Some("correct horse battery")).is_err(), "modified ciphertext");

        let mut moved = reparse(&kf);
        moved.public_key = Keypair::from_seed([6; 32]).public().clone();
        assert!(moved.unlock(Some("correct horse battery")).is_err(), "ciphertext bound to its public key");

        assert!(KeyFile::encrypted(&k, "short").is_err(), "minimum password length");
        assert_eq!(KeyFile::from_keypair(&k).unlock(None).unwrap().public(), k.public(), "legacy plaintext files still load");
    }
}
