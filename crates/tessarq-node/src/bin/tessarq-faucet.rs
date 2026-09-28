//! `tessarq-faucet`: hands out testnet TSRQ over HTTP.
//!
//! Serves a small web page and `POST /claim {"address": ".."}`, which sends a fixed transfer from
//! the faucet key through one RPC node. Each address and each client IP may claim once per
//! cooldown, with an hourly cap on top, and the claim record survives restarts. Claims are handled
//! one at a time, so the faucet's nonces never collide; if the node refuses a transfer (for
//! example after a pending one was dropped) the faucet re-reads its nonce from the chain and
//! retries once.
//!
//! Run it behind a TLS reverse proxy (Caddy) with `trust_forwarded_for`, so the per-IP limit sees
//! the real client address rather than the proxy's.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tessarq_core::crypto::{Address, Hash32, Keypair};
use tessarq_core::economics::UNIT;
use tessarq_core::state::Account;
use tessarq_core::types::{SignedTx, Transaction, TxPayload};
use tessarq_node::config::{password_from_env, read_password_file, KeyFile};
use tessarq_node::node::now_ms;
use tokio::sync::Mutex;
use tracing::{error, info, warn};

#[derive(Parser)]
#[command(name = "tessarq-faucet", version, about = "Tessarq testnet faucet: sends a fixed amount of TSRQ per address and IP per cooldown")]
struct Cli {
    #[arg(long)]
    config: PathBuf,
}

/// Faucet configuration. Relative paths resolve against the config file's directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct FaucetConfig {
    key_file: PathBuf,
    /// Password for an encrypted key. Otherwise `TESSARQ_KEY_PASSWORD_FILE` or
    /// `TESSARQ_KEY_PASSWORD` is used.
    #[serde(default)]
    key_password_file: Option<PathBuf>,
    #[serde(default = "default_rpc")]
    rpc: String,
    /// Refuse an RPC server for any other chain.
    #[serde(default)]
    genesis_hash: Option<Hash32>,
    #[serde(default = "default_listen")]
    listen: String,
    /// Base units per claim (1 TSRQ = 10^9).
    #[serde(default = "default_amount")]
    amount: u64,
    /// Fee floor in base units; raised to the chain's size-based minimum when that's higher.
    #[serde(default = "default_fee")]
    fee: u64,
    /// How long an address or IP waits between claims.
    #[serde(default = "default_cooldown_secs")]
    cooldown_secs: u64,
    /// Claims across all clients per rolling hour: caps what a botnet can drain.
    #[serde(default = "default_max_claims_per_hour")]
    max_claims_per_hour: usize,
    /// Claim record (addresses and IPs with their last claim time).
    state_file: PathBuf,
    /// Take the client IP from the last `X-Forwarded-For` entry. Only behind a proxy that sets it.
    #[serde(default)]
    trust_forwarded_for: bool,
}

fn default_rpc() -> String {
    "http://127.0.0.1:8650".into()
}
fn default_listen() -> String {
    "127.0.0.1:8651".into()
}
fn default_amount() -> u64 {
    100 * UNIT
}
fn default_fee() -> u64 {
    10
}
fn default_cooldown_secs() -> u64 {
    24 * 60 * 60
}
fn default_max_claims_per_hour() -> usize {
    120
}

impl FaucetConfig {
    fn load(path: &Path) -> Result<(FaucetConfig, PathBuf), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cfg: FaucetConfig = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if cfg.amount == 0 || cfg.max_claims_per_hour == 0 {
            return Err("config: `amount` and `max_claims_per_hour` must be positive".into());
        }
        Ok((cfg, path.parent().unwrap_or(Path::new(".")).to_path_buf()))
    }
}

/// Last claim time (ms) per address and per client IP, pruned once the cooldown has passed.
#[derive(Default, Serialize, Deserialize)]
struct Claims {
    addresses: HashMap<Address, u64>,
    ips: HashMap<IpAddr, u64>,
}

impl Claims {
    fn load(path: &Path) -> Result<Claims, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Claims::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Atomic replace, so a crash mid-write never loses the record.
    fn save(&self, path: &Path) -> Result<(), String> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).unwrap()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn prune(&mut self, now: u64, cooldown_ms: u64) {
        self.addresses.retain(|_, t| now.saturating_sub(*t) < cooldown_ms);
        self.ips.retain(|_, t| now.saturating_sub(*t) < cooldown_ms);
    }
}

/// Everything a claim reads and changes, behind one lock so claims run one at a time.
struct Ledger {
    claims: Claims,
    /// Claim times in the last hour.
    recent: VecDeque<u64>,
    /// Next nonce to use, ahead of the chain while our own transfers are pending.
    next_nonce: u64,
}

struct Faucet {
    cfg: FaucetConfig,
    state_file: PathBuf,
    key: Keypair,
    chain_id: String,
    /// The genesis flat minimum fee (`min_fee`).
    flat_min_fee: u64,
    http: reqwest::Client,
    ledger: Mutex<Ledger>,
}

