//! `tessarq-agent`: the DePIN node agent (Developer 8 task 8.05, launch track T6).
//!
//! Runs on the device and keeps its node's lease alive with node-signed heartbeats. Only the node
//! key lives on the device: the node's own account pays the heartbeat fees (the operator funds it
//! with a transfer), so the operator key, which controls enrolment and revocation, stays off the
//! hardware. The sequence and nonce always come from finalised chain state, so the agent can be
//! restarted or crash at any point and resume with the same identity.
//!
//! Exit status: 0 after `--once`; 1 on a configuration or key error; 4 when the node has been
//! revoked (final: the node needs a new key and a new enrolment, so supervisors must not restart).

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tessarq_core::crypto::{Hash32, Keypair};
use tessarq_core::state::{Account, NodeStatus, NodeView};
use tessarq_core::types::{HeartbeatPayload, NodeHealth, Transaction, TxPayload};
use tessarq_node::config::{password_from_env, read_password_file, KeyFile};
use tessarq_node::node::now_ms;
use tracing::{error, info, warn};

/// Exit status when the node is revoked.
const EXIT_REVOKED: i32 = 4;
/// How long to wait for a submitted heartbeat to be finalised.
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(30);
/// Retry delay after a failed heartbeat (well inside any sensible lease).
const RETRY_AFTER: Duration = Duration::from_secs(10);

#[derive(Parser)]
#[command(name = "tessarq-agent", version, about = "Tessarq DePIN node agent: keeps a node's lease alive with signed heartbeats")]
struct Cli {
    #[arg(long)]
    config: PathBuf,
    /// Send one heartbeat, wait for it to be finalised, and exit.
    #[arg(long)]
    once: bool,
}

/// Agent configuration. Relative paths resolve against the config file's directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct AgentConfig {
    /// The node key (never the operator key).
    node_key_file: PathBuf,
    /// Password for an encrypted node key. Otherwise `TESSARQ_KEY_PASSWORD_FILE` or
    /// `TESSARQ_KEY_PASSWORD` is used.
    #[serde(default)]
    key_password_file: Option<PathBuf>,
    /// RPC endpoints, tried in order until one answers.
    rpc: Vec<String>,
    /// Refuse RPC servers for any other chain.
    #[serde(default)]
    genesis_hash: Option<Hash32>,
    /// Lease requested with each heartbeat.
    #[serde(default = "default_lease_ms")]
    lease_ms: u64,
    /// Renew this often; keep it well inside the lease so one lost heartbeat doesn't take the node
    /// offline (default: every 3 minutes with a 10-minute lease).
    #[serde(default = "default_renew_every_ms")]
    renew_every_ms: u64,
    /// Fee floor in base units; raised to the chain's size-based minimum when that's higher.
    #[serde(default = "default_fee")]
    fee: u64,
    /// If this file exists, heartbeats report `degraded` instead of `healthy` (a hook for the
    /// device's own health checks).
    #[serde(default)]
    degraded_flag_file: Option<PathBuf>,
}

fn default_lease_ms() -> u64 {
    10 * 60 * 1000
}
fn default_renew_every_ms() -> u64 {
    3 * 60 * 1000
}
fn default_fee() -> u64 {
    10
}

impl AgentConfig {
    fn load(path: &Path) -> Result<(AgentConfig, PathBuf), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cfg: AgentConfig = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if cfg.rpc.is_empty() {
            return Err("config: `rpc` needs at least one endpoint".into());
        }
        if cfg.renew_every_ms == 0 || cfg.renew_every_ms >= cfg.lease_ms {
            return Err("config: `renew_every_ms` must be positive and shorter than `lease_ms`".into());
        }
        if cfg.renew_every_ms > cfg.lease_ms / 2 {
            warn!("renew_every_ms is more than half the lease: one lost heartbeat will take the node offline");
        }
        Ok((cfg, path.parent().unwrap_or(Path::new(".")).to_path_buf()))
    }
}

/// Why a heartbeat attempt stopped.
enum Stop {
    /// Revocation is final.
    Revoked,
    /// Anything else: retry soon.
    Retry(String),
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Stop::Retry(e)
    }
}

struct Agent {
    cfg: AgentConfig,
    base: PathBuf,
    key: Keypair,
    chain_id: String,
    /// The genesis flat minimum fee (`min_fee`).
    flat_min_fee: u64,
    http: reqwest::Client,
    /// Index of the endpoint that last answered.
    current: usize,
}

impl Agent {
    async fn get(&mut self, path: &str) -> Result<Value, String> {
        self.request(|http, base| http.get(format!("{base}/{path}"))).await
    }

    /// Try each endpoint, starting with the one that last worked. An HTTP error status is an
    /// answer (returned as `Err` with the server's message), not a reason to fail over.
    async fn request(&mut self, build: impl Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder) -> Result<Value, String> {
        let n = self.cfg.rpc.len();
        let mut last = String::new();
        for i in 0..n {
            let idx = (self.current + i) % n;
            let base = self.cfg.rpc[idx].trim_end_matches('/').to_string();
            match build(&self.http, &base).timeout(Duration::from_secs(10)).send().await {
                Ok(resp) => {
                    self.current = idx;
                    let ok = resp.status().is_success();
                    let status = resp.status();
                    let v: Value = resp.json().await.map_err(|e| format!("{base}: {e}"))?;
                    return if ok { Ok(v) } else { Err(format!("{base}: HTTP {status}: {}", v.get("error").unwrap_or(&v))) };
                }
                Err(e) => last = format!("{base}: {e}"),
            }
        }
        Err(format!("no RPC endpoint answered (last: {last})"))
    }

