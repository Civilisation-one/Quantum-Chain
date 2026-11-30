//! A minimal Ethereum (EVM) client for the bridge relayer (`civ1-bridge`): secp256k1 signer
//! keys, signed EIP-1559 transactions, 32-byte ABI words and JSON-RPC. It covers what the relayer
//! needs to talk to `Civ1Vault` on Base and nothing more; there is no general ABI support.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use civ1_core::bridge::EthAddress;
use civ1_core::crypto::random_bytes;
use k256::ecdsa::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha3::{Digest, Keccak256};

use crate::config::{decrypt_secret, encrypt_secret, write_secret_file, EncryptedSeed};

pub fn keccak(data: &[u8]) -> [u8; 32] {
    Keccak256::digest(data).into()
}

/// The 4-byte function (or custom error) selector of a canonical signature like `pause()`.
pub fn selector(signature: &str) -> [u8; 4] {
    keccak(signature.as_bytes())[..4].try_into().unwrap()
}

/// An Ethereum signer key. Deliberately not `Debug`, so it can't end up in a log line.
pub struct EthKey(SigningKey);

impl EthKey {
    pub fn from_secret(secret: &[u8; 32]) -> Result<EthKey, String> {
        SigningKey::from_bytes(secret.into()).map(EthKey).map_err(|_| "not a valid secp256k1 secret key".to_string())
    }

    pub fn generate() -> EthKey {
        loop {
            if let Ok(k) = EthKey::from_secret(&random_bytes()) {
                return k;
            }
        }
    }

    pub fn secret(&self) -> [u8; 32] {
        self.0.to_bytes().into()
    }

    pub fn address(&self) -> EthAddress {
        let point = self.0.verifying_key().to_sec1_point(false);
        EthAddress(keccak(&point.as_bytes()[1..])[12..].try_into().unwrap())
    }

    /// `(y_parity, r, s)` over a 32-byte digest; k256 signs deterministically (RFC 6979) with a
    /// low `s`, as Ethereum requires.
    fn sign_digest(&self, digest: &[u8; 32]) -> (u8, [u8; 32], [u8; 32]) {
        let (sig, rec) = self.0.sign_prehash_recoverable(digest);
        let (r, s) = sig.split_bytes();
        (rec.to_byte(), r.into(), s.into())
    }
}

// ---------------------------------------------------------------------------------------- RLP

fn trim(b: &[u8]) -> &[u8] {
    &b[b.iter().position(|x| *x != 0).unwrap_or(b.len())..]
}

fn rlp_header(offset: u8, len: usize) -> Vec<u8> {
    if len < 56 {
        vec![offset + len as u8]
    } else {
        let be = len.to_be_bytes();
        let lb = trim(&be);
        let mut out = vec![offset + 55 + lb.len() as u8];
        out.extend_from_slice(lb);
        out
    }
}

fn rlp_bytes(b: &[u8]) -> Vec<u8> {
    if b.len() == 1 && b[0] < 0x80 {
        return vec![b[0]];
    }
    let mut out = rlp_header(0x80, b.len());
    out.extend_from_slice(b);
    out
}

/// An unsigned integer: big-endian without leading zeros (zero is the empty string).
fn rlp_uint(v: u128) -> Vec<u8> {
    rlp_bytes(trim(&v.to_be_bytes()))
}

fn rlp_list(items: &[Vec<u8>]) -> Vec<u8> {
    let payload: Vec<u8> = items.concat();
    let mut out = rlp_header(0xc0, payload.len());
    out.extend(payload);
    out
}

/// A type-2 (EIP-1559) transaction with an empty access list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Eip1559Tx {
    pub chain_id: u64,
    pub nonce: u64,
    pub max_priority_fee_per_gas: u128,
    pub max_fee_per_gas: u128,
    pub gas_limit: u64,
    pub to: EthAddress,
    pub value: u128,
    pub data: Vec<u8>,
}

impl Eip1559Tx {
    fn fields(&self) -> Vec<Vec<u8>> {
        vec![
            rlp_uint(self.chain_id.into()),
            rlp_uint(self.nonce.into()),
            rlp_uint(self.max_priority_fee_per_gas),
            rlp_uint(self.max_fee_per_gas),
            rlp_uint(self.gas_limit.into()),
            rlp_bytes(&self.to.0),
            rlp_uint(self.value),
            rlp_bytes(&self.data),
            rlp_list(&[]),
        ]
    }

    pub fn signing_hash(&self) -> [u8; 32] {
        let mut msg = vec![2u8];
        msg.extend(rlp_list(&self.fields()));
        keccak(&msg)
    }

