//! JSON RPC over HTTP.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use civ1_core::crypto::Hash32;
use civ1_core::types::SignedTx;
use serde_json::{json, Value};
use tokio::sync::oneshot;

use crate::node::{Event, Shared};

type S = State<Arc<Shared>>;

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(json!({ "error": msg.into() }))).into_response()
}

#[allow(clippy::result_large_err)]
fn hash_arg(s: &str) -> Result<Hash32, Response> {
    Hash32::from_hex(s).map_err(|e| err(StatusCode::BAD_REQUEST, e))
}

fn found<T: serde::Serialize>(v: Option<T>) -> Response {
    match v {
        Some(v) => Json(v).into_response(),
        None => err(StatusCode::NOT_FOUND, "not found"),
    }
}

async fn status(State(s): S) -> Json<Value> {
    let c = s.chain.read().unwrap();
    Json(json!({
        "chain_id": c.state.chain_id,
        "genesis_hash": c.genesis.hash(),
        "height": c.height(),
        "last_block_hash": c.state.last_block_hash,
        "last_time_ms": c.state.last_time_ms,
        "state_root": c.state.state_root(),
        "validator": s.validator,
        "peers": s.peers.load(Ordering::Relaxed),
        "mempool": c.mempool_len(),
        "total_supply": c.state.total_supply,
        "supply_floor": c.state.params.economics.supply_floor,
        "rewards_pool": c.state.account(&civ1_core::economics::rewards_pool()).balance,
        "insurance_fund": c.state.account(&civ1_core::economics::insurance_fund()).balance,
        "burned": c.state.burned,
        // Keyless accounts that only protocol rules move: send pool USDC to the liquidity bucket
        // before validators seed a pool from it.
        "protocol_accounts": {
            "rewards_pool": civ1_core::economics::rewards_pool(),
            "insurance_fund": civ1_core::economics::insurance_fund(),
            "liquidity_bucket": civ1_core::economics::liquidity_bridge(),
            "exchange_vault": civ1_core::exchange::vault(),
        },
        "protocol_version": c.state.protocol_version,
        "supported_protocol_version": c.max_protocol_version,
        "scheduled_upgrade": c.state.scheduled_upgrade,
        "upgrade_signals": c.state.upgrade_signals.len(),
        "nodes": c.state.nodes.len(),
        "contributions": c.state.contributions.len(),
        "approved_sensors": c.state.sensor_approvals.len(),
        "ligi_records": c.state.ligi_telemetry.len(),
        "bigi_records": c.state.bigi_telemetry.len(),
        "m13_hybrids": c.state.m13_hybrids.len(),
        "knowledge_records": c.state.knowledge_records.len(),
        "isolated_nodes": c.state.isolated_nodes.values().filter(|r| r.active).count(),
        "consensus": *s.consensus.lock().unwrap(),
        "propagation": {
            "compact_bytes_sent": s.propagation.compact_bytes_sent.load(Ordering::Relaxed),
            "full_bytes_equivalent": s.propagation.full_bytes_equivalent.load(Ordering::Relaxed),
            "rebuilt_locally": s.propagation.rebuilt_locally.load(Ordering::Relaxed),
            "rebuilt_after_fetch": s.propagation.rebuilt_after_fetch.load(Ordering::Relaxed),
            "txs_fetched": s.propagation.txs_fetched.load(Ordering::Relaxed),
        },
    }))
}

async fn block(State(s): S, Path(h): Path<u64>) -> Response {
    found(s.block(h))
}

async fn account(State(s): S, Path(a): Path<String>) -> Response {
    match hash_arg(&a) {
        Ok(a) => Json(s.chain.read().unwrap().state.account(&a)).into_response(),
        Err(e) => e,
    }
}

/// The node's public audit projection: status evaluated at the last finalised block, receipts,
/// no operator account or public key (see `NodeView`).
async fn node(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => {
            let c = s.chain.read().unwrap();
            found(c.state.nodes.get(&id).map(|n| n.public_view(c.height(), c.state.last_time_ms)))
        }
        Err(e) => e,
    }
}

