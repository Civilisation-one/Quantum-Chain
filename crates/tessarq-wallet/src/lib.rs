//! Tessarq wallet core: what a wallet needs and nothing it doesn't (no network, no storage).
//!
//! - `keyfile`: the CLI's key-file format, plaintext or encrypted, so keys move between the CLI
//!   and the browser.
//! - `sign`: a transaction from a payload, priced at the chain's minimum fee and signed with
//!   ML-DSA-65, exactly as the CLI signs it.
//!
//! Compiled to WebAssembly (`web/build.sh`), the same code runs in the browser DEX (`web/dex`),
//! with JSON strings in and out (`wasm` module). Seeds never leave the page: the page keeps the
//! encrypted key file, and the seed only while unlocked.

pub mod keyfile;

#[cfg(target_arch = "wasm32")]
mod wasm;

use serde::{Deserialize, Serialize};
use tessarq_core::crypto::Keypair;
use tessarq_core::types::{SignedTx, Transaction, TxPayload};

/// What to sign: everything a transaction needs besides the key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxRequest {
    pub chain_id: String,
    pub nonce: u64,
    /// The chain's flat minimum fee (`genesis.params.min_fee`).
    pub min_fee: u64,
    /// The protocol version to price for: the active one, or a scheduled upgrade's.
    pub protocol_version: u32,
    /// A fee to pay instead of the minimum.
    #[serde(default)]
    pub fee: Option<u64>,
    pub payload: TxPayload,
}

/// Public identity of a key: its address and ML-DSA-65 public key, hex.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInfo {
    pub address: String,
    pub public_key: String,
}

pub fn parse_seed(hexseed: &str) -> Result<[u8; 32], String> {
    hex::decode(hexseed.trim()).ok().and_then(|b| b.try_into().ok()).ok_or_else(|| "a seed is 32 bytes of hex".to_string())
}

pub fn key_info(k: &Keypair) -> KeyInfo {
    KeyInfo { address: k.address().to_hex(), public_key: hex::encode(&k.public().0) }
}

/// Build and sign the transaction, paying `req.fee` or else the minimum for its size.
pub fn sign(k: &Keypair, req: TxRequest) -> SignedTx {
    let tx = Transaction { chain_id: req.chain_id, sender_public_key: k.public().clone(), nonce: req.nonce, fee: req.fee.unwrap_or(0), payload: req.payload };
    match req.fee {
        Some(_) => tx.sign(k),
        None => tx.sign_with_min_fee(k, req.min_fee, req.protocol_version),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessarq_core::frx::Token;

    #[test]
    fn signs_what_the_chain_accepts() {
        let k = Keypair::from_seed([9; 32]);
        let req: TxRequest = serde_json::from_str(
            r#"{"chain_id":"tessarq-x","nonce":3,"min_fee":10,"protocol_version":5,
                "payload":{"type":"route_swap","input":"tsrq","output":{"asset":"0000000000000000000000000000000000000000000000000000000000000000"},
                           "amount_in":18446744073709551615,"min_out":1,"expires_at_height":99}}"#,
        )
        .unwrap();
        let stx = sign(&k, req);
        assert!(stx.verify_signature());
        assert_eq!((stx.tx.nonce, stx.tx.chain_id.as_str()), (3, "tessarq-x"));
        let need = tessarq_core::economics::min_fee(10, 5, borsh::object_length(&stx).unwrap());
        assert_eq!(stx.tx.fee, need, "priced at exactly the minimum");
        assert!(matches!(stx.tx.payload, TxPayload::RouteSwap { input: Token::Tsrq, amount_in: u64::MAX, .. }), "full u64 range survives JSON");

        let fixed = sign(
            &k,
            TxRequest {
                fee: Some(12345),
                ..serde_json::from_value(
                    serde_json::json!({"chain_id":"c","nonce":0,"min_fee":0,"protocol_version":1,"payload":{"type":"transfer","to":k.address(),"amount":1}}),
                )
                .unwrap()
            },
        );
        assert_eq!(fixed.tx.fee, 12345);
    }

    #[test]
    fn seeds_parse_strictly() {
        assert_eq!(parse_seed(&"ab".repeat(32)).unwrap(), [0xab; 32]);
        assert!(parse_seed("abcd").is_err());
        assert!(parse_seed(&"zz".repeat(32)).is_err());
    }
}
