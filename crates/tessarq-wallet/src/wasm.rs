//! The browser API: JSON strings in and out; errors are thrown as JavaScript exceptions.
//! Amounts are u64 base units: callers must write them into JSON as exact integers (JavaScript
//! numbers lose precision above 2⁵³).

use tessarq_core::crypto::{random_bytes, Keypair};
use wasm_bindgen::prelude::*;

use crate::keyfile::KeyFile;
use crate::{key_info, parse_seed, sign, TxRequest};

fn err(e: impl std::fmt::Display) -> JsError {
    JsError::new(&e.to_string())
}

fn keypair(seed_hex: &str) -> Result<Keypair, JsError> {
    parse_seed(seed_hex).map(Keypair::from_seed).map_err(err)
}

/// A new random seed (32 bytes, hex), from the browser's cryptographic random source.
#[wasm_bindgen]
pub fn generate_seed() -> String {
    hex::encode(random_bytes::<32>())
}

/// `{"address", "public_key"}` of a seed.
#[wasm_bindgen]
pub fn key_info_json(seed_hex: &str) -> Result<String, JsError> {
    Ok(serde_json::to_string(&key_info(&keypair(seed_hex)?)).unwrap())
}

/// An encrypted key file (the CLI's format) for a seed. Takes a few seconds: Argon2id, 64 MiB.
#[wasm_bindgen]
pub fn encrypt_key(seed_hex: &str, password: &str) -> Result<String, JsError> {
    Ok(serde_json::to_string_pretty(&KeyFile::encrypted(&keypair(seed_hex)?, password).map_err(err)?).unwrap())
}

/// The seed in a key file (plaintext, or encrypted under `password`).
#[wasm_bindgen]
pub fn unlock_key(keyfile_json: &str, password: &str) -> Result<String, JsError> {
    let kf: KeyFile = serde_json::from_str(keyfile_json).map_err(|e| err(format!("not a Tessarq key file: {e}")))?;
    let password = (!password.is_empty()).then_some(password);
    Ok(hex::encode(kf.unlock(password).map_err(err)?.seed()))
}

/// A signed transaction, ready to POST to `/tx`, for a `TxRequest`.
#[wasm_bindgen]
pub fn sign_tx(seed_hex: &str, request_json: &str) -> Result<String, JsError> {
    let req: TxRequest = serde_json::from_str(request_json).map_err(|e| err(format!("bad transaction request: {e}")))?;
    Ok(serde_json::to_string(&sign(&keypair(seed_hex)?, req)).unwrap())
}