/// Light-client proof of the full node record against the latest finalised header.
async fn node_proof(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().node_proof(&id)),
        Err(e) => e,
    }
}

async fn contribution(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.contributions.get(&id).cloned()),
        Err(e) => e,
    }
}

async fn receipt(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().receipt_proof(&id)),
        Err(e) => e,
    }
}

async fn experiment(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.experiments.get(&id).cloned()),
        Err(e) => e,
    }
}

async fn entity(State(s): S, Path(addr): Path<String>) -> Response {
    match hash_arg(&addr) {
        Ok(addr) => found(s.chain.read().unwrap().state.entities.get(&addr).cloned()),
        Err(e) => e,
    }
}

async fn sensor_approval(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.sensor_approvals.get(&id).cloned()),
        Err(e) => e,
    }
}

async fn knowledge_record(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.knowledge_records.get(&id).cloned()),
        Err(e) => e,
    }
}

async fn isolated_node(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.isolated_nodes.get(&id).cloned()),
        Err(e) => e,
    }
}

async fn bigi_record(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.bigi_telemetry.get(&id).cloned()),
        Err(e) => e,
    }
}

async fn ligi_record(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.ligi_telemetry.get(&id).cloned()),
        Err(e) => e,
    }
}

/// Lists LIGI record ids (newest heights last) with their physics verdict, so clients can reference
/// a record, e.g. for M13 hybridization.
async fn ligi_list(State(s): S) -> Json<Value> {
    let c = s.chain.read().unwrap();
    let mut rows: Vec<_> = c.state.ligi_telemetry.values().map(|r| (r.height, hex::encode(r.id.0), hex::encode(r.node_id.0), r.physics_valid)).collect();
    rows.sort();
    Json(Value::Array(rows.into_iter().map(|(height, id, node, ok)| json!({ "id": id, "node_id": node, "height": height, "physics_valid": ok })).collect()))
}

async fn m13_hybrid(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.m13_hybrids.get(&id).cloned()),
        Err(e) => e,
    }
}

async fn immune_status(State(s): S) -> Json<Value> {
    let c = s.chain.read().unwrap();
    let active_isolated = c.state.isolated_nodes.values().filter(|r| r.active).count();
    Json(json!({
        "version": crate::immune::IMMUNEOS_VERSION,
        "loki_sync_token": crate::immune::LOKI_SYNC_TOKEN,
        "vfe_target_micro": crate::immune::VFE_TARGET_MICRO,
        "vfe_max_micro": crate::immune::VFE_MAX_MICRO,
        "isolated_nodes": active_isolated,
        "enrolled_nodes": c.state.nodes.len(),
        "approved_sensors": c.state.sensor_approvals.len(),
        "ligi_records": c.state.ligi_telemetry.len(),
        "bigi_records": c.state.bigi_telemetry.len(),
        "m13_hybrids": c.state.m13_hybrids.len(),
        "knowledge_records": c.state.knowledge_records.len(),
    }))
}

/// Bridged assets (protocol v3): every listed asset with its supply, caps and limits.
async fn assets(State(s): S) -> Json<Value> {
    Json(json!(s.chain.read().unwrap().state.assets.values().collect::<Vec<_>>()))
}

async fn asset(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.assets.get(&id).cloned()),
        Err(e) => e,
    }
}

async fn asset_balance(State(s): S, Path((asset, owner)): Path<(String, String)>) -> Response {
    match (hash_arg(&asset), hash_arg(&owner)) {
        (Ok(asset), Ok(owner)) => {
            Json(json!({ "asset": asset, "owner": owner, "amount": s.chain.read().unwrap().state.asset_balance(&owner, &asset) })).into_response()
        }
        (Err(e), _) | (_, Err(e)) => e,
    }
}

/// The bridge committee, threshold and vault.
async fn bridge_committee(State(s): S) -> Response {
    found(s.chain.read().unwrap().state.committee().cloned())
}

