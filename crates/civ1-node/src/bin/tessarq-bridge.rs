//! `tessarq-bridge`: the relayer each bridge committee member runs (docs/design/native-exchange.md
//! §2). It holds the member's two keys, a Tessarq key and an Ethereum signer key, and connects
//! Tessarq with `TessarqVault` on Base:
//!
//! - **Deposits.** It reads the vault's `Deposit` events up to Base's *finalized* block (by
//!   default) and sends `ConfirmDeposit` for each on Tessarq. The asset is minted once a threshold
//!   of members has confirmed the same details.
//! - **Withdrawals.** It reads `GET /withdrawals/{asset}` from its Tessarq node and calls
//!   `approveWithdrawal(id, recipient, amount)` on the vault with exactly those details. Each call is
//!   simulated first, so an approval the vault would refuse (already approved, a blacklisted
//!   recipient, the daily limit) is logged and retried later instead of sent.
//! - **Watching.** Every release by the vault must match a withdrawal recorded on Tessarq, every
//!   minted deposit must match the vault's event, and the vault must hold at least the asset's
//!   supply on Tessarq. On a mismatch the relayer pauses the vault and the asset (any single member
//!   may) and stops acting until it's restarted: pausing costs only delay, a theft costs funds.
//!
//! It acts only while its Tessarq key is on the committee, its Ethereum key is that member's
//! signer, and the committee names the vault this relayer is configured for. While the asset is
//! paused on Tessarq it confirms and releases nothing.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tessarq_core::bridge::{self, AssetInfo, BridgeCommittee, DepositRecord, EthAddress, Withdrawal};
use tessarq_core::crypto::{address_of, Address, Hash32, Keypair};
use tessarq_core::state::Account;
use tessarq_core::types::{Transaction, TxPayload};
use tessarq_node::config::{password_from_env, read_password_file, KeyFile};
use tessarq_node::eth::{
    self, call_data, keccak, revert_reason, word, word_address, word_to_address, word_to_u64, word_u64, Eip1559Tx, EthKey, EthKeyFile, EthRpc,
};
use tracing::{error, info, warn};

#[derive(Parser)]
#[command(name = "tessarq-bridge", version, about = "Tessarq bridge relayer for committee members: confirms vault deposits and approves withdrawals")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the relayer.
    Run {
        #[arg(long)]
        config: PathBuf,
    },
    /// Make a new Ethereum signer key, encrypted with the password from TESSARQ_KEY_PASSWORD_FILE
    /// or TESSARQ_KEY_PASSWORD, and print its address.
    EthKeygen {
        #[arg(long)]
        out: PathBuf,
        /// Store the key unencrypted (local test networks only).
        #[arg(long)]
        plaintext: bool,
    },
    /// Import an Ethereum secret key (64 hex characters on standard input) and print its address.
    EthImport {
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        plaintext: bool,
    },
}

/// Relayer configuration. Relative paths resolve against the config file's directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct BridgeConfig {
    /// The member's Tessarq key (on the committee).
    tessarq_key_file: PathBuf,
    #[serde(default)]
    tessarq_key_password_file: Option<PathBuf>,
    /// The member's Ethereum signer key (`tessarq-bridge eth-keygen`).
    eth_key_file: PathBuf,
    /// Defaults to the Tessarq key's password source.
    #[serde(default)]
    eth_key_password_file: Option<PathBuf>,
    /// This member's own Tessarq node, ideally: withdrawals are approved as it reports them.
    #[serde(default = "default_rpc")]
    rpc: String,
    #[serde(default)]
    genesis_hash: Option<Hash32>,
    /// Base JSON-RPC endpoint.
    eth_rpc: String,
    /// The vault this relayer serves. It acts only while the committee on Tessarq names it.
    vault: EthAddress,
    /// The block the vault was deployed in: where the first scan for its events starts.
    from_block: u64,
    /// Which Base block counts as settled: `finalized` (default), `safe` or `latest`.
    #[serde(default = "default_eth_head")]
    eth_head: String,
    /// Extra blocks to stay behind `eth_head`.
    #[serde(default)]
    confirmations: u64,
    /// Blocks per `eth_getLogs` request (public endpoints limit the range).
    #[serde(default = "default_log_chunk")]
    log_chunk: u64,
    #[serde(default = "default_poll_secs")]
    poll_secs: u64,
    /// Scan progress and deposits seen but not yet minted.
    state_file: PathBuf,
    /// Tessarq fee floor in base units; raised to the chain's size-based minimum when higher.
    #[serde(default = "default_fee")]
    fee: u64,
    /// Refuse to send a Base transaction above this max fee per gas (wei).
    #[serde(default = "default_max_fee_per_gas")]
    max_fee_per_gas_wei: u64,
    /// Pause the vault and the asset when the chains disagree.
    #[serde(default = "default_true")]
    pause_on_mismatch: bool,
}