type S = State<Arc<Faucet>>;

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(json!({ "error": msg.into() }))).into_response()
}

fn tsrq(base: u64) -> String {
    let frac = base % UNIT;
    if frac == 0 {
        format!("{}", base / UNIT)
    } else {
        format!("{}.{}", base / UNIT, format!("{frac:09}").trim_end_matches('0'))
    }
}

impl Faucet {
    async fn get(&self, path: &str) -> Result<Value, String> {
        let url = format!("{}/{path}", self.cfg.rpc.trim_end_matches('/'));
        let resp = self.http.get(&url).send().await.map_err(|e| format!("{url}: {e}"))?;
        let ok = resp.status().is_success();
        let v: Value = resp.json().await.map_err(|e| format!("{url}: {e}"))?;
        if ok {
            Ok(v)
        } else {
            Err(format!("{url}: {}", v.get("error").unwrap_or(&v)))
        }
    }

    async fn account(&self) -> Result<Account, String> {
        serde_json::from_value(self.get(&format!("account/{}", self.key.address())).await?).map_err(|e| e.to_string())
    }

    /// Sign a transfer at the chain's minimum fee (at least the configured floor).
    async fn sign_transfer(&self, to: Address, nonce: u64) -> Result<SignedTx, String> {
        let version = tessarq_node::client::fee_protocol_version(&self.get("status").await?);
        Ok(Transaction {
            chain_id: self.chain_id.clone(),
            sender_public_key: self.key.public().clone(),
            nonce,
            fee: self.cfg.fee,
            payload: TxPayload::Transfer { to, amount: self.cfg.amount },
        }
        .sign_with_min_fee(&self.key, self.flat_min_fee, version))
    }

    /// Submit a transfer; `Err` carries the node's refusal.
    async fn transfer(&self, to: Address, nonce: u64) -> Result<Value, String> {
        let tx = self.sign_transfer(to, nonce).await?;
        let url = format!("{}/tx", self.cfg.rpc.trim_end_matches('/'));
        let resp = self.http.post(&url).json(&tx).send().await.map_err(|e| format!("{url}: {e}"))?;
        let ok = resp.status().is_success();
        let v: Value = resp.json().await.map_err(|e| format!("{url}: {e}"))?;
        if ok {
            Ok(v)
        } else {
            Err(v.get("error").and_then(Value::as_str).map_or_else(|| v.to_string(), str::to_string))
        }
    }

    fn client_ip(&self, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
        if self.cfg.trust_forwarded_for {
            let last = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).last();
            if let Some(ip) = last.and_then(|s| s.trim().parse().ok()) {
                return ip;
            }
        }
        peer.ip()
    }
}

#[derive(Deserialize)]
struct ClaimRequest {
    address: String,
}

async fn claim(State(f): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(req): Json<ClaimRequest>) -> Response {
    let to = match Hash32::from_hex(req.address.trim()) {
        Ok(a) => a,
        Err(_) => return err(StatusCode::BAD_REQUEST, "address must be 64 hex characters (the output of `tessarq keygen`)"),
    };
    if to == f.key.address() {
        return err(StatusCode::BAD_REQUEST, "that is the faucet's own address");
    }
    let ip = f.client_ip(peer, &headers);
    let cooldown_ms = f.cfg.cooldown_secs * 1000;

    let mut ledger = f.ledger.lock().await;
    let now = now_ms();
    let wait = |last: Option<&u64>| last.map_or(0, |t| (t + cooldown_ms).saturating_sub(now));
    let retry_ms = wait(ledger.claims.addresses.get(&to)).max(wait(ledger.claims.ips.get(&ip)));
    if retry_ms > 0 {
        let secs = retry_ms.div_ceil(1000);
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": format!("already claimed; try again in {}h {}m", secs / 3600, secs % 3600 / 60), "retry_after_secs": secs })),
        )
            .into_response();
    }
    while ledger.recent.front().is_some_and(|t| now.saturating_sub(*t) >= 3_600_000) {
        ledger.recent.pop_front();
    }
    if ledger.recent.len() >= f.cfg.max_claims_per_hour {
        return err(StatusCode::TOO_MANY_REQUESTS, "the faucet is busy; try again in an hour");
    }

    let acct = match f.account().await {
        Ok(a) => a,
        Err(e) => {
            warn!("reading faucet account: {e}");
            return err(StatusCode::BAD_GATEWAY, "the chain is unreachable; try again shortly");
        }
    };
    let fee = match f.sign_transfer(to, acct.nonce).await {
        Ok(t) => t.tx.fee,
        Err(e) => {
            warn!("pricing the transfer: {e}");
            return err(StatusCode::BAD_GATEWAY, "the chain is unreachable; try again shortly");
        }
    };
    if acct.spendable(now) < f.cfg.amount + fee {
        error!(balance = acct.balance, "faucet is empty");
        return err(StatusCode::SERVICE_UNAVAILABLE, "the faucet is empty");
    }
    let nonce = ledger.next_nonce.max(acct.nonce);
    let sent = match f.transfer(to, nonce).await {
        Ok(v) => Ok((v, nonce)),
        // A pending transfer of ours may have been dropped: start again from the chain's nonce.
        Err(e) if nonce != acct.nonce => {
            warn!(nonce, chain_nonce = acct.nonce, "transfer refused ({e}); retrying from the chain nonce");
            f.transfer(to, acct.nonce).await.map(|v| (v, acct.nonce))
        }
        Err(e) => Err(e),
    };
    let (v, used) = match sent {
        Ok(ok) => ok,
        Err(e) => {
            warn!(%to, "transfer refused: {e}");
            return err(StatusCode::BAD_GATEWAY, format!("the node refused the transfer: {e}"));
        }
    };
    ledger.next_nonce = used + 1;
    ledger.recent.push_back(now);
    ledger.claims.addresses.insert(to, now);
    ledger.claims.ips.insert(ip, now);
    ledger.claims.prune(now, cooldown_ms);
    if let Err(e) = ledger.claims.save(&f.state_file) {
        error!("saving claim record: {e}");
    }
    info!(%to, %ip, amount = f.cfg.amount, hash = %v["hash"], "sent");
    Json(json!({ "hash": v["hash"], "to": to, "amount": f.cfg.amount, "amount_tsrq": tsrq(f.cfg.amount) })).into_response()
}

