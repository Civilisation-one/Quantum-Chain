use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tessarq_core::consensus::Timeouts;
use tessarq_core::crypto::{Address, Keypair, PublicKey};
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
}

impl NodeConfig {
    pub fn load(path: &Path) -> Result<(NodeConfig, PathBuf), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cfg: NodeConfig = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        Ok((cfg, base))
    }
}

#[derive(Serialize, Deserialize)]
pub struct KeyFile {
    /// 32-byte ML-DSA-65 seed. This is the secret: protect this file.
    pub seed: String,
    pub public_key: PublicKey,
    pub address: String,
}

impl KeyFile {
    pub fn from_keypair(k: &Keypair) -> KeyFile {
        KeyFile { seed: hex::encode(k.seed()), public_key: k.public().clone(), address: k.address().to_hex() }
    }

    pub fn load(path: &Path) -> Result<Keypair, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let kf: KeyFile = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let seed: [u8; 32] = hex::decode(&kf.seed).ok().and_then(|b| b.try_into().ok()).ok_or("key seed must be 32 hex bytes")?;
        let kp = Keypair::from_seed(seed);
        if kp.public() != &kf.public_key {
            return Err("key file public key does not match its seed".into());
        }
        Ok(kp)
    }

    pub fn save(k: &Keypair, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(&KeyFile::from_keypair(k)).unwrap();
        std::fs::write(path, json).map_err(|e| format!("{}: {e}", path.display()))
    }
}

pub fn load_genesis(path: &Path) -> Result<Genesis, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}