fn default_rpc() -> String {
    "http://127.0.0.1:8650".into()
}
fn default_eth_head() -> String {
    "finalized".into()
}
fn default_log_chunk() -> u64 {
    2000
}
fn default_poll_secs() -> u64 {
    15
}
fn default_fee() -> u64 {
    10
}
/// 5 gwei: hundreds of times Base's usual price, so only a fee spike or a bad endpoint stops it.
fn default_max_fee_per_gas() -> u64 {
    5_000_000_000
}
fn default_true() -> bool {
    true
}

impl BridgeConfig {
    fn load(path: &Path) -> Result<(BridgeConfig, PathBuf), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let cfg: BridgeConfig = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if !["finalized", "safe", "latest"].contains(&cfg.eth_head.as_str()) {
            return Err("config: `eth_head` must be finalized, safe or latest".into());
        }
        if cfg.log_chunk == 0 || cfg.poll_secs == 0 {
            return Err("config: `log_chunk` and `poll_secs` must be positive".into());
        }
        Ok((cfg, path.parent().unwrap_or(Path::new(".")).to_path_buf()))
    }
}

/// A vault deposit seen on Base and not yet minted on Tessarq.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SeenDeposit {
    to: Address,
    amount: u64,
    block: u64,
    tx: String,
}

#[derive(Default, Serialize, Deserialize)]
struct RelayState {
    vault: Option<EthAddress>,
    /// Last Base block whose vault events have been read.
    scanned_to: Option<u64>,
    deposits: BTreeMap<u64, SeenDeposit>,
    /// Every withdrawal id below this is released (or belongs to another vault).
    withdrawal_cursor: u64,
}

impl RelayState {
    fn load(path: &Path) -> Result<RelayState, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RelayState::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Atomic replace, so a crash mid-write never loses progress.
    fn save(&self, path: &Path) -> Result<(), String> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

const DEPOSIT_EVENT: &str = "Deposit(uint64,address,bytes32,uint256)";
const RELEASED_EVENT: &str = "WithdrawalReleased(uint64,address,uint256)";
/// Withdrawals per `GET /withdrawals` page (the RPC's maximum).
const PAGE: usize = 100;

struct Relayer {
    cfg: BridgeConfig,
    state_file: PathBuf,
    state: RelayState,
    key: Keypair,
    eth_key: EthKey,
    signer: EthAddress,
    http: reqwest::Client,
    eth: EthRpc,
    chain_id: String,
    flat_min_fee: u64,
    next_nonce: u64,
    eth_chain_id: u64,
    token: EthAddress,
    token_decimals: u8,
    /// Consecutive passes that saw the vault holding less than the asset's supply.
    backing_strikes: u32,
    /// Set by an alarm: the relayer stops acting until restarted.
    halted: bool,
    last_note: String,
}

impl Relayer {
    /// Log a condition once, not on every pass while it lasts.
    fn note(&mut self, msg: String) {
        if msg != self.last_note {
            warn!("{msg}");
            self.last_note = msg;
        }
    }

    fn save(&self) -> Result<(), String> {
        self.state.save(&self.state_file)
    }

    // ------------------------------------------------------------------------------- Tessarq

    /// `GET` from the Tessarq node; `Ok(None)` on 404.
    async fn get_opt<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, String> {
        let url = format!("{}/{path}", self.cfg.rpc.trim_end_matches('/'));
        let resp = self.http.get(&url).send().await.map_err(|e| format!("{url}: {e}"))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let ok = resp.status().is_success();
        let v: Value = resp.json().await.map_err(|e| format!("{url}: {e}"))?;
        if !ok {
            return Err(format!("{url}: {}", v.get("error").unwrap_or(&v)));
        }
        serde_json::from_value(v).map(Some).map_err(|e| format!("{url}: {e}"))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        self.get_opt(path).await?.ok_or_else(|| format!("{path}: not found"))
    }