/// Exchange pools (protocol v4).
async fn pools(State(s): S) -> Json<Value> {
    Json(json!(s.chain.read().unwrap().state.pools.values().collect::<Vec<_>>()))
}

async fn pool(State(s): S, Path(asset): Path<String>) -> Response {
    match hash_arg(&asset) {
        Ok(a) => found(s.chain.read().unwrap().state.pools.get(&a).cloned()),
        Err(e) => e,
    }
}

async fn lp_position(State(s): S, Path((asset, owner)): Path<(String, String)>) -> Response {
    match (hash_arg(&asset), hash_arg(&owner)) {
        (Ok(asset), Ok(owner)) => {
            Json(json!({ "asset": asset, "owner": owner, "shares": s.chain.read().unwrap().state.lp_shares(&owner, &asset) })).into_response()
        }
        (Err(e), _) | (_, Err(e)) => e,
    }
}

#[derive(serde::Deserialize)]
struct QuoteQuery {
    direction: civ1_core::amm::SwapDirection,
    amount_in: u64,
}

/// What a swap would get if it were the only order in its block. Orders in the same block share
/// one price, so the fill can differ; set `min_out` a little below this.
async fn quote(State(s): S, Path(asset): Path<String>, Query(q): Query<QuoteQuery>) -> Response {
    let asset = match hash_arg(&asset) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let c = s.chain.read().unwrap();
    let Some(p) = c.state.pools.get(&asset) else { return err(StatusCode::NOT_FOUND, "no such pool") };
    match civ1_core::amm::swap_exact_in(p.reserves(), q.direction, q.amount_in, 0) {
        Ok(v) => Json(json!({ "amount_in": v.amount_in, "amount_out": v.amount_out, "fee": v.fee_amount })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

/// FRX (protocol v5): the router and factory identifiers and rules.
async fn frx_info(State(s): S) -> Json<Value> {
    use civ1_core::frx;
    let c = s.chain.read().unwrap();
    Json(json!({
        "active": c.state.protocol_version >= frx::PROTOCOL,
        "protocol_version": frx::PROTOCOL,
        "router": frx::router(),
        "factory": frx::factory(),
        "router_version": frx::ROUTER_VERSION,
        "fee_bps": civ1_core::amm::SWAP_FEE_BPS,
        "timelock_blocks": frx::TIMELOCK_BLOCKS,
        "pools": c.state.frx_pools.len(),
        "countries": c.state.countries.len(),
        "route_legs_waiting": c.state.route_legs.len(),
    }))
}

/// Every pool with its factory record.
async fn frx_pools(State(s): S) -> Json<Value> {
    let c = s.chain.read().unwrap();
    let rows: Vec<Value> = c.state.frx_pools.iter().map(|(a, r)| json!({ "factory": r, "pool": c.state.pools.get(a) })).collect();
    Json(Value::Array(rows))
}

async fn frx_pool(State(s): S, Path(asset): Path<String>) -> Response {
    let asset = match hash_arg(&asset) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let c = s.chain.read().unwrap();
    found(c.state.frx_pools.get(&asset).map(|r| json!({ "factory": r, "pool": c.state.pools.get(&asset) })))
}

#[derive(serde::Deserialize)]
struct TwapQuery {
    window_ms: Option<u64>,
}

/// Time-weighted average prices from the pool's oracle, over at least `window_ms` (default an hour)
/// where the observations reach that far back. Prices are in base units; `*_q64` are exact.
async fn frx_twap(State(s): S, Path(asset): Path<String>, Query(q): Query<TwapQuery>) -> Response {
    let asset = match hash_arg(&asset) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let c = s.chain.read().unwrap();
    let (Some(r), Some(p)) = (c.state.frx_pools.get(&asset), c.state.pools.get(&asset)) else { return err(StatusCode::NOT_FOUND, "no such pool") };
    let window = q.window_ms.unwrap_or(civ1_core::exchange::HOUR_MS);
    match r.twap(p.reserves(), c.state.last_time_ms, window) {
        Some((a, t, used)) => {
            let f = |v: u128| v as f64 / (1u128 << 64) as f64;
            Json(json!({
                "asset_per_civ1": f(a), "civ1_per_asset": f(t),
                "asset_per_civ1_q64": a.to_string(), "civ1_per_asset_q64": t.to_string(),
                "window_ms": used, "as_of_ms": c.state.last_time_ms,
            }))
            .into_response()
        }
        None => err(StatusCode::NOT_FOUND, "no time has passed since the pool was registered"),
    }
}

#[derive(serde::Deserialize)]
struct RouteQuery {
    input: String,
    output: String,
    amount_in: u64,
}

/// What a `RouteSwap` would get at the current reserves, leg by leg (`civ1` or an asset id).
async fn frx_quote(State(s): S, Query(q): Query<RouteQuery>) -> Response {
    let (input, output) = match (q.input.parse(), q.output.parse()) {
        (Ok(i), Ok(o)) => (i, o),
        (Err(e), _) | (_, Err(e)) => return err(StatusCode::BAD_REQUEST, e),
    };
    match s.chain.read().unwrap().state.route_quote(input, output, q.amount_in) {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

/// FRX proposals: open votes and decisions waiting out their timelock.
async fn frx_proposals(State(s): S) -> Json<Value> {
    let c = s.chain.read().unwrap();
    Json(json!({
        "open": c.state.frx_proposals.iter().map(|(id, v)| json!({ "id": id, "votes": v })).collect::<Vec<_>>(),
        "queued": c.state.frx_queue.iter().map(|(id, q)| json!({ "id": id, "queued": q })).collect::<Vec<_>>(),
    }))
}

async fn frx_decision(State(s): S, Path(id): Path<String>) -> Response {
    match hash_arg(&id) {
        Ok(id) => found(s.chain.read().unwrap().state.frx_decided.get(&id).cloned()),
        Err(e) => e,
    }
}

/// The Civilisation.One registry in its own format, with Civ1 accounts for its addresses.
async fn civ1_countries(State(s): S) -> Json<Value> {
    let c = s.chain.read().unwrap();
    let mut rows: Vec<_> = c.state.countries.values().map(|c| c.civ1_record()).collect();
    rows.sort_by(|a, b| a.country_index.cmp(&b.country_index));
    Json(json!({ "schema": "CIV1-COUNTRY-REGISTRY-1.0", "chain_id": c.state.chain_id, "count": rows.len(), "countries": rows }))
}

/// One country by ISO alpha-2 code, with the LP shares its liquidity account holds per pool.
async fn civ1_country(State(s): S, Path(iso): Path<String>) -> Response {
    let c = s.chain.read().unwrap();
    let Some(country) = c.state.country_by_iso(&iso) else { return err(StatusCode::NOT_FOUND, "no such country") };
    let positions: Vec<Value> = c
        .state
        .frx_pools
        .keys()
        .map(|a| (a, c.state.lp_shares(&country.liquidity, a)))
        .filter(|(_, n)| *n > 0)
        .map(|(a, n)| json!({ "asset": a, "shares": n }))
        .collect();
    Json(json!({ "record": country.civ1_record(), "country": country, "positions": positions })).into_response()
}

/// DEX listings in the CIV1-DEX-STANDARD-1.0 fields: one per country and pool it provides to.
async fn civ1_dex(State(s): S) -> Json<Value> {
    let c = s.chain.read().unwrap();
    Json(json!({ "schema": "CIV1-DEX-STANDARD-1.0", "listings": c.state.dex_listings() }))
}

#[derive(serde::Deserialize)]
struct Page {
    from: Option<u64>,
    limit: Option<u64>,
}

/// Withdrawals of an asset in id order, starting at `from` (at most 100): what the bridge
/// committee releases from the vault.
async fn withdrawals(State(s): S, Path(asset): Path<String>, Query(q): Query<Page>) -> Response {
    let asset = match hash_arg(&asset) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let c = s.chain.read().unwrap();
    let from = q.from.unwrap_or(0);
    let rows: Vec<_> = (from..from.saturating_add(q.limit.unwrap_or(100).min(100)))
        .map_while(|id| c.state.withdrawals.get(&civ1_core::bridge::withdrawal_key(&asset, id)).cloned())
        .collect();
    Json(json!(rows)).into_response()
}

/// Whether a vault deposit has been minted (404 until it has).
async fn deposit(State(s): S, Path((asset, id)): Path<(String, u64)>) -> Response {
    let asset = match hash_arg(&asset) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let c = s.chain.read().unwrap();
    let record = c.state.committee().and_then(|b| c.state.deposits.get(&civ1_core::bridge::deposit_key(&b.vault, &asset, id)).cloned());
    found(record)
}

#[derive(serde::Deserialize)]
struct Recent {
    limit: Option<u64>,
}

/// Summaries of the latest finalised blocks, newest first (at most 100).
async fn recent_blocks(State(s): S, Query(q): Query<Recent>) -> Json<Value> {
    let c = s.chain.read().unwrap();
    let top = c.height();
    let n = q.limit.unwrap_or(20).min(100);
    let rows: Vec<Value> = (top.saturating_sub(n) + 1..=top)
        .rev()
        .filter_map(|h| c.block(h))
        .map(|fb| {
            let h = &fb.block.header;
            json!({ "height": h.height, "hash": fb.cert.block_hash, "time_ms": h.time_ms, "txs": fb.block.txs.len(),
                    "proposer": h.proposer, "round": fb.cert.round, "protocol_version": h.protocol_version })
        })
        .collect();
    Json(Value::Array(rows))
}

/// Read-only explorer page. Self-contained (no external resources); data rendered as text only.
async fn explorer() -> Response {
    let mut r = Html(include_str!("explorer.html")).into_response();
    r.headers_mut().insert(
        axum::http::header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static("default-src 'none'; connect-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"),
    );
    r
}

async fn validators(State(s): S) -> Response {
    Json(s.chain.read().unwrap().validator_set().clone()).into_response()
}

async fn genesis(State(s): S) -> Response {
    Json(s.chain.read().unwrap().genesis.clone()).into_response()
}

#[derive(serde::Deserialize)]
struct EnvelopeSubmission {
    envelope: civ1_core::nexus::Envelope,
    tx: SignedTx,
}

async fn submit_envelope(State(s): S, Json(req): Json<EnvelopeSubmission>) -> Response {
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let payload_hash = req.tx.hash();
    if let Err(e) = req.envelope.verify(&payload_hash, now_ms) {
        return err(StatusCode::FORBIDDEN, format!("ConsentGate Null-Policy reject: {e}"));
    }
    submit(State(s), Json(req.tx)).await
}

async fn submit(State(s): S, Json(tx): Json<SignedTx>) -> Response {
    let (reply, rx) = oneshot::channel();
    if s.events.send(Event::SubmitTx { tx, reply }).is_err() {
        return err(StatusCode::SERVICE_UNAVAILABLE, "node shutting down");
    }
    match rx.await {
        Ok(Ok(hash)) => Json(json!({ "hash": hash })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, e),
        Err(_) => err(StatusCode::SERVICE_UNAVAILABLE, "node shutting down"),
    }
}

/// Maximum number of client IP buckets retained by one limiter.
const MAX_CLIENT_BUCKETS: usize = 10_000;

/// Token bucket per client IP.
struct Limiter {
    per_sec: f64,
    burst: f64,
    buckets: Mutex<HashMap<IpAddr, (f64, Instant)>>,
}

impl Limiter {
    fn new(per_sec: f64, burst: f64) -> Limiter {
        Limiter { per_sec, burst, buckets: Mutex::new(HashMap::new()) }
    }

    fn allow(&self, ip: IpAddr) -> bool {
        let mut b = self.buckets.lock().unwrap();
        let now = Instant::now();
        if !b.contains_key(&ip) && b.len() >= MAX_CLIENT_BUCKETS {
            // Refill timestamps are updated only when a client is seen, so elapsed idle time
            // cannot be inferred from token counts alone. Evict the least recently seen bucket
            // to keep memory bounded even when many one-shot client IPs connect.
            if let Some(oldest_ip) = b.iter().min_by_key(|(_, (_, last))| *last).map(|(addr, _)| *addr) {
                b.remove(&oldest_ip);
            }
        }
        let (tokens, last) = b.entry(ip).or_insert((self.burst, now));
        *tokens = (*tokens + now.duration_since(*last).as_secs_f64() * self.per_sec).min(self.burst);
        *last = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct Limits {
    reads: Limiter,
    writes: Limiter,
    trust_forwarded_for: bool,
}

/// The address a request is counted against. Behind a reverse proxy every connection comes from
/// the proxy, so with `trust_forwarded_for` the client is the last `X-Forwarded-For` entry: the
/// one the nearest proxy appended, which a client can't forge. Earlier entries are whatever the
/// client sent and are ignored. Without the setting, or without a usable header, it is the
/// connection's own address.
pub fn client_ip(trust_forwarded_for: bool, peer: SocketAddr, headers: &axum::http::HeaderMap) -> IpAddr {
    if trust_forwarded_for {
        let last = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).next_back();
        if let Some(ip) = last.and_then(|s| s.trim().parse().ok()) {
            return ip;
        }
    }
    peer.ip()
}

async fn rate_limit(State(l): State<Arc<Limits>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    let limiter = if req.method() == axum::http::Method::POST { &l.writes } else { &l.reads };
    if !limiter.allow(client_ip(l.trust_forwarded_for, peer, req.headers())) {
        return err(StatusCode::TOO_MANY_REQUESTS, "rate limit exceeded; slow down");
    }
    next.run(req).await
}

async fn metrics(State(s): S) -> Response {
    ([(axum::http::header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], crate::metrics::render(&s)).into_response()
}

/// Cross-origin access for browser apps such as the DEX (`web/dex`) on another domain. The API
/// has no cookies or credentials, and every write is a transaction its sender signed, so any
/// origin may call it.
async fn cors(req: Request, next: Next) -> Response {
    use axum::http::{header, HeaderValue, Method};
    let mut resp = if req.method() == Method::OPTIONS { StatusCode::NO_CONTENT.into_response() } else { next.run(req).await };
    let h = resp.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS"));
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("content-type"));
    h.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("86400"));
    resp
}

pub async fn serve(addr: String, shared: Arc<Shared>, trust_forwarded_for: bool) -> Result<(), String> {
    // Per client IP: 20 submissions/s (burst 100) and 200 reads/s (burst 400).
    let limits = Arc::new(Limits { reads: Limiter::new(200.0, 400.0), writes: Limiter::new(20.0, 100.0), trust_forwarded_for });
    let app = Router::new()
        .route("/status", get(status))
        .route("/metrics", get(metrics))
        .route("/block/{height}", get(block))
        .route("/blocks", get(recent_blocks))
        .route("/explorer", get(explorer))
        .route("/account/{address}", get(account))
        .route("/node/{id}", get(node))
        .route("/node/{id}/proof", get(node_proof))
        .route("/contribution/{id}", get(contribution))
        .route("/receipt/{id}", get(receipt))
        .route("/experiment/{id}", get(experiment))
        .route("/entity/{addr}", get(entity))
        .route("/sensor-approval/{id}", get(sensor_approval))
        .route("/knowledge/{id}", get(knowledge_record))
        .route("/isolated/{id}", get(isolated_node))
        .route("/ligi", get(ligi_list))
        .route("/ligi/{id}", get(ligi_record))
        .route("/bigi/{id}", get(bigi_record))
        .route("/m13/{id}", get(m13_hybrid))
        .route("/immune/status", get(immune_status))
        .route("/validators", get(validators))
        .route("/genesis", get(genesis))
        .route("/assets", get(assets))
        .route("/asset/{id}", get(asset))
        .route("/asset/{id}/balance/{owner}", get(asset_balance))
        .route("/bridge", get(bridge_committee))
        .route("/withdrawals/{asset}", get(withdrawals))
        .route("/deposit/{asset}/{id}", get(deposit))
        .route("/pools", get(pools))
        .route("/pool/{asset}", get(pool))
        .route("/pool/{asset}/position/{owner}", get(lp_position))
        .route("/pool/{asset}/quote", get(quote))
        .route("/frx", get(frx_info))
        .route("/frx/pools", get(frx_pools))
        .route("/frx/pool/{asset}", get(frx_pool))
        .route("/frx/pool/{asset}/twap", get(frx_twap))
        .route("/frx/quote", get(frx_quote))
        .route("/frx/proposals", get(frx_proposals))
        .route("/frx/decision/{id}", get(frx_decision))
        .route("/civ1/countries", get(civ1_countries))
        .route("/civ1/country/{iso}", get(civ1_country))
        .route("/civ1/dex", get(civ1_dex))
        .route("/tx", post(submit))
        .route("/envelope", post(submit_envelope))
        .with_state(shared)
        .layer(middleware::from_fn_with_state(limits, rate_limit))
        .layer(middleware::from_fn(cors));
    let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| format!("rpc bind {addr}: {e}"))?;
    tracing::info!(%addr, "rpc listening");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await;
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_bucket_limits_bursts_per_ip() {
        let l = Limiter::new(1.0, 3.0);
        let (a, b): (IpAddr, IpAddr) = ("10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap());
        assert!((0..3).all(|_| l.allow(a)), "burst allowed");
        assert!(!l.allow(a), "then limited");
        assert!(l.allow(b), "other clients unaffected");
    }

    #[test]
    fn the_client_is_the_last_forwarded_entry_only_when_trusted() {
        use axum::http::{HeaderMap, HeaderValue};
        let peer: SocketAddr = "10.0.0.9:4000".parse().unwrap();
        let ip = |s: &str| -> IpAddr { s.parse().unwrap() };
        let mut h = HeaderMap::new();
        assert_eq!(client_ip(true, peer, &h), peer.ip(), "no header: the connection");
        // A client can put anything in the header it sends; the proxy appends the address it saw.
        h.append("x-forwarded-for", HeaderValue::from_static("1.1.1.1, 203.0.113.7"));
        assert_eq!(client_ip(true, peer, &h), ip("203.0.113.7"), "the entry the nearest proxy appended");
        assert_eq!(client_ip(false, peer, &h), peer.ip(), "ignored unless the node is told to trust it");
        h.append("x-forwarded-for", HeaderValue::from_static("2001:db8::5"));
        assert_eq!(client_ip(true, peer, &h), ip("2001:db8::5"), "across repeated headers, still the last");
        let mut junk = HeaderMap::new();
        junk.append("x-forwarded-for", HeaderValue::from_static("not an address"));
        assert_eq!(client_ip(true, peer, &junk), peer.ip(), "unparseable: the connection");

        // Two clients behind one proxy are limited separately; without trust they would share.
        let l = Limiter::new(1.0, 1.0);
        let behind = |client: &'static str| {
            let mut h = HeaderMap::new();
            h.append("x-forwarded-for", HeaderValue::from_static(client));
            client_ip(true, peer, &h)
        };
        assert!(l.allow(behind("198.51.100.1")) && !l.allow(behind("198.51.100.1")));
        assert!(l.allow(behind("198.51.100.2")), "another client behind the same proxy has its own budget");
    }

    #[test]
    fn token_bucket_table_is_bounded_for_unique_clients() {
        let l = Limiter::new(1.0, 1.0);
        for n in 0..=MAX_CLIENT_BUCKETS {
            let ip = IpAddr::V4(std::net::Ipv4Addr::from(n as u32));
            assert!(l.allow(ip));
        }
        assert_eq!(l.buckets.lock().unwrap().len(), MAX_CLIENT_BUCKETS);
    }
}