    /// The signed raw transaction for `eth_sendRawTransaction`. Its hash is `keccak(raw)`.
    pub fn sign(&self, key: &EthKey) -> Vec<u8> {
        let (y, r, s) = key.sign_digest(&self.signing_hash());
        let mut fields = self.fields();
        fields.push(rlp_uint(y.into()));
        fields.push(rlp_bytes(trim(&r)));
        fields.push(rlp_bytes(trim(&s)));
        let mut raw = vec![2u8];
        raw.extend(rlp_list(&fields));
        raw
    }
}

// ---------------------------------------------------------------------------------------- ABI

pub type Word = [u8; 32];

pub fn word_u64(v: u64) -> Word {
    let mut w = [0u8; 32];
    w[24..].copy_from_slice(&v.to_be_bytes());
    w
}

pub fn word_address(a: &EthAddress) -> Word {
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(&a.0);
    w
}

/// Calldata for a function taking static (single-word) arguments.
pub fn call_data(signature: &str, args: &[Word]) -> Vec<u8> {
    let mut out = selector(signature).to_vec();
    for a in args {
        out.extend_from_slice(a);
    }
    out
}

/// The `i`-th 32-byte word of ABI-encoded data.
pub fn word(data: &[u8], i: usize) -> Option<&[u8]> {
    data.get(i * 32..(i + 1) * 32)
}

/// A word holding an integer that fits in a u64 (`None` if it doesn't).
pub fn word_to_u64(w: &[u8]) -> Option<u64> {
    (w.len() == 32 && w[..24].iter().all(|b| *b == 0)).then(|| u64::from_be_bytes(w[24..].try_into().unwrap()))
}

pub fn word_to_address(w: &[u8]) -> Option<EthAddress> {
    (w.len() == 32 && w[..12].iter().all(|b| *b == 0)).then(|| EthAddress(w[12..].try_into().unwrap()))
}

/// Custom errors of `Civ1Vault` and the OpenZeppelin code it uses, for readable reverts.
const KNOWN_ERRORS: &[&str] = &[
    "NotSigner()",
    "BadSignerSet()",
    "ZeroAmount()",
    "ZeroRecipient()",
    "AmountTooLarge()",
    "VaultCapExceeded()",
    "DailyLimitExceeded()",
    "AlreadyReleased(uint64)",
    "AlreadyApproved()",
    "AlreadyExecuted()",
    "IsPaused()",
    "NotPaused()",
    "FeeOnTransferToken()",
    "ReentrancyGuardReentrantCall()",
    "SafeERC20FailedOperation(address)",
];

/// A revert's reason: a known custom error's name, an `Error(string)` message, or the raw hex.
pub fn revert_reason(data: &[u8]) -> String {
    if data.len() >= 4 {
        if data[..4] == selector("Error(string)") {
            let body = &data[4..];
            let text = word(body, 0)
                .and_then(word_to_u64)
                .and_then(|off| {
                    let off = off as usize;
                    let len = word_to_u64(body.get(off..off + 32)?)? as usize;
                    body.get(off + 32..off + 32 + len)
                })
                .map(|b| String::from_utf8_lossy(b).to_string());
            if let Some(t) = text {
                return t;
            }
        }
        if let Some(e) = KNOWN_ERRORS.iter().find(|e| selector(e) == data[..4]) {
            return e.split('(').next().unwrap().to_string();
        }
    }
    if data.is_empty() {
        "reverted without a reason".into()
    } else {
        format!("0x{}", hex::encode(data))
    }
}

// ----------------------------------------------------------------------------------- key file

/// An Ethereum signer key on disk, encrypted like CIV1 keys (Argon2id + XChaCha20-Poly1305,
/// bound to the address), or in plaintext for local test networks only.
#[derive(Serialize, Deserialize)]
pub struct EthKeyFile {
    pub address: EthAddress,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_secret: Option<EncryptedSeed>,
}

impl EthKeyFile {
    pub fn plaintext(k: &EthKey) -> EthKeyFile {
        EthKeyFile { address: k.address(), secret: Some(hex::encode(k.secret())), encrypted_secret: None }
    }

    pub fn encrypted(k: &EthKey, password: &str) -> Result<EthKeyFile, String> {
        let address = k.address();
        Ok(EthKeyFile { address, secret: None, encrypted_secret: Some(encrypt_secret(&k.secret(), &address.0, password)?) })
    }

