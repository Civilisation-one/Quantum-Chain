//! JSON RPC over HTTP.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tessarq_core::crypto::Hash32;
use tessarq_core::types::SignedTx;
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
        "rewards_pool": c.state.account(&tessarq_core::economics::rewards_pool()).balance,
        "insurance_fund": c.state.account(&tessarq_core::economics::insurance_fund()).balance,
        "burned": c.state.burned,
        "protocol_version": c.state.protocol_version,
        "supported_protocol_version": c.max_protocol_version,
        "scheduled_upgrade": c.state.scheduled_upgrade,
        "upgrade_signals": c.state.upgrade_signals.len(),
        "nodes": c.state.nodes.len(),
        "contributions": c.state.contributions.len(),
        "consensus": *s.consensus.lock().unwrap(),
    }))
}

async fn block(State(s): S, Path(h): Path<u64>) -> Response {
    found(s.chain.read().unwrap().block(h).cloned())
}

async fn account(State(s): S, Path(a): Path<String>) -> Response {
    match hash_arg(&a) {
        Ok(a) => Json(s.chain.read().unwrap().state.account(&a)).into_response(),
        Err(e) => e,
    }
}

/// Node record plus its lifecycle status, evaluated at the last finalised block time so every
/// honest node reports the same status for the same height.
async fn node(State(s): S, Path(id): Path<String>) -> Response {
    let id = match hash_arg(&id) {
        Ok(id) => id,
        Err(e) => return e,
    };
    let c = s.chain.read().unwrap();
    found(c.state.nodes.get(&id).map(|n| {
        let mut v = serde_json::to_value(n).unwrap();
        v["status"] = json!(n.status_at(c.state.last_time_ms));
        v["status_as_of"] = json!({ "height": c.height(), "time_ms": c.state.last_time_ms });
        v
    }))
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

async fn validators(State(s): S) -> Response {
    Json(s.chain.read().unwrap().validator_set().clone()).into_response()
}

async fn genesis(State(s): S) -> Response {
    Json(s.chain.read().unwrap().genesis.clone()).into_response()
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

pub async fn serve(addr: String, shared: Arc<Shared>) -> Result<(), String> {
    let app = Router::new()
        .route("/status", get(status))
        .route("/block/{height}", get(block))
        .route("/account/{address}", get(account))
        .route("/node/{id}", get(node))
        .route("/contribution/{id}", get(contribution))
        .route("/receipt/{id}", get(receipt))
        .route("/experiment/{id}", get(experiment))
        .route("/validators", get(validators))
        .route("/genesis", get(genesis))
        .route("/tx", post(submit))
        .with_state(shared);
    let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| format!("rpc bind {addr}: {e}"))?;
    tracing::info!(%addr, "rpc listening");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(())
}