    async fn view(&mut self) -> Result<NodeView, Stop> {
        let v =
            self.get(&format!("node/{}", self.key.address())).await.map_err(|e| Stop::Retry(format!("node not found or RPC error ({e}); is it enrolled?")))?;
        let view: NodeView = serde_json::from_value(v).map_err(|e| e.to_string())?;
        if view.status == NodeStatus::Revoked {
            return Err(Stop::Revoked);
        }
        Ok(view)
    }

    fn health(&self) -> NodeHealth {
        match &self.cfg.degraded_flag_file {
            Some(f) if self.base.join(f).exists() => NodeHealth::Degraded,
            _ => NodeHealth::Healthy,
        }
    }

    /// One heartbeat, submitted and confirmed as finalised. Returns the new lease expiry.
    async fn beat(&mut self) -> Result<u64, Stop> {
        let view = self.view().await?;
        let acct: Account = serde_json::from_value(self.get(&format!("account/{}", self.key.address())).await?).map_err(|e| e.to_string())?;
        let version = tessarq_node::client::fee_protocol_version(&self.get("status").await?);
        let sequence = view.heartbeat_sequence + 1;
        let heartbeat = HeartbeatPayload {
            chain_id: self.chain_id.clone(),
            node_id: self.key.address(),
            sequence,
            timestamp_ms: now_ms(),
            lease_duration_ms: self.cfg.lease_ms,
            health: self.health(),
        };
        let node_signature = heartbeat.sign(&self.key);
        let tx = Transaction {
            chain_id: self.chain_id.clone(),
            sender_public_key: self.key.public().clone(),
            nonce: acct.nonce,
            fee: self.cfg.fee,
            payload: TxPayload::Heartbeat { heartbeat, node_signature },
        }
        .sign_with_min_fee(&self.key, self.flat_min_fee, version);
        if acct.balance < tx.tx.fee {
            return Err(Stop::Retry(format!(
                "node account {} holds {} but a heartbeat costs {}: the operator must fund it with a transfer",
                self.key.address(),
                acct.balance,
                tx.tx.fee
            )));
        }
        self.request(|http, base| http.post(format!("{base}/tx")).json(&tx)).await.map_err(|e| format!("heartbeat {sequence} refused: {e}"))?;

        let deadline = tokio::time::Instant::now() + CONFIRM_TIMEOUT;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let v = self.view().await?;
            if v.heartbeat_sequence >= sequence {
                return Ok(v.lease_expires_at_ms.unwrap_or(0));
            }
            if tokio::time::Instant::now() > deadline {
                return Err(Stop::Retry(format!("heartbeat {sequence} not finalised within {}s", CONFIRM_TIMEOUT.as_secs())));
            }
        }
    }
}

async fn start(cli: &Cli) -> Result<Agent, String> {
    let (cfg, base) = AgentConfig::load(&cli.config)?;
    let key_path = base.join(&cfg.node_key_file);
    let kf = KeyFile::read(&key_path)?;
    let password = match &cfg.key_password_file {
        Some(p) => Some(read_password_file(&base.join(p))?),
        None => password_from_env()?,
    };
    let key = kf.unlock(password.as_deref()).map_err(|e| format!("{}: {e}", key_path.display()))?;
    if kf.seed.is_some() {
        warn!("node key {} is stored in plaintext; encrypt it with `tessarq key-encrypt`", key_path.display());
    }
    let mut agent = Agent { cfg, base, key, chain_id: String::new(), flat_min_fee: 0, http: reqwest::Client::new(), current: 0 };
    let status = agent.get("status").await?;
    if let Some(want) = agent.cfg.genesis_hash {
        let got = status["genesis_hash"].as_str().unwrap_or_default();
        if got != want.to_string() {
            return Err(format!("RPC serves genesis {got}, but the config pins {want}"));
        }
    }
    agent.chain_id = status["chain_id"].as_str().ok_or("RPC status has no chain_id")?.to_string();
    agent.flat_min_fee = agent.get("genesis").await?["params"]["min_fee"].as_u64().ok_or("RPC genesis has no params.min_fee")?;
    info!(node = %agent.key.address(), chain = %agent.chain_id, lease_ms = agent.cfg.lease_ms, renew_every_ms = agent.cfg.renew_every_ms, "agent started");
    Ok(agent)
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let mut agent = match start(&cli).await {
        Ok(a) => a,
        Err(e) => {
            error!("{e}");
            std::process::exit(1);
        }
    };
    loop {
        let wait = match agent.beat().await {
            Ok(expires) => {
                info!(lease_expires_at_ms = expires, "lease renewed");
                if cli.once {
                    return;
                }
                Duration::from_millis(agent.cfg.renew_every_ms)
            }
            Err(Stop::Revoked) => {
                error!(node = %agent.key.address(), "node is revoked; revocation is final (re-enrol with a new node key)");
                std::process::exit(EXIT_REVOKED);
            }
            Err(Stop::Retry(e)) => {
                warn!("{e}; retrying");
                RETRY_AFTER.min(Duration::from_millis(agent.cfg.renew_every_ms))
            }
        };
        tokio::time::sleep(wait).await;
    }
}