    pub fn read(path: &Path) -> Result<EthKeyFile, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn unlock(&self, password: Option<&str>) -> Result<EthKey, String> {
        let secret: [u8; 32] = match (&self.secret, &self.encrypted_secret) {
            (Some(h), None) => hex::decode(h.trim_start_matches("0x")).ok().and_then(|b| b.try_into().ok()).ok_or("secret must be 32 hex bytes")?,
            (None, Some(e)) => decrypt_secret(e, &self.address.0, password.ok_or("Ethereum key file is encrypted and no password was given")?)?,
            _ => return Err("Ethereum key file must contain exactly one of `secret` or `encrypted_secret`".into()),
        };
        let key = EthKey::from_secret(&secret)?;
        if key.address() != self.address {
            return Err("Ethereum key file address does not match its secret".into());
        }
        Ok(key)
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        write_secret_file(path, &serde_json::to_string_pretty(self).unwrap())
    }
}

// ----------------------------------------------------------------------------------- JSON-RPC

/// A JSON-RPC failure. `revert` holds the revert data when a call or gas estimate reverted.
#[derive(Debug, Clone)]
pub struct RpcError {
    pub message: String,
    pub revert: Option<Vec<u8>>,
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.revert {
            Some(data) => write!(f, "reverted: {}", revert_reason(data)),
            None => f.write_str(&self.message),
        }
    }
}

impl From<RpcError> for String {
    fn from(e: RpcError) -> String {
        e.to_string()
    }
}

fn plain(message: impl Into<String>) -> RpcError {
    RpcError { message: message.into(), revert: None }
}

fn quantity(v: u128) -> String {
    format!("0x{v:x}")
}

fn hex_data(b: &[u8]) -> String {
    format!("0x{}", hex::encode(b))
}

pub fn parse_quantity(v: &Value) -> Result<u128, RpcError> {
    let s = v.as_str().ok_or_else(|| plain(format!("expected a hex quantity, got {v}")))?;
    u128::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|_| plain(format!("bad hex quantity {s}")))
}

fn parse_data(v: &Value) -> Result<Vec<u8>, RpcError> {
    let s = v.as_str().ok_or_else(|| plain(format!("expected hex data, got {v}")))?;
    hex::decode(s.trim_start_matches("0x")).map_err(|_| plain(format!("bad hex data {s}")))
}