    async fn post_tx(&self, payload: &TxPayload, nonce: u64) -> Result<Value, String> {
        let version = tessarq_node::client::fee_protocol_version(&self.get::<Value>("status").await?);
        let tx =
            Transaction { chain_id: self.chain_id.clone(), sender_public_key: self.key.public().clone(), nonce, fee: self.cfg.fee, payload: payload.clone() }
                .sign_with_min_fee(&self.key, self.flat_min_fee, version);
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

    /// Submit a transaction from the member's key; `Err` carries the node's refusal. The node runs
    /// every transaction against its pending state on admission, so a refusal is immediate.
    async fn submit(&mut self, payload: TxPayload) -> Result<Hash32, String> {
        let acct: Account = self.get(&format!("account/{}", self.key.address())).await?;
        let nonce = self.next_nonce.max(acct.nonce);
        let v = match self.post_tx(&payload, nonce).await {
            Ok(v) => Ok((v, nonce)),
            // A pending transaction of ours may have been dropped: start again from the chain's.
            Err(e) if nonce != acct.nonce && e.contains("nonce") => self.post_tx(&payload, acct.nonce).await.map(|v| (v, acct.nonce)),
            Err(e) => Err(e),
        };
        let (v, used) = v?;
        self.next_nonce = used + 1;
        serde_json::from_value(v["hash"].clone()).map_err(|e| e.to_string())
    }

    // ---------------------------------------------------------------------------------- Base

    async fn vault_call(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(self.eth.call(None, &self.cfg.vault, data).await?)
    }

    async fn vault_bool(&self, signature: &str, args: &[eth::Word]) -> Result<bool, String> {
        let out = self.vault_call(&call_data(signature, args)).await?;
        word(&out, 0).and_then(word_to_u64).map(|v| v != 0).ok_or_else(|| format!("{signature}: unexpected result"))
    }

    /// Send a call to the vault from the signer key and wait for it to be mined. A transaction
    /// that isn't mined within a minute is replaced at a higher fee, up to the configured cap.
    async fn send_to_vault(&self, data: Vec<u8>) -> Result<String, String> {
        let nonce = self.eth.nonce(&self.signer, "latest").await?;
        let gas = self.eth.estimate_gas(&self.signer, &self.cfg.vault, &data).await?;
        let gas_limit = gas + gas / 4 + 10_000;
        let cap = self.cfg.max_fee_per_gas_wei as u128;
        let base = self.eth.base_fee().await?;
        let mut tip = self.eth.max_priority_fee().await.unwrap_or(1_000_000).max(1);
        if base + tip > cap {
            return Err(format!("Base gas price {} wei is above the configured cap {cap}", base + tip));
        }
        let mut max_fee = (2 * base + tip).min(cap);
        let balance = self.eth.balance(&self.signer).await?;
        if balance < gas_limit as u128 * max_fee {
            return Err(format!("signer {} needs ETH on Base for gas (has {balance} wei)", self.signer));
        }
        let mut sent: Vec<String> = Vec::new();
        for _attempt in 0..4 {
            let tx = Eip1559Tx {
                chain_id: self.eth_chain_id,
                nonce,
                max_priority_fee_per_gas: tip,
                max_fee_per_gas: max_fee,
                gas_limit,
                to: self.cfg.vault,
                value: 0,
                data: data.clone(),
            };
            let raw = tx.sign(&self.eth_key);
            let hash = format!("0x{}", hex::encode(keccak(&raw)));
            match self.eth.send_raw(&raw).await {
                Ok(_) => sent.push(hash),
                // Our earlier transaction at this nonce may just have been mined.
                Err(e) if !sent.is_empty() && (e.message.contains("nonce too low") || e.message.contains("underpriced")) => {}
                Err(e) if e.message.contains("already known") => sent.push(hash),
                Err(e) => return Err(e.to_string()),
            }
            for _ in 0..60 {
                for h in &sent {
                    if let Some(r) = self.eth.receipt(h).await? {
                        return if r.success { Ok(h.clone()) } else { Err(format!("transaction {h} reverted in block {}", r.block)) };
                    }
                }
                tokio::time::sleep(Duration::from_millis(1000)).await;
            }
            if max_fee >= cap {
                break;
            }
            // Replacement needs both fees at least 10% higher.
            tip = tip + tip / 4 + 1;
            max_fee = (max_fee + max_fee / 4 + 1).min(cap).max(tip);
            warn!(nonce, max_fee, "Base transaction not mined yet; replacing it at a higher fee");
        }
        Err(format!("Base transaction at nonce {nonce} not mined; will retry"))
    }

    // ------------------------------------------------------------------------------- alarms

    /// The chains disagree: stop the bridge on both sides and stop acting.
    async fn alarm(&mut self, asset: &Hash32, reason: String) {
        error!("BRIDGE ALARM: {reason}");
        self.halted = true;
        if !self.cfg.pause_on_mismatch {
            error!("pause_on_mismatch is off: not pausing; the relayer has stopped acting until restarted");
            return;
        }
        match self.vault_bool("paused()", &[]).await {
            Ok(false) => match self.send_to_vault(call_data("pause()", &[])).await {
                Ok(h) => error!(tx = %h, "paused the vault"),
                Err(e) => error!("pausing the vault failed: {e}"),
            },
            Ok(true) => {}
            Err(e) => error!("reading the vault's pause state failed: {e}"),
        }
        match self.get_opt::<AssetInfo>(&format!("asset/{asset}")).await {
            Ok(Some(a)) if !a.paused => match self.submit(TxPayload::PauseAsset { asset: *asset }).await {
                Ok(h) => error!(tx = %h, "paused the asset on Tessarq"),
                Err(e) => error!("pausing the asset on Tessarq failed: {e}"),
            },
            Ok(_) => {}
            Err(e) => error!("reading the asset on Tessarq failed: {e}"),
        }
        error!("the relayer has stopped acting: investigate, and restart it once validators have resolved the incident");
    }

    // --------------------------------------------------------------------------------- pass

    /// One pass: follow the vault's events, confirm deposits, approve withdrawals.
    async fn tick(&mut self) -> Result<(), String> {
        if self.halted {
            return Ok(());
        }
        let Some(committee) = self.get_opt::<BridgeCommittee>("bridge").await? else {
            self.note("no bridge committee on Tessarq yet".into());
            return Ok(());
        };
        if committee.vault != self.cfg.vault {
            self.note(format!("the committee names vault {}, but this relayer is configured for {}; idle", committee.vault, self.cfg.vault));
            return Ok(());
        }
        if committee.eth_chain_id != self.eth_chain_id {
            self.note(format!("the committee's chain id is {}, but eth_rpc serves {}; idle", committee.eth_chain_id, self.eth_chain_id));
            return Ok(());
        }
        let me = self.key.address();
        match committee.members.iter().position(|pk| address_of(pk) == me) {
            None => {
                self.note(format!("Tessarq key {me} is not on the bridge committee; idle"));
                return Ok(());
            }
            Some(i) if committee.eth_signers[i] != self.signer => {
                self.note(format!("the committee lists {} as this member's Ethereum signer, but the key is {}; idle", committee.eth_signers[i], self.signer));
                return Ok(());
            }
            Some(_) => {}
        }
        let asset_id = bridge::asset_id(self.eth_chain_id, &self.token);
        self.scan_vault_events(&asset_id).await?;
        if self.halted {
            return Ok(());
        }
        // The vault balance is read before the asset, so a release in between (which follows its
        // burn on Tessarq) can't make the vault look short.
        let backing = self.token_balance_of_vault().await?;
        let Some(asset) = self.get_opt::<AssetInfo>(&format!("asset/{asset_id}")).await? else {
            self.note(format!("the vault's token {} is not listed on Tessarq yet", self.token));
            return Ok(());
        };
        if asset.decimals != self.token_decimals {
            self.note(format!("asset decimals on Tessarq ({}) differ from the token's ({}); refusing to act", asset.decimals, self.token_decimals));
            return Ok(());
        }
        if backing < asset.supply as u128 {
            self.backing_strikes += 1;
            if self.backing_strikes >= 2 {
                self.alarm(&asset_id, format!("the vault holds {backing} but {} is minted on Tessarq", asset.supply)).await;
                return Ok(());
            }
        } else {
            self.backing_strikes = 0;
        }
        if asset.paused {
            self.note(format!("{} is paused on Tessarq; holding deposits and withdrawals", asset.symbol));
            return Ok(());
        }
        self.confirm_deposits(&asset_id).await?;
        if self.halted {
            return Ok(());
        }
        self.release_withdrawals(&asset_id).await
    }

    async fn token_balance_of_vault(&self) -> Result<u128, String> {
        let out = self.eth.call(None, &self.token, &call_data("balanceOf(address)", &[word_address(&self.cfg.vault)])).await?;
        let w = word(&out, 0).ok_or("balanceOf: short result")?;
        // More than u128 can't be real USDC; treat it as plenty.
        Ok(if w[..16].iter().any(|b| *b != 0) { u128::MAX } else { u128::from_be_bytes(w[16..].try_into().unwrap()) })
    }

    /// Read the vault's `Deposit` and `WithdrawalReleased` events up to the settled head.
    async fn scan_vault_events(&mut self, asset: &Hash32) -> Result<(), String> {
        let head = self.eth.block_number(&self.cfg.eth_head).await?.saturating_sub(self.cfg.confirmations);
        let (deposit_topic, released_topic) = (keccak(DEPOSIT_EVENT.as_bytes()), keccak(RELEASED_EVENT.as_bytes()));
        let mut from = self.state.scanned_to.map_or(self.cfg.from_block, |s| s + 1);
        while from <= head {
            let to = head.min(from + self.cfg.log_chunk - 1);
            let logs = self.eth.logs(&self.cfg.vault, &[deposit_topic, released_topic], from, to).await?;
            for log in logs.iter().filter(|l| !l.removed && l.topics.len() >= 3) {
                let id = word_to_u64(&log.topics[1]).ok_or("event id out of range")?;
                let amount = word(&log.data, 0).and_then(word_to_u64);
                if log.topics[0] == deposit_topic && log.topics.len() == 4 {
                    let Some(amount) = amount else {
                        error!(id, "deposit amount doesn't fit in u64; ignoring it");
                        continue;
                    };
                    let d = SeenDeposit { to: Hash32(log.topics[3]), amount, block: log.block, tx: log.tx_hash.clone() };
                    info!(id, to = %d.to, amount, block = log.block, "deposit seen on Base");
                    self.state.deposits.entry(id).or_insert(d);
                } else if log.topics[0] == released_topic {
                    let recipient = word_to_address(&log.topics[2]).ok_or("bad recipient topic")?;
                    self.check_release(asset, id, recipient, amount).await?;
                    if self.halted {
                        return Ok(());
                    }
                }
            }
            self.state.scanned_to = Some(to);
            self.save()?;
            from = to + 1;
        }
        Ok(())
    }

    /// A release by the vault must match a withdrawal burned on Tessarq for this vault.
    async fn check_release(&mut self, asset: &Hash32, id: u64, recipient: EthAddress, amount: Option<u64>) -> Result<(), String> {
        let rows: Vec<Withdrawal> = self.get(&format!("withdrawals/{asset}?from={id}&limit=1")).await?;
        let ok = rows.first().is_some_and(|w| w.id == id && w.vault == self.cfg.vault && w.eth_recipient == recipient && Some(w.amount) == amount);
        if ok {
            info!(id, %recipient, "withdrawal released on Base");
        } else {
            self.alarm(
                asset,
                format!("the vault released withdrawal {id} ({amount:?} to {recipient}), which doesn't match Tessarq's record {:?}", rows.first()),
            )
            .await;
        }
        Ok(())
    }

    async fn confirm_deposits(&mut self, asset: &Hash32) -> Result<(), String> {
        let ids: Vec<u64> = self.state.deposits.keys().copied().collect();
        for id in ids {
            let d = self.state.deposits[&id].clone();
            if let Some(rec) = self.get_opt::<DepositRecord>(&format!("deposit/{asset}/{id}")).await? {
                if rec.to != d.to || rec.amount != d.amount {
                    self.alarm(asset, format!("deposit {id} was minted as {} to {}, but the vault's event says {} to {}", rec.amount, rec.to, d.amount, d.to))
                        .await;
                    return Ok(());
                }
                info!(id, "deposit minted");
                self.state.deposits.remove(&id);
                self.save()?;
                continue;
            }
            match self.submit(TxPayload::ConfirmDeposit { asset: *asset, deposit_id: id, to: d.to, amount: d.amount }).await {
                Ok(hash) => info!(id, to = %d.to, amount = d.amount, %hash, "confirmed deposit"),
                // Waiting for the other members.
                Err(e) if e.contains("already confirmed") => {}
                Err(e) if e.contains("already minted") => {}
                Err(e) => self.note(format!("confirming deposit {id}: {e}; will retry")),
            }
        }
        Ok(())
    }

    async fn release_withdrawals(&mut self, asset: &Hash32) -> Result<(), String> {
        if self.vault_bool("paused()", &[]).await? {
            self.note("the vault is paused; holding withdrawals".into());
            return Ok(());
        }
        let mut from = self.state.withdrawal_cursor;
        let mut contiguous = true;
        loop {
            let rows: Vec<Withdrawal> = self.get(&format!("withdrawals/{asset}?from={from}&limit={PAGE}")).await?;
            for w in &rows {
                let done = w.vault != self.cfg.vault || self.vault_bool("released(uint64)", &[word_u64(w.id)]).await?;
                if done {
                    if contiguous {
                        self.state.withdrawal_cursor = w.id + 1;
                    }
                    continue;
                }
                contiguous = false;
                self.approve(w).await?;
            }
            if rows.len() < PAGE {
                break;
            }
            from += PAGE as u64;
        }
        self.save()
    }

    async fn approve(&mut self, w: &Withdrawal) -> Result<(), String> {
        let data = call_data("approveWithdrawal(uint64,address,uint256)", &[word_u64(w.id), word_address(&w.eth_recipient), word_u64(w.amount)]);
        // Simulate first: what the vault would refuse is not worth a transaction.
        if let Err(e) = self.eth.call(Some(&self.signer), &self.cfg.vault, &data).await {
            let Some(revert) = &e.revert else { return Err(e.to_string()) };
            let reason = revert_reason(revert);
            if reason != "AlreadyApproved" && reason != "AlreadyReleased" {
                self.note(format!("withdrawal {}: the vault would refuse the approval ({reason}); will retry", w.id));
            }
            return Ok(());
        }
        match self.send_to_vault(data).await {
            Ok(tx) => info!(id = w.id, recipient = %w.eth_recipient, amount = w.amount, %tx, "approved withdrawal"),
            Err(e) => self.note(format!("approving withdrawal {}: {e}", w.id)),
        }
        Ok(())
    }
}

fn password(file: &Option<PathBuf>, base: &Path) -> Result<Option<String>, String> {
    match file {
        Some(p) => Ok(Some(read_password_file(&base.join(p))?)),
        None => password_from_env(),
    }
}

async fn start(config: &Path) -> Result<Relayer, String> {
    let (cfg, base) = BridgeConfig::load(config)?;
    let key_path = base.join(&cfg.tessarq_key_file);
    let kf = KeyFile::read(&key_path)?;
    let key = kf.unlock(password(&cfg.tessarq_key_password_file, &base)?.as_deref()).map_err(|e| format!("{}: {e}", key_path.display()))?;
    let eth_path = base.join(&cfg.eth_key_file);
    let ef = EthKeyFile::read(&eth_path)?;
    let eth_pw = password(if cfg.eth_key_password_file.is_some() { &cfg.eth_key_password_file } else { &cfg.tessarq_key_password_file }, &base)?;
    let eth_key = ef.unlock(eth_pw.as_deref()).map_err(|e| format!("{}: {e}", eth_path.display()))?;
    if kf.seed.is_some() || ef.secret.is_some() {
        warn!("a relayer key is stored in plaintext; use encrypted keys outside local test networks");
    }
    let state_file = base.join(&cfg.state_file);
    let mut state = RelayState::load(&state_file)?;
    if state.vault != Some(cfg.vault) {
        state = RelayState { vault: Some(cfg.vault), ..RelayState::default() };
    }
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().map_err(|e| e.to_string())?;
    let eth = EthRpc::new(&cfg.eth_rpc)?;
    let eth_chain_id = eth.chain_id().await?;
    let token = word(&eth.call(None, &cfg.vault, &call_data("usdc()", &[])).await?, 0)
        .and_then(word_to_address)
        .ok_or_else(|| format!("{} doesn't look like a TessarqVault (no usdc())", cfg.vault))?;
    let token_decimals = word(&eth.call(None, &token, &call_data("decimals()", &[])).await?, 0).and_then(word_to_u64).ok_or("token decimals() failed")? as u8;
    let signer = eth_key.address();
    let mut r = Relayer {
        cfg,
        state_file,
        state,
        key,
        eth_key,
        signer,
        http,
        eth,
        chain_id: String::new(),
        flat_min_fee: 0,
        next_nonce: 0,
        eth_chain_id,
        token,
        token_decimals,
        backing_strikes: 0,
        halted: false,
        last_note: String::new(),
    };
    let status: Value = r.get("status").await?;
    if let Some(want) = r.cfg.genesis_hash {
        let got = status["genesis_hash"].as_str().unwrap_or_default();
        if got != want.to_string() {
            return Err(format!("RPC serves genesis {got}, but the config pins {want}"));
        }
    }
    r.chain_id = status["chain_id"].as_str().ok_or("RPC status has no chain_id")?.to_string();
    r.flat_min_fee = r.get::<Value>("genesis").await?["params"]["min_fee"].as_u64().ok_or("RPC genesis has no params.min_fee")?;
    if !r.vault_bool("isSigner(address)", &[word_address(&signer)]).await? {
        warn!(%signer, "this Ethereum key is not a signer of the vault; releases will be refused");
    }
    info!(member = %r.key.address(), %signer, vault = %r.cfg.vault, token = %token, eth_chain_id, chain = %r.chain_id, "bridge relayer started");
    r.save()?;
    Ok(r)
}

fn write_eth_key(key: &EthKey, out: &Path, plaintext: bool) -> Result<(), String> {
    if out.exists() {
        return Err(format!("{} already exists; not overwriting a key", out.display()));
    }
    let file = if plaintext {
        EthKeyFile::plaintext(key)
    } else {
        let pw = password_from_env()?.ok_or("set TESSARQ_KEY_PASSWORD_FILE (or TESSARQ_KEY_PASSWORD) to encrypt the key, or pass --plaintext")?;
        EthKeyFile::encrypted(key, &pw)?
    };
    file.write(out)?;
    println!("{}", key.address());
    Ok(())
}

async fn run(cli: Cli) -> Result<(), String> {
    match cli.cmd {
        Cmd::EthKeygen { out, plaintext } => write_eth_key(&EthKey::generate(), &out, plaintext),
        Cmd::EthImport { out, plaintext } => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
            let secret: [u8; 32] =
                hex::decode(text.trim().trim_start_matches("0x")).ok().and_then(|b| b.try_into().ok()).ok_or("expected 64 hex characters")?;
            write_eth_key(&EthKey::from_secret(&secret)?, &out, plaintext)
        }
        Cmd::Run { config } => {
            let mut r = start(&config).await?;
            let poll = Duration::from_secs(r.cfg.poll_secs);
            loop {
                if let Err(e) = r.tick().await {
                    r.note(e);
                }
                tokio::select! {
                    _ = tokio::time::sleep(poll) => {}
                    _ = tokio::signal::ctrl_c() => return Ok(()),
                }
            }
        }
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    if let Err(e) = run(Cli::parse()).await {
        error!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_topics_match_the_vault() {
        // `cast sig-event` of the vault's events.
        assert_eq!(hex::encode(keccak(DEPOSIT_EVENT.as_bytes())), DEPOSIT_TOPIC);
        assert_eq!(hex::encode(keccak(RELEASED_EVENT.as_bytes())), RELEASED_TOPIC);
    }

    const DEPOSIT_TOPIC: &str = "ebbb1bbedecba7722abbe31d79ae8f88b12eb7ddaed411df62bd3aa41d3c266c";
    const RELEASED_TOPIC: &str = "9ec116c0da3dfff5745f4b0196636d2dc66a813d07c6a6fd119aae5a28b40993";

    #[test]
    fn config_defaults() {
        let cfg: BridgeConfig = serde_json::from_value(serde_json::json!({
            "tessarq_key_file": "bridge.enc.json", "eth_key_file": "eth.enc.json", "eth_rpc": "https://sepolia.base.org",
            "vault": format!("0x{}", "aa".repeat(20)), "from_block": 1, "state_file": "bridge-state.json"
        }))
        .unwrap();
        assert_eq!((cfg.eth_head.as_str(), cfg.confirmations, cfg.poll_secs), ("finalized", 0, 15));
        assert!(cfg.pause_on_mismatch);
    }
}