async fn info(State(f): S) -> Response {
    let balance = f.account().await.map(|a| a.balance).ok();
    Json(json!({
        "chain_id": f.chain_id,
        "address": f.key.address(),
        "balance": balance,
        "amount": f.cfg.amount,
        "amount_tsrq": tsrq(f.cfg.amount),
        "cooldown_secs": f.cfg.cooldown_secs,
    }))
    .into_response()
}

async fn page() -> Response {
    let mut r = Html(include_str!("faucet.html")).into_response();
    r.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; connect-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"),
    );
    r
}

async fn start(cli: &Cli) -> Result<(Arc<Faucet>, String), String> {
    let (cfg, base) = FaucetConfig::load(&cli.config)?;
    let key_path = base.join(&cfg.key_file);
    let kf = KeyFile::read(&key_path)?;
    let password = match &cfg.key_password_file {
        Some(p) => Some(read_password_file(&base.join(p))?),
        None => password_from_env()?,
    };
    let key = kf.unlock(password.as_deref()).map_err(|e| format!("{}: {e}", key_path.display()))?;
    if kf.seed.is_some() {
        warn!("faucet key {} is stored in plaintext; encrypt it with `tessarq key-encrypt`", key_path.display());
    }
    let state_file = base.join(&cfg.state_file);
    let mut claims = Claims::load(&state_file)?;
    claims.prune(now_ms(), cfg.cooldown_secs * 1000);
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().map_err(|e| e.to_string())?;
    let listen = cfg.listen.clone();
    let mut f = Faucet {
        cfg,
        state_file,
        key,
        chain_id: String::new(),
        flat_min_fee: 0,
        http,
        ledger: Mutex::new(Ledger { claims, recent: VecDeque::new(), next_nonce: 0 }),
    };
    let status = f.get("status").await?;
    if let Some(want) = f.cfg.genesis_hash {
        let got = status["genesis_hash"].as_str().unwrap_or_default();
        if got != want.to_string() {
            return Err(format!("RPC serves genesis {got}, but the config pins {want}"));
        }
    }
    f.chain_id = status["chain_id"].as_str().ok_or("RPC status has no chain_id")?.to_string();
    f.flat_min_fee = f.get("genesis").await?["params"]["min_fee"].as_u64().ok_or("RPC genesis has no params.min_fee")?;
    let acct = f.account().await?;
    info!(faucet = %f.key.address(), chain = %f.chain_id, balance = %tsrq(acct.balance), per_claim = %tsrq(f.cfg.amount), "faucet started");
    Ok((Arc::new(f), listen))
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let (faucet, listen) = match start(&cli).await {
        Ok(v) => v,
        Err(e) => {
            error!("{e}");
            std::process::exit(1);
        }
    };
    let app = Router::new().route("/", get(page)).route("/info", get(info)).route("/claim", post(claim)).with_state(faucet);
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(l) => l,
        Err(e) => {
            error!("bind {listen}: {e}");
            std::process::exit(1);
        }
    };
    info!(%listen, "faucet listening");
    if let Err(e) = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await {
        error!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_tsrq() {
        assert_eq!(tsrq(100 * UNIT), "100");
        assert_eq!(tsrq(UNIT / 2), "0.5");
        assert_eq!(tsrq(1), "0.000000001");
    }

    #[test]
    fn prune_forgets_expired_claims() {
        let mut c = Claims::default();
        c.addresses.insert(Hash32([1; 32]), 1_000);
        c.ips.insert("10.0.0.1".parse().unwrap(), 5_000);
        c.prune(6_000, 2_000);
        assert!(c.addresses.is_empty() && c.ips.len() == 1);
    }
}