/// Revert data in a JSON-RPC error: nodes put it in `error.data`, as a hex string or nested.
fn revert_data(error: &Value) -> Option<Vec<u8>> {
    let d = &error["data"];
    let s = d.as_str().or_else(|| d["data"].as_str())?;
    hex::decode(s.trim_start_matches("0x")).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Log {
    pub topics: Vec<Word>,
    pub data: Vec<u8>,
    pub block: u64,
    pub tx_hash: String,
    pub removed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub success: bool,
    pub block: u64,
}

pub struct EthRpc {
    http: reqwest::Client,
    url: String,
}

impl EthRpc {
    pub fn new(url: &str) -> Result<EthRpc, String> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
        Ok(EthRpc { http, url: url.to_string() })
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let resp = self.http.post(&self.url).json(&body).send().await.map_err(|e| plain(format!("{method}: {e}")))?;
        let v: Value = resp.json().await.map_err(|e| plain(format!("{method}: {e}")))?;
        if let Some(e) = v.get("error") {
            let message = format!("{method}: {}", e["message"].as_str().unwrap_or("error"));
            let revert = revert_data(e).or_else(|| message.contains("revert").then(Vec::new));
            return Err(RpcError { message, revert });
        }
        Ok(v["result"].clone())
    }

    pub async fn chain_id(&self) -> Result<u64, RpcError> {
        Ok(parse_quantity(&self.request("eth_chainId", json!([])).await?)? as u64)
    }

    /// Number of the block at `tag` (`latest`, `safe` or `finalized`).
    pub async fn block_number(&self, tag: &str) -> Result<u64, RpcError> {
        let b = self.request("eth_getBlockByNumber", json!([tag, false])).await?;
        Ok(parse_quantity(&b["number"])? as u64)
    }

    pub async fn base_fee(&self) -> Result<u128, RpcError> {
        let b = self.request("eth_getBlockByNumber", json!(["latest", false])).await?;
        parse_quantity(&b["baseFeePerGas"])
    }

    pub async fn max_priority_fee(&self) -> Result<u128, RpcError> {
        parse_quantity(&self.request("eth_maxPriorityFeePerGas", json!([])).await?)
    }

    pub async fn nonce(&self, who: &EthAddress, tag: &str) -> Result<u64, RpcError> {
        Ok(parse_quantity(&self.request("eth_getTransactionCount", json!([who.to_string(), tag])).await?)? as u64)
    }

    pub async fn balance(&self, who: &EthAddress) -> Result<u128, RpcError> {
        parse_quantity(&self.request("eth_getBalance", json!([who.to_string(), "latest"])).await?)
    }

    fn call_object(from: Option<&EthAddress>, to: &EthAddress, data: &[u8]) -> Value {
        let mut o = json!({ "to": to.to_string(), "data": hex_data(data) });
        if let Some(f) = from {
            o["from"] = json!(f.to_string());
        }
        o
    }

    pub async fn call(&self, from: Option<&EthAddress>, to: &EthAddress, data: &[u8]) -> Result<Vec<u8>, RpcError> {
        parse_data(&self.request("eth_call", json!([EthRpc::call_object(from, to, data), "latest"])).await?)
    }

    pub async fn estimate_gas(&self, from: &EthAddress, to: &EthAddress, data: &[u8]) -> Result<u64, RpcError> {
        Ok(parse_quantity(&self.request("eth_estimateGas", json!([EthRpc::call_object(Some(from), to, data)])).await?)? as u64)
    }

    pub async fn send_raw(&self, raw: &[u8]) -> Result<Value, RpcError> {
        self.request("eth_sendRawTransaction", json!([hex_data(raw)])).await
    }

    pub async fn receipt(&self, tx_hash: &str) -> Result<Option<Receipt>, RpcError> {
        let r = self.request("eth_getTransactionReceipt", json!([tx_hash])).await?;
        if r.is_null() {
            return Ok(None);
        }
        Ok(Some(Receipt { success: parse_quantity(&r["status"])? == 1, block: parse_quantity(&r["blockNumber"])? as u64 }))
    }

    /// Logs emitted by `address` in blocks `from..=to` whose first topic is any of `topics0`.
    pub async fn logs(&self, address: &EthAddress, topics0: &[Word], from: u64, to: u64) -> Result<Vec<Log>, RpcError> {
        let filter = json!({
            "address": address.to_string(),
            "fromBlock": quantity(from.into()),
            "toBlock": quantity(to.into()),
            "topics": [topics0.iter().map(|t| hex_data(t)).collect::<Vec<_>>()],
        });
        let rows = self.request("eth_getLogs", json!([filter])).await?;
        let rows = rows.as_array().ok_or_else(|| plain("eth_getLogs: expected an array"))?;
        rows.iter()
            .map(|l| {
                let topics = l["topics"]
                    .as_array()
                    .ok_or_else(|| plain("log without topics"))?
                    .iter()
                    .map(|t| parse_data(t).and_then(|b| b.try_into().map_err(|_| plain("topic is not 32 bytes"))))
                    .collect::<Result<Vec<Word>, _>>()?;
                Ok(Log {
                    topics,
                    data: parse_data(&l["data"])?,
                    block: parse_quantity(&l["blockNumber"])? as u64,
                    tx_hash: l["transactionHash"].as_str().unwrap_or_default().to_string(),
                    removed: l["removed"].as_bool().unwrap_or(false),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Anvil's (and Hardhat's) first well-known development account.
    const DEV_SECRET: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";

    fn dev_key() -> EthKey {
        EthKey::from_secret(&hex::decode(DEV_SECRET).unwrap().try_into().unwrap()).unwrap()
    }

    #[test]
    fn address_from_secret() {
        assert_eq!(dev_key().address().to_string(), "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266");
    }

    /// Ethereum rejects a signature whose `s` is in the upper half of the curve order, and takes
    /// the sender from the signature alone. Both come from the signing library, and a new version
    /// of it could change either, so they are checked here over many digests.
    #[test]
    fn signatures_are_low_s_and_recover_the_signer() {
        use k256::ecdsa::{RecoveryId, Signature, VerifyingKey};
        // Half the order of secp256k1, big-endian.
        let half_order: [u8; 32] = hex::decode("7fffffffffffffffffffffffffffffff5d576e7357a4501ddfe92f46681b20a0").unwrap().try_into().unwrap();
        let key = dev_key();
        for i in 0u32..200 {
            let digest = keccak(&i.to_le_bytes());
            let (v, r, s) = key.sign_digest(&digest);
            assert!(s <= half_order, "high s for digest {i}");
            let signature = Signature::from_scalars(r, s).unwrap();
            let recovered = VerifyingKey::recover_from_prehash(&digest, &signature, RecoveryId::from_byte(v).unwrap()).unwrap();
            assert_eq!(&recovered, key.0.verifying_key(), "digest {i} recovers another key");
        }
    }

    #[test]
    fn selectors_and_topics() {
        assert_eq!(selector("transfer(address,uint256)"), [0xa9, 0x05, 0x9c, 0xbb]);
        assert_eq!(hex::encode(keccak(b"Transfer(address,address,uint256)")), "ddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef");
    }

    #[test]
    fn rlp_encodings() {
        // Examples from the Ethereum RLP specification.
        assert_eq!(rlp_bytes(b"dog"), [0x83, b'd', b'o', b'g']);
        assert_eq!(rlp_list(&[rlp_bytes(b"cat"), rlp_bytes(b"dog")]), [0xc8, 0x83, b'c', b'a', b't', 0x83, b'd', b'o', b'g']);
        assert_eq!(rlp_bytes(b""), [0x80]);
        assert_eq!(rlp_list(&[]), [0xc0]);
        assert_eq!(rlp_uint(0), [0x80]);
        assert_eq!(rlp_uint(15), [0x0f]);
        assert_eq!(rlp_uint(1024), [0x82, 0x04, 0x00]);
        let long = b"Lorem ipsum dolor sit amet, consectetur adipisicing elit";
        let enc = rlp_bytes(long);
        assert_eq!(&enc[..2], &[0xb8, 0x38]);
        assert_eq!(&enc[2..], long);
    }

    /// Byte-identical to Foundry's `cast mktx` for the same transaction and key (RFC 6979 makes
    /// signatures deterministic), so nodes will accept what the relayer sends:
    /// `cast mktx --private-key <DEV_SECRET> --chain 84532 --nonce 7 --gas-limit 90000
    ///  --priority-gas-price 1000000 --gas-price 2000000000
    ///  0x00000000000000000000000000000000000000aa "approveWithdrawal(uint64,address,uint256)" 3 0x77..77 2000000`
    #[test]
    fn signed_eip1559_matches_cast() {
        let tx = Eip1559Tx {
            chain_id: 84532,
            nonce: 7,
            max_priority_fee_per_gas: 1_000_000,
            max_fee_per_gas: 2_000_000_000,
            gas_limit: 90_000,
            to: EthAddress::from_hex("0x00000000000000000000000000000000000000aa").unwrap(),
            value: 0,
            data: call_data("approveWithdrawal(uint64,address,uint256)", &[word_u64(3), word_address(&EthAddress([0x77; 20])), word_u64(2_000_000)]),
        };
        let raw = tx.sign(&dev_key());
        assert_eq!(hex::encode(&raw), CAST_RAW);
    }

    const CAST_RAW: &str = "02f8d283014a3407830f4240847735940083015f909400000000000000000000000000000000000000aa80b86405555f650000000000000000000000000000000000000000000000000000000000000003000000000000000000000000777777777777777777777777777777777777777700000000000000000000000000000000000000000000000000000000001e8480c080a0b06dfdbc82baed44ce471b65f799714f0227cec498012d5090ebaded6d258837a01e23bcfe416e3451834a8b429775c4679b02c7fd1c7d673bca5ce7e3d4c61acd";

    #[test]
    fn decodes_reverts() {
        assert_eq!(revert_reason(&selector("AlreadyApproved()")), "AlreadyApproved");
        let mut d = selector("AlreadyReleased(uint64)").to_vec();
        d.extend(word_u64(4));
        assert_eq!(revert_reason(&d), "AlreadyReleased");
        // Error("blacklisted")
        let mut e = selector("Error(string)").to_vec();
        e.extend(word_u64(32));
        e.extend(word_u64(11));
        let mut text = b"blacklisted".to_vec();
        text.resize(32, 0);
        e.extend(text);
        assert_eq!(revert_reason(&e), "blacklisted");
        assert_eq!(revert_reason(&[]), "reverted without a reason");
        assert_eq!(revert_reason(&[1, 2, 3, 4]), "0x01020304");
    }

    #[test]
    fn words() {
        assert_eq!(word_to_u64(&word_u64(u64::MAX)), Some(u64::MAX));
        let mut big = word_u64(1);
        big[0] = 1;
        assert_eq!(word_to_u64(&big), None);
        let a = EthAddress([0x42; 20]);
        assert_eq!(word_to_address(&word_address(&a)), Some(a));
    }

    #[test]
    fn key_file_round_trips_and_binds_the_address() {
        let k = EthKey::generate();
        let f = EthKeyFile::encrypted(&k, "a long enough password").unwrap();
        assert_eq!(f.unlock(Some("a long enough password")).unwrap().address(), k.address());
        assert!(f.unlock(Some("the wrong password here")).is_err());
        let mut moved = EthKeyFile::encrypted(&k, "a long enough password").unwrap();
        moved.address = EthAddress([1; 20]);
        assert!(moved.unlock(Some("a long enough password")).is_err());
        assert_eq!(EthKeyFile::plaintext(&k).unlock(None).unwrap().address(), k.address());
    }
}
