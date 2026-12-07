//! `civ1`: Civ1 node and CLI.

use std::path::PathBuf;

use civ1_core::amm::SwapDirection;
use civ1_core::bridge::{BridgeProposal, EthAddress};
use civ1_core::chain::{NodeProof, ReceiptProof};
use civ1_core::crypto::{address_of, ctx, Address, Hash32, Keypair, PublicKey, Signature};
use civ1_core::economics::{self, Economics, UNIT};
use civ1_core::frx::{FrxProposal, Token};
use civ1_core::genesis::{Genesis, GenesisValidator};
use civ1_core::nexus::{BigiTelemetry, ConsentGateReceipt, EntityKind, InterfaceDirection, LigiTelemetry};
use civ1_core::pq_vault::{self, PqKemKeyFile, PqKemKeypair, PqSealedEnvelope};
use civ1_core::recogniser::FieldObservation;
use civ1_core::state::{Account, ChainParams, NodeView};
use civ1_core::thinline::{EvidenceLabel, ExperimentRecord};
use civ1_core::types::{
    evidence_hash, ContributionEvent, EnrollmentPayload, HeartbeatPayload, NodeClass, NodeHealth, ResourceClass, Transaction, TxPayload, UpgradePlan, Verdict,
};
use clap::{Parser, Subcommand};
use serde_json::Value;

use civ1_node::config::{self, load_genesis, KeyFile, NodeConfig, TimeoutConfig};
use civ1_node::node;

/// A device's signed enrollment, carried to the operator (`enroll-request` → `enroll-submit`).
#[derive(serde::Serialize, serde::Deserialize)]
struct EnrollRequest {
    payload: EnrollmentPayload,
    node_public_key: PublicKey,
    node_signature: Signature,
}

/// The software version and the highest protocol version this build implements.
fn version() -> &'static str {
    Box::leak(format!("{} (protocol {})", env!("CARGO_PKG_VERSION"), civ1_core::chain::PROTOCOL_VERSION).into_boxed_str())
}

#[derive(Parser)]
#[command(name = "civ1", version = version(), about = "Civ1: post-quantum BFT chain with native DePIN verification")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args)]
struct TxArgs {
    /// Node RPC endpoint.
    #[arg(long, default_value = "http://127.0.0.1:8650")]
    rpc: String,
    /// Sender key file.
    #[arg(long)]
    key: PathBuf,
    /// Fee in base units. Default: the minimum the chain requires for this transaction's size.
    #[arg(long)]
    fee: Option<u64>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Generate an ML-DSA-65 key file.
    Keygen {
        #[arg(long)]
        out: PathBuf,
        /// Encrypt the key file (password from CIV1_KEY_PASSWORD_FILE or CIV1_KEY_PASSWORD).
        #[arg(long)]
        encrypt: bool,
    },
    /// Write an encrypted copy of a plaintext key file (then securely delete the original).
    KeyEncrypt {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Write only the public half of a key file: what a validator sends the genesis coordinator.
    ExportPubkey {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Correct a key file written by an earlier build, so it names the address its key has now.
    /// Addresses changed with the rename of 2026-11-29; the key itself is unchanged, and no
    /// password is needed.
    KeyUpgrade {
        #[arg(long)]
        key: PathBuf,
    },
    /// Build a multi-machine genesis from validators' public keys (the canonical 1B CIV1 allocation).
    Genesis {
        #[arg(long)]
        chain_id: String,
        /// `NAME=FILE`, repeated: a validator and its exported public key (or key) file.
        #[arg(long = "validator", required = true)]
        validators: Vec<String>,
        /// Fee recipients JSON: `{"platform": R, "developers": [13 × R]}`, where each R is the
        /// file `export-pubkey` wrote for that recipient (`{"address": .., "public_key": ..}`).
        #[arg(long, required_unless_present = "generate_recipients", conflicts_with = "generate_recipients")]
        economics: Option<PathBuf>,
        /// Testnets only: generate the fee recipients' keys into this directory instead of taking
        /// them from `--economics`. Whoever holds the directory holds those accounts.
        #[arg(long)]
        generate_recipients: Option<PathBuf>,
        /// Accept recipients given as bare addresses in `--economics`. Nothing can check that a
        /// bare address belongs to a key, and a genesis allocation is permanent.
        #[arg(long)]
        unverified_recipients: bool,
        /// Optional faucet funded with the rest of the early-operators bucket (testnets): its
        /// exported public key or key file, or its address.
        #[arg(long)]
        faucet: Option<String>,
        #[arg(long, default_value_t = 3600)]
        min_upgrade_lead_blocks: u64,
        #[arg(long)]
        out: PathBuf,
    },
    /// Generate genesis, keys and configs for a local N-validator testnet.
    Testnet {
        #[arg(long, default_value_t = 4)]
        validators: usize,
        #[arg(long)]
        dir: PathBuf,
        #[arg(long, default_value = "civ1-local")]
        chain_id: String,
        #[arg(long, default_value_t = 26650)]
        base_p2p: u16,
        #[arg(long, default_value_t = 8650)]
        base_rpc: u16,
        /// Minimum blocks between scheduling an upgrade and its activation. Local testnets use a
        /// short lead so upgrades can be rehearsed; production genesis uses the default (3600).
        #[arg(long, default_value_t = 20)]
        min_upgrade_lead_blocks: u64,
        /// Fee recipients JSON, as for `genesis --economics`. Omit to generate fresh local keys
        /// under `<dir>/economics/`.
        #[arg(long)]
        economics: Option<PathBuf>,
        /// Accept recipients given as bare addresses in `--economics`.
        #[arg(long)]
        unverified_recipients: bool,
    },
    /// Run a node.
    Run {
        #[arg(long)]
        config: PathBuf,
        /// Test builds only: pretend this binary implements protocol versions up to N, to
        /// rehearse upgrades without a second release.
        #[cfg(debug_assertions)]
        #[arg(long, hide = true)]
        max_protocol_version: Option<u32>,
    },
    /// GET an RPC path, e.g. `status`, `block/3`, `contribution/<id>`.
    Get {
        #[arg(long, default_value = "http://127.0.0.1:8650")]
        rpc: String,
        path: String,
    },
    Transfer {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        to: String,
        #[arg(long)]
        amount: u64,
    },
    /// Send a bridged asset (protocol v3). Amounts are in the asset's base units.
    AssetTransfer {
        #[command(flatten)]
        tx: TxArgs,
        /// Asset id (`civ1 get assets`).
        #[arg(long)]
        asset: String,
        #[arg(long)]
        to: String,
        #[arg(long)]
        amount: u64,
    },
    /// Burn a bridged asset so the bridge committee releases it to an Ethereum address.
    Withdraw {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        asset: String,
        #[arg(long)]
        amount: u64,
        /// Ethereum address (0x…) to receive the tokens from the vault.
        #[arg(long)]
        eth_recipient: String,
    },
    /// Bridge committee members: confirm a vault deposit (minted once enough members confirm).
    ConfirmDeposit {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        asset: String,
        #[arg(long)]
        deposit_id: u64,
        #[arg(long)]
        to: String,
        #[arg(long)]
        amount: u64,
    },
    /// Bridge committee members: pause minting and withdrawing an asset.
    PauseAsset {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        asset: String,
    },
    /// Swap on an exchange pool (protocol v4). Every swap in a block fills at one price at the end of
    /// the block, or is refunded in full if it would get less than --min-out.
    Swap {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        asset: String,
        /// `civ1-for-asset` or `asset-for-civ1`.
        #[arg(long, value_parser = parse_direction)]
        direction: SwapDirection,
        #[arg(long)]
        amount_in: u64,
        /// Refund instead of filling below this. Default: the quote less --slippage-bps.
        #[arg(long)]
        min_out: Option<u64>,
        #[arg(long, default_value_t = 50)]
        slippage_bps: u64,
    },
    /// Deposit both sides into a pool at its current ratio (unused amounts stay with you).
    AddLiquidity {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        asset: String,
        #[arg(long)]
        civ1: u64,
        #[arg(long)]
        asset_amount: u64,
        #[arg(long, default_value_t = 0)]
        min_shares: u64,
    },
    /// Withdraw liquidity (always allowed, even when the pool is paused).
    RemoveLiquidity {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        asset: String,
        #[arg(long)]
        shares: u64,
        #[arg(long, default_value_t = 0)]
        min_civ1: u64,
        #[arg(long, default_value_t = 0)]
        min_asset: u64,
    },
    /// Trade any token for any other through the FRX router (protocol v5). CIV1 to an asset or back
    /// is one pool; asset to asset goes through CIV1, one leg per block. If the second leg can't
    /// fill, you receive the CIV1 from the first.
    RouteSwap {
        #[command(flatten)]
        tx: TxArgs,
        /// `civ1` or an asset id.
        #[arg(long)]
        input: Token,
        /// `civ1` or an asset id.
        #[arg(long)]
        output: Token,
        #[arg(long)]
        amount_in: u64,
        /// Refund instead of filling below this. Default: the quote less --slippage-bps.
        #[arg(long)]
        min_out: Option<u64>,
        #[arg(long, default_value_t = 50)]
        slippage_bps: u64,
    },
    /// Validators and bridge committee members: pause a pool at once (exits stay open).
    PausePool {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        asset: String,
    },
    /// Validators: vote for an FRX or country-registry proposal (a JSON file:
    /// `{"action": {"type": "set_pool_status", ...}, "nonce": 0}`).
    VoteFrx {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        proposal: PathBuf,
    },
    /// Validators: vote for a bridge proposal (a JSON file: `{"action": {...}, "nonce": 0}`).
    VoteBridge {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        proposal: PathBuf,
    },
    /// Enroll a DePIN node (sender = operator; node key co-signs).
    Enroll {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        node_key: PathBuf,
        #[arg(long)]
        resource: ResourceClass,
        #[arg(long)]
        capability: String,
        /// `centre`, `country`, `member` or `observer`.
        #[arg(long)]
        class: NodeClass,
        /// Mark a test or simulated node, so it's never presented as deployed capacity.
        #[arg(long)]
        simulated: bool,
    },
    /// On the device: sign an enrollment request with the node key, for the operator to submit
    /// with `enroll-submit`. The node key never leaves the device.
    EnrollRequest {
        #[arg(long)]
        node_key: PathBuf,
        /// The operator account that will submit the request (and may later revoke the node).
        #[arg(long)]
        operator: String,
        #[arg(long)]
        chain_id: String,
        #[arg(long)]
        resource: ResourceClass,
        #[arg(long)]
        capability: String,
        #[arg(long)]
        class: NodeClass,
        #[arg(long)]
        simulated: bool,
        #[arg(long)]
        out: PathBuf,
    },
    /// On the operator's machine: submit a device's signed enrollment request.
    EnrollSubmit {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        request: PathBuf,
    },
    Revoke {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        node: String,
    },
    /// Renew a node's lease with a node-signed heartbeat (sender only relays and pays the fee).
    Heartbeat {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        node_key: PathBuf,
        /// How long the node stays active without another heartbeat.
        #[arg(long, default_value_t = 60_000)]
        lease_ms: u64,
        /// `healthy` or `degraded`.
        #[arg(long, default_value = "healthy")]
        health: String,
    },
    /// Submit a node-signed contribution event (enters quarantine).
    Contribute {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        node_key: PathBuf,
        #[arg(long)]
        quantity: u64,
        #[arg(long)]
        unit: String,
        /// Raw evidence file; only its SHA3 commitment goes on-chain.
        #[arg(long)]
        evidence_file: PathBuf,
        /// JSON array of field samples (floats) for the on-chain recogniser.
        #[arg(long)]
        observation_file: Option<PathBuf>,
        #[arg(long, default_value_t = 1000)]
        duration_ms: u64,
    },
    /// Validator signal to schedule a protocol upgrade (or, with --cancel, to cancel the
    /// scheduled one). It takes effect when >2/3 of validator power signals the same target.
    SignalUpgrade {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long, required_unless_present = "cancel")]
        version: Option<u32>,
        #[arg(long, required_unless_present = "cancel")]
        height: Option<u64>,
        #[arg(long, conflicts_with_all = ["version", "height"])]
        cancel: bool,
    },
    /// Validator verdict on a quarantined contribution.
    Attest {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        event: String,
        #[arg(long)]
        verdict: String,
        #[arg(long)]
        label: String,
    },
    /// Anchor a Thin Line experiment record (JSON `ExperimentRecord`).
    Experiment {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        record_file: PathBuf,
    },
    /// Verify a contribution receipt as a light client: trusts only the genesis file.
    VerifyReceipt {
        #[arg(long, default_value = "http://127.0.0.1:8650")]
        rpc: String,
        #[arg(long)]
        genesis: PathBuf,
        #[arg(long)]
        event: String,
    },
    /// Fetch a node record's proof and verify it against your genesis file alone.
    VerifyNode {
        #[arg(long, default_value = "http://127.0.0.1:8650")]
        rpc: String,
        #[arg(long)]
        genesis: PathBuf,
        #[arg(long)]
        node: String,
    },
    /// Nexus of Unity: register an H/A/M/S entity identity on-chain.
    RegisterEntity {
        #[command(flatten)]
        tx: TxArgs,
        /// `human`, `agent`, `machine`, or `system`.
        #[arg(long)]
        kind: EntityKind,
        #[arg(long)]
        metadata_hash: Option<String>,
    },
    /// LIGI / ConsentGate: pre-approve a device sensor connection on-chain.
    ApproveSensor {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        node_id: String,
        #[arg(long)]
        device_id: String,
        #[arg(long, default_value = "linux")]
        device_platform: String,
        /// Comma-separated sensor types (e.g. `Light,Accelerometer,Gyroscope`).
        #[arg(long, default_value = "Light,Accelerometer,Gyroscope")]
        sensors: String,
        #[arg(long, default_value = "H2M")]
        interface: InterfaceDirection,
        #[arg(long, default_value = "sensor:connect")]
        scope: String,
        #[arg(long)]
        root_grant: Option<String>,
    },
    /// LIGI / Reality Verification: submit signed fixed-point telemetry from a JSON file.
    SubmitLigi {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        node_key: PathBuf,
        #[arg(long)]
        telemetry_file: PathBuf,
        #[arg(long)]
        gate_receipt: String,
    },
    /// Global Knowledge Ledger: anchor an immutable knowledge record on-chain.
    RecordKnowledge {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        domain: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        content_file: PathBuf,
        #[arg(long, default_value = "preliminary")]
        label: String,
        #[arg(long)]
        gate_receipt: Option<String>,
    },
    /// Verify `aegisnet-hsm` (PKCS#11 + ML-DSA-65 + SignedTimeline) in software or hardware HSM mode.
    HsmTest {
        #[arg(long)]
        pkcs11_lib: Option<PathBuf>,
        #[arg(long)]
        pin: Option<String>,
        #[arg(long)]
        key_label: Option<String>,
    },
    /// AegisNet ImmuneOS: restore an isolated node (validator, or operator with ConsentGate).
    UnisolateNode {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        node_id: String,
        #[arg(long)]
        reason: String,
    },
    /// BiGi v8.0.3 + M13: submit post-quantum signed BiGi telemetry (optionally hybridized with a LIGI record).
    SubmitBigi {
        #[command(flatten)]
        tx: TxArgs,
        #[arg(long)]
        node_key: PathBuf,
        #[arg(long)]
        telemetry_file: PathBuf,
        #[arg(long)]
        gate_receipt: String,
        #[arg(long)]
        ligi_record: Option<String>,
    },
    /// Post-Quantum Vault (FIPS 203 ML-KEM-768): generate an encapsulation/decapsulation key file.
    KemKeygen {
        #[arg(long)]
        out: PathBuf,
    },
    /// Post-Quantum Vault (ML-KEM-768 + ChaCha20-Poly1305): seal confidential BiGi/LIGI/Knowledge evidence.
    SealEvidence {
        /// Recipient ML-KEM-768 key file or 2368-char hex encapsulation key.
        #[arg(long)]
        recipient: String,
        /// Associated Data context string (e.g. `civ1/bigi/node-0`).
        #[arg(long, default_value = "civ1/pq-vault/v1")]
        aad: String,
        #[arg(long = "in")]
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Post-Quantum Vault (ML-KEM-768 + ChaCha20-Poly1305): open and verify a sealed evidence envelope.
    OpenEvidence {
        #[arg(long)]
        kem_key: PathBuf,
        #[arg(long, default_value = "civ1/pq-vault/v1")]
        aad: String,
        #[arg(long = "in")]
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
}

fn parse_enum<T: serde::de::DeserializeOwned>(s: &str, what: &str) -> Result<T, String> {
    serde_json::from_value(Value::String(s.to_string())).map_err(|_| format!("invalid {what} `{s}`"))
}

fn parse_direction(s: &str) -> Result<SwapDirection, String> {
    match s {
        "civ1-for-asset" => Ok(SwapDirection::Civ1ForAsset),
        "asset-for-civ1" => Ok(SwapDirection::AssetForCiv1),
        _ => Err("use civ1-for-asset or asset-for-civ1".into()),
    }
}

async fn get_json(rpc: &str, path: &str) -> Result<Value, String> {
    let url = format!("{}/{}", rpc.trim_end_matches('/'), path.trim_start_matches('/'));
    let resp = reqwest::get(&url).await.map_err(|e| format!("{url}: {e}"))?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.map_err(|e| format!("{url}: {e}"))?;
    if ok {
        Ok(v)
    } else {
        Err(format!("{url}: {v}"))
    }
}

async fn get_as<T: serde::de::DeserializeOwned>(rpc: &str, path: &str) -> Result<T, String> {
    serde_json::from_value(get_json(rpc, path).await?).map_err(|e| e.to_string())
}

async fn send(args: &TxArgs, payload: TxPayload) -> Result<Value, String> {
    let key = KeyFile::load(&args.key)?;
    let genesis: Genesis = get_as(&args.rpc, "genesis").await?;
    let acct: Account = get_as(&args.rpc, &format!("account/{}", key.address())).await?;
    let unsigned = Transaction { chain_id: genesis.chain_id, sender_public_key: key.public().clone(), nonce: acct.nonce, fee: args.fee.unwrap_or(0), payload };
    let tx = match args.fee {
        Some(_) => unsigned.sign(&key),
        None => {
            let version = civ1_node::client::fee_protocol_version(&get_json(&args.rpc, "status").await?);
            unsigned.sign_with_min_fee(&key, genesis.params.min_fee, version)
        }
    };
    let url = format!("{}/tx", args.rpc.trim_end_matches('/'));
    let resp = reqwest::Client::new().post(&url).json(&tx).send().await.map_err(|e| e.to_string())?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.map_err(|e| e.to_string())?;
    if ok {
        Ok(v)
    } else {
        Err(v.to_string())
    }
}

/// Fee recipients named at genesis (TOKENOMICS.md): one platform and 13 developer accounts.
#[derive(serde::Serialize, serde::Deserialize)]
struct Recipients {
    platform: Address,
    developers: Vec<Address>,
}

/// Each local validator gets this much for transaction fees, carved from the early-operators bucket.
const VALIDATOR_FEE_BALANCE: u64 = 1_000 * UNIT;

/// A recipient as written in the recipients file: what `export-pubkey` wrote for it, or a bare
/// address.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum RecipientEntry {
    Exported { address: Address, public_key: civ1_core::crypto::PublicKey },
    Bare(Address),
}

#[derive(serde::Deserialize)]
struct RecipientsFile {
    platform: RecipientEntry,
    developers: Vec<RecipientEntry>,
}

/// The fee recipients of a genesis. A genesis allocation can't be corrected afterwards, and an
/// address is only a hash: a mistyped one, or one derived before the address domain changed
/// (2026-11-29), belongs to no key, and what it is given is lost. So each recipient is given
/// with its public key, and its address must be the one derived from it. Bare addresses are
/// accepted only when `allow_unverified` says so.
fn load_recipients(path: &std::path::Path, allow_unverified: bool) -> Result<Recipients, String> {
    let at = |e: String| format!("{}: {e}", path.display());
    let file: RecipientsFile = serde_json::from_str(&std::fs::read_to_string(path).map_err(|e| at(e.to_string()))?).map_err(|e| at(e.to_string()))?;
    let resolve = |who: String, entry: RecipientEntry| -> Result<Address, String> {
        match entry {
            RecipientEntry::Exported { address, public_key } => {
                let derived = civ1_core::crypto::address_of(&public_key);
                if derived != address {
                    return Err(at(format!(
                        "{who}: address {address} is not the address of its public key ({derived}). Export it again with this build (`civ1 export-pubkey`)"
                    )));
                }
                Ok(derived)
            }
            RecipientEntry::Bare(address) if allow_unverified => Ok(address),
            RecipientEntry::Bare(address) => Err(at(format!(
                "{who} is given as a bare address ({address}), which can't be checked against a key, and a genesis allocation is permanent. \
                 Give each recipient as the file `civ1 export-pubkey` wrote for it, or pass --unverified-recipients to take the addresses as they are"
            ))),
        }
    };
    let platform = resolve("platform".into(), file.platform)?;
    let developers = file.developers.into_iter().enumerate().map(|(i, d)| resolve(format!("developer {}", i + 1), d)).collect::<Result<_, _>>()?;
    Ok(Recipients { platform, developers })
}

/// Fresh keys for the fee recipients, written as plaintext key files into `dir`: local networks
/// and testnets. The public halves are written as `economics.json`, in the form `--economics` takes.
fn generate_recipients(dir: &std::path::Path) -> Result<Recipients, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let export = |k: &Keypair| serde_json::json!({ "address": k.address(), "public_key": k.public() });
    let platform = Keypair::generate();
    KeyFile::save(&platform, &dir.join("platform.json"))?;
    let mut developers = Vec::new();
    let mut exported = Vec::new();
    for i in 1..=economics::DEVELOPER_COUNT {
        let k = Keypair::generate();
        KeyFile::save(&k, &dir.join(format!("developer-{i:02}.json")))?;
        developers.push(k.address());
        exported.push(export(&k));
    }
    let file = serde_json::json!({ "platform": export(&platform), "developers": exported });
    std::fs::write(dir.join("economics.json"), serde_json::to_string_pretty(&file).unwrap()).map_err(|e| e.to_string())?;
    Ok(Recipients { platform: platform.address(), developers })
}

/// A faucet named on the command line: an exported public key or key file (the address is derived
/// from the key), or an address, taken as it is.
fn faucet_address(arg: &str) -> Result<Address, String> {
    if arg.len() == 64 && arg.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Hash32::from_hex(arg);
    }
    #[derive(serde::Deserialize)]
    struct Public {
        public_key: civ1_core::crypto::PublicKey,
    }
    let text = std::fs::read_to_string(arg).map_err(|e| format!("--faucet {arg}: not an address, and not a readable file ({e})"))?;
    let p: Public = serde_json::from_str(&text).map_err(|e| format!("--faucet {arg}: {e}"))?;
    Ok(civ1_core::crypto::address_of(&p.public_key))
}

/// The canonical 1B CIV1 genesis: validators get fee balances from the early-operators bucket, and
/// an optional faucet gets the rest of that bucket (testnets). Returns the faucet's balance.
fn build_genesis(
    chain_id: String,
    genesis_time_ms: u64,
    validators: &[(String, civ1_core::crypto::PublicKey)],
    recipients: Recipients,
    faucet: Option<Address>,
    min_upgrade_lead_blocks: u64,
) -> Result<(Genesis, u64), String> {
    if validators.is_empty() {
        return Err("need at least one validator".into());
    }
    let mut accounts = economics::genesis_allocation(genesis_time_ms, recipients.platform, &recipients.developers);
    for (_, pk) in validators {
        economics::carve(&mut accounts, economics::early_operators(), civ1_core::crypto::address_of(pk), VALIDATOR_FEE_BALANCE)?;
    }
    let rest = accounts.iter().find(|a| a.address == economics::early_operators()).map_or(0, |a| a.balance);
    if let Some(f) = faucet {
        economics::carve(&mut accounts, economics::early_operators(), f, rest)?;
    }
    let economics = Economics { platform: recipients.platform, developers: recipients.developers, ..Economics::default() };
    economics.validate()?;
    let genesis = Genesis {
        chain_id,
        genesis_time_ms,
        validators: validators.iter().map(|(name, pk)| GenesisValidator { name: name.clone(), public_key: pk.clone(), power: 10 }).collect(),
        accounts,
        params: ChainParams { min_upgrade_lead_blocks, economics, ..ChainParams::default() },
    };
    civ1_core::state::State::from_genesis(&genesis)?; // the same checks every node will run
    Ok((genesis, if faucet.is_some() { rest } else { 0 }))
}

#[allow(clippy::too_many_arguments)]
fn testnet(
    n: usize,
    dir: PathBuf,
    chain_id: String,
    base_p2p: u16,
    base_rpc: u16,
    min_upgrade_lead_blocks: u64,
    economics_file: Option<PathBuf>,
    unverified_recipients: bool,
) -> Result<(), String> {
    if n == 0 {
        return Err("need at least one validator".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let recipients: Recipients = match economics_file {
        Some(p) => load_recipients(&p, unverified_recipients)?,
        None => generate_recipients(&dir.join("economics"))?,
    };
    let keys: Vec<Keypair> = (0..n).map(|_| Keypair::generate()).collect();
    let faucet = Keypair::generate();
    KeyFile::save(&faucet, &dir.join("faucet.json"))?;

    // For a local network the faucet takes the rest of the early-operators bucket (unlocked).
    let vals: Vec<(String, civ1_core::crypto::PublicKey)> = keys.iter().enumerate().map(|(i, k)| (format!("node{i}"), k.public().clone())).collect();
    let (genesis, rest) = build_genesis(chain_id, node::now_ms(), &vals, recipients, Some(faucet.address()), min_upgrade_lead_blocks)?;
    std::fs::write(dir.join("genesis.json"), serde_json::to_string_pretty(&genesis).unwrap()).map_err(|e| e.to_string())?;
    let p2p = |i: usize| format!("127.0.0.1:{}", base_p2p as usize + i);
    for (i, k) in keys.iter().enumerate() {
        let nd = dir.join(format!("node{i}"));
        std::fs::create_dir_all(&nd).map_err(|e| e.to_string())?;
        KeyFile::save(k, &nd.join("key.json"))?;
        let cfg = NodeConfig {
            name: format!("node{i}"),
            key_file: Some("key.json".into()),
            genesis_file: "../genesis.json".into(),
            data_dir: "data".into(),
            p2p_listen: p2p(i),
            rpc_listen: format!("127.0.0.1:{}", base_rpc as usize + i),
            peers: (0..n).filter(|j| *j != i).map(|j| format!("{}@{}", keys[j].address(), p2p(j))).collect(),
            timeouts: TimeoutConfig { propose_ms: 2000, prevote_ms: 500, precommit_ms: 500, round_delta_ms: 500, commit_ms: 500 },
            peer_policy: Default::default(),
            trusted_peers: Vec::new(),
            key_password_file: None,
            snapshot_interval_blocks: config::DEFAULT_SNAPSHOT_INTERVAL,
            blocks_in_memory: config::DEFAULT_BLOCKS_IN_MEMORY,
            trust_forwarded_for: false,
        };
        std::fs::write(nd.join("config.json"), serde_json::to_string_pretty(&cfg).unwrap()).map_err(|e| e.to_string())?;
    }
    println!("testnet `{}` with {n} validators written to {}", genesis.chain_id, dir.display());
    println!("genesis hash {}", genesis.hash());
    println!("faucet {} ({} CIV1)", faucet.address(), rest / UNIT);
    Ok(())
}

async fn real_main() -> Result<(), String> {
    match Cli::parse().cmd {
        Cmd::Keygen { out, encrypt } => {
            let k = Keypair::generate();
            if encrypt {
                let password = config::password_from_env()?.ok_or("--encrypt needs CIV1_KEY_PASSWORD_FILE or CIV1_KEY_PASSWORD")?;
                KeyFile::encrypted(&k, &password)?.write(&out)?;
            } else {
                KeyFile::save(&k, &out)?;
            }
            println!("{}", k.address());
        }
        Cmd::KeyEncrypt { key, out } => {
            let k = KeyFile::read(&key)?.unlock(None).map_err(|e| format!("{}: {e} (expected a plaintext key file)", key.display()))?;
            let password = config::password_from_env()?.ok_or("set CIV1_KEY_PASSWORD_FILE or CIV1_KEY_PASSWORD")?;
            KeyFile::encrypted(&k, &password)?.write(&out)?;
            KeyFile::read(&out)?.unlock(Some(&password))?; // round-trip check before the user deletes the original
            println!("encrypted key for {} written to {}; now securely delete {}", k.address(), out.display(), key.display());
        }
        Cmd::ExportPubkey { key, out } => {
            // The address is derived here, not copied from the key file.
            let kf = KeyFile::read(&key)?;
            let address = kf.derived_address();
            let public = serde_json::json!({ "address": address, "public_key": kf.public_key });
            std::fs::write(&out, serde_json::to_string_pretty(&public).unwrap()).map_err(|e| e.to_string())?;
            println!("{address}");
        }
        Cmd::KeyUpgrade { key } => {
            let mut kf = KeyFile::read_unchecked(&key)?;
            let current = kf.derived_address().to_hex();
            if kf.address == current {
                println!("{current}  (already current; {} is unchanged)", key.display());
            } else {
                let was = std::mem::replace(&mut kf.address, current.clone());
                kf.write(&key)?;
                KeyFile::read(&key)?; // what was written passes the check every command makes
                println!("{current}  (was {was}: that address belongs to no key on this chain, so send nothing to it)");
            }
        }
        Cmd::Genesis { chain_id, validators, economics, generate_recipients: generate_dir, unverified_recipients, faucet, min_upgrade_lead_blocks, out } => {
            let mut vals = Vec::new();
            for v in &validators {
                let (name, file) = v.split_once('=').ok_or(format!("--validator `{v}`: expected NAME=FILE"))?;
                #[derive(serde::Deserialize)]
                struct Public {
                    public_key: civ1_core::crypto::PublicKey,
                }
                let p: Public =
                    serde_json::from_str(&std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?).map_err(|e| format!("{file}: {e}"))?;
                vals.push((name.to_string(), p.public_key));
            }
            let recipients = match (&economics, &generate_dir) {
                (Some(file), _) => load_recipients(file, unverified_recipients)?,
                (None, Some(dir)) => generate_recipients(dir)?,
                (None, None) => unreachable!("clap requires one of them"),
            };
            let faucet = faucet.as_deref().map(faucet_address).transpose()?;
            let (genesis, faucet_balance) = build_genesis(chain_id, node::now_ms(), &vals, recipients, faucet, min_upgrade_lead_blocks)?;
            std::fs::write(&out, serde_json::to_string_pretty(&genesis).unwrap()).map_err(|e| e.to_string())?;
            println!("genesis `{}` with {} validators written to {}", genesis.chain_id, vals.len(), out.display());
            println!("genesis hash {}  (every operator must verify this)", genesis.hash());
            if let Some(f) = faucet {
                println!("faucet {f} ({} CIV1)", faucet_balance / UNIT);
            }
            if let Some(dir) = generate_dir {
                println!("fee recipients' keys generated in {}: testnets only", dir.display());
            }
        }
        Cmd::Testnet { validators, dir, chain_id, base_p2p, base_rpc, min_upgrade_lead_blocks, economics, unverified_recipients } => {
            testnet(validators, dir, chain_id, base_p2p, base_rpc, min_upgrade_lead_blocks, economics, unverified_recipients)?
        }
        #[cfg(debug_assertions)]
        Cmd::Run { config, max_protocol_version } => node::run(config, max_protocol_version).await?,
        #[cfg(not(debug_assertions))]
        Cmd::Run { config } => node::run(config, None).await?,
        Cmd::Get { rpc, path } => println!("{}", serde_json::to_string_pretty(&get_json(&rpc, &path).await?).unwrap()),
        Cmd::Transfer { tx, to, amount } => {
            let to = Hash32::from_hex(&to)?;
            println!("{}", send(&tx, TxPayload::Transfer { to, amount }).await?);
        }
        Cmd::AssetTransfer { tx, asset, to, amount } => {
            let payload = TxPayload::TransferAsset { asset: Hash32::from_hex(&asset)?, to: Hash32::from_hex(&to)?, amount };
            println!("{}", send(&tx, payload).await?);
        }
        Cmd::Withdraw { tx, asset, amount, eth_recipient } => {
            let payload = TxPayload::Withdraw { asset: Hash32::from_hex(&asset)?, amount, eth_recipient: EthAddress::from_hex(&eth_recipient)? };
            println!("{}", send(&tx, payload).await?);
        }
        Cmd::ConfirmDeposit { tx, asset, deposit_id, to, amount } => {
            let payload = TxPayload::ConfirmDeposit { asset: Hash32::from_hex(&asset)?, deposit_id, to: Hash32::from_hex(&to)?, amount };
            println!("{}", send(&tx, payload).await?);
        }
        Cmd::PauseAsset { tx, asset } => {
            println!("{}", send(&tx, TxPayload::PauseAsset { asset: Hash32::from_hex(&asset)? }).await?);
        }
        Cmd::Swap { tx, asset, direction, amount_in, min_out, slippage_bps } => {
            let min_out = match min_out {
                Some(m) => m,
                None => {
                    let d = match direction {
                        SwapDirection::Civ1ForAsset => "civ1_for_asset",
                        SwapDirection::AssetForCiv1 => "asset_for_civ1",
                    };
                    let q = get_json(&tx.rpc, &format!("pool/{asset}/quote?direction={d}&amount_in={amount_in}")).await?;
                    let out = q["amount_out"].as_u64().ok_or("quote has no amount_out")?;
                    (out as u128 * 10_000u128.saturating_sub(slippage_bps as u128) / 10_000) as u64
                }
            };
            let height = get_json(&tx.rpc, "status").await?["height"].as_u64().unwrap_or(0);
            let payload = TxPayload::Swap { asset: Hash32::from_hex(&asset)?, direction, amount_in, min_out, expires_at_height: height + 20 };
            println!("min_out {min_out}");
            println!("{}", send(&tx, payload).await?);
        }
        Cmd::AddLiquidity { tx, asset, civ1, asset_amount, min_shares } => {
            println!("{}", send(&tx, TxPayload::AddLiquidity { asset: Hash32::from_hex(&asset)?, civ1, asset_amount, min_shares }).await?);
        }
        Cmd::RemoveLiquidity { tx, asset, shares, min_civ1, min_asset } => {
            println!("{}", send(&tx, TxPayload::RemoveLiquidity { asset: Hash32::from_hex(&asset)?, shares, min_civ1, min_asset }).await?);
        }
        Cmd::RouteSwap { tx, input, output, amount_in, min_out, slippage_bps } => {
            let token = |t: &Token| match t {
                Token::Civ1 => "civ1".to_string(),
                Token::Asset(a) => a.to_hex(),
            };
            let min_out = match min_out {
                Some(m) => m,
                None => {
                    let q = get_json(&tx.rpc, &format!("frx/quote?input={}&output={}&amount_in={amount_in}", token(&input), token(&output))).await?;
                    let out = q["amount_out"].as_u64().ok_or("quote has no amount_out")?;
                    (out as u128 * 10_000u128.saturating_sub(slippage_bps as u128) / 10_000) as u64
                }
            };
            let height = get_json(&tx.rpc, "status").await?["height"].as_u64().unwrap_or(0);
            let payload = TxPayload::RouteSwap { input, output, amount_in, min_out, expires_at_height: height + 20 };
            println!("min_out {min_out}");
            println!("{}", send(&tx, payload).await?);
        }
        Cmd::PausePool { tx, asset } => {
            println!("{}", send(&tx, TxPayload::PausePool { asset: Hash32::from_hex(&asset)? }).await?);
        }
        Cmd::VoteFrx { tx, proposal } => {
            let text = std::fs::read_to_string(&proposal).map_err(|e| format!("{}: {e}", proposal.display()))?;
            let proposal: FrxProposal = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", proposal.display()))?;
            println!("proposal {}", proposal.id());
            println!("{}", send(&tx, TxPayload::VoteFrx { proposal }).await?);
        }
        Cmd::VoteBridge { tx, proposal } => {
            let text = std::fs::read_to_string(&proposal).map_err(|e| format!("{}: {e}", proposal.display()))?;
            let proposal: BridgeProposal = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", proposal.display()))?;
            println!("proposal {}", proposal.id());
            println!("{}", send(&tx, TxPayload::VoteBridge { proposal }).await?);
        }
        Cmd::Enroll { tx, node_key, resource, capability, class, simulated } => {
            let node = KeyFile::load(&node_key)?;
            let operator = KeyFile::load(&tx.key)?;
            let genesis: Genesis = get_as(&tx.rpc, "genesis").await?;
            let p = EnrollmentPayload {
                chain_id: genesis.chain_id,
                operator: operator.address(),
                node_id: node.address(),
                resource,
                capability: capability.clone(),
                node_class: class,
                simulated,
            };
            let node_signature = p.sign_by_node(&node);
            let payload = TxPayload::EnrollNode { node_public_key: node.public().clone(), resource, capability, node_class: class, simulated, node_signature };
            println!("{}", send(&tx, payload).await?);
            println!("node_id {}", node.address());
        }
        Cmd::EnrollRequest { node_key, operator, chain_id, resource, capability, class, simulated, out } => {
            let node = KeyFile::load(&node_key)?;
            let p = EnrollmentPayload {
                chain_id,
                operator: Hash32::from_hex(&operator)?,
                node_id: node.address(),
                resource,
                capability,
                node_class: class,
                simulated,
            };
            let req = EnrollRequest { node_signature: p.sign_by_node(&node), node_public_key: node.public().clone(), payload: p };
            std::fs::write(&out, serde_json::to_string_pretty(&req).unwrap()).map_err(|e| format!("{}: {e}", out.display()))?;
            println!("enrollment request for node {} written to {}", node.address(), out.display());
        }
        Cmd::EnrollSubmit { tx, request } => {
            let text = std::fs::read_to_string(&request).map_err(|e| format!("{}: {e}", request.display()))?;
            let req: EnrollRequest = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", request.display()))?;
            let operator = KeyFile::load(&tx.key)?;
            let genesis: Genesis = get_as(&tx.rpc, "genesis").await?;
            let p = &req.payload;
            if p.operator != operator.address() {
                return Err(format!("the request names operator {}, but --key is {}", p.operator, operator.address()));
            }
            if p.chain_id != genesis.chain_id {
                return Err(format!("the request is for chain {:?}, but the RPC serves {:?}", p.chain_id, genesis.chain_id));
            }
            if address_of(&req.node_public_key) != p.node_id
                || !civ1_core::crypto::verify(&req.node_public_key, ctx::ENROLL, &borsh::to_vec(p).unwrap(), &req.node_signature)
            {
                return Err("the request's node signature is invalid".into());
            }
            let payload = TxPayload::EnrollNode {
                node_public_key: req.node_public_key.clone(),
                resource: p.resource,
                capability: p.capability.clone(),
                node_class: p.node_class,
                simulated: p.simulated,
                node_signature: req.node_signature.clone(),
            };
            println!("{}", send(&tx, payload).await?);
            println!("node_id {}", p.node_id);
        }
        Cmd::Revoke { tx, node } => println!("{}", send(&tx, TxPayload::RevokeNode { node_id: Hash32::from_hex(&node)? }).await?),
        Cmd::Heartbeat { tx, node_key, lease_ms, health } => {
            let node = KeyFile::load(&node_key)?;
            let health: NodeHealth = parse_enum(&health, "health")?;
            let genesis: Genesis = get_as(&tx.rpc, "genesis").await?;
            let rec: NodeView = get_as(&tx.rpc, &format!("node/{}", node.address())).await?;
            let heartbeat = HeartbeatPayload {
                chain_id: genesis.chain_id,
                node_id: node.address(),
                sequence: rec.heartbeat_sequence + 1,
                timestamp_ms: node::now_ms(),
                lease_duration_ms: lease_ms,
                health,
            };
            let node_signature = heartbeat.sign(&node);
            println!("{}", send(&tx, TxPayload::Heartbeat { heartbeat, node_signature }).await?);
        }
        Cmd::Contribute { tx, node_key, quantity, unit, evidence_file, observation_file, duration_ms } => {
            let node = KeyFile::load(&node_key)?;
            let genesis: Genesis = get_as(&tx.rpc, "genesis").await?;
            let rec: NodeView = get_as(&tx.rpc, &format!("node/{}", node.address())).await?;
            let evidence = std::fs::read(&evidence_file).map_err(|e| format!("{}: {e}", evidence_file.display()))?;
            let observation = match observation_file {
                Some(p) => {
                    let vals: Vec<f64> = serde_json::from_str(&std::fs::read_to_string(&p).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                    Some(FieldObservation { values: vals.iter().map(|v| (v * 1e6).round() as i64).collect() })
                }
                None => None,
            };
            let end = node::now_ms();
            let event = ContributionEvent {
                node_id: node.address(),
                sequence: rec.last_sequence + 1,
                resource: rec.resource,
                started_at_ms: end.saturating_sub(duration_ms),
                ended_at_ms: end,
                quantity,
                unit,
                evidence_hash: evidence_hash(&evidence),
                policy_version: genesis.params.policy_version,
                observation,
            };
            let id = event.id(&genesis.chain_id);
            let node_signature = event.sign(&genesis.chain_id, &node);
            println!("{}", send(&tx, TxPayload::SubmitContribution { event, node_signature }).await?);
            println!("event_id {id}");
        }
        Cmd::SignalUpgrade { tx, version, height, cancel } => {
            let plan = match (cancel, version, height) {
                (true, _, _) => None,
                (false, Some(version), Some(activation_height)) => Some(UpgradePlan { version, activation_height }),
                _ => return Err("give --version and --height, or --cancel".into()),
            };
            println!("{}", send(&tx, TxPayload::SignalUpgrade { plan }).await?);
        }
        Cmd::Attest { tx, event, verdict, label } => {
            let verdict: Verdict = parse_enum(&verdict, "verdict")?;
            let label: EvidenceLabel = parse_enum(&label, "label")?;
            println!("{}", send(&tx, TxPayload::Attest { event_id: Hash32::from_hex(&event)?, verdict, label }).await?);
        }
        Cmd::Experiment { tx, record_file } => {
            let record: ExperimentRecord =
                serde_json::from_str(&std::fs::read_to_string(&record_file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            println!("{}", send(&tx, TxPayload::RecordExperiment { record }).await?);
        }
        Cmd::VerifyReceipt { rpc, genesis, event } => {
            let g = load_genesis(&genesis)?;
            let proof: ReceiptProof = get_as(&rpc, &format!("receipt/{event}")).await?;
            proof.verify(&g).map_err(|e| format!("RECEIPT INVALID: {e}"))?;
            let r = &proof.record;
            println!(
                "receipt VALID: finalised at height {} by {} of {} validator signatures",
                proof.header.height,
                proof.cert.precommits.len(),
                g.validators.len()
            );
            println!("status {:?}, label {:?}, reward {}, attestations {}", r.status, r.final_label, r.reward, r.attestations.len());
        }
        Cmd::VerifyNode { rpc, genesis, node } => {
            let g = load_genesis(&genesis)?;
            let proof: NodeProof = get_as(&rpc, &format!("node/{node}/proof")).await?;
            proof.verify(&g).map_err(|e| format!("NODE RECORD INVALID: {e}"))?;
            let r = &proof.record;
            println!("node record VALID at height {} ({} of {} validator signatures)", proof.header.height, proof.cert.precommits.len(), g.validators.len());
            println!(
                "class {:?}{}, status {:?} at block time {}, heartbeat {} (receipt {}), enrolled at height {}",
                r.node_class,
                if r.simulated { " (simulated)" } else { "" },
                r.status_at(proof.header.time_ms),
                proof.header.time_ms,
                r.heartbeat_sequence,
                r.last_heartbeat_receipt.map_or("none".into(), |h| h.to_string()),
                r.enrolled_height
            );
        }
        Cmd::RegisterEntity { tx, kind, metadata_hash } => {
            let mh = match metadata_hash {
                Some(h) => Hash32::from_hex(&h)?,
                None => Hash32::ZERO,
            };
            println!("{}", send(&tx, TxPayload::RegisterEntity { kind, metadata_hash: mh }).await?);
        }
        Cmd::ApproveSensor { tx, node_id, device_id, device_platform, sensors, interface, scope, root_grant } => {
            let operator = KeyFile::load(&tx.key)?;
            let node_addr = Hash32::from_hex(&node_id)?;
            let root_grant_hash = match root_grant {
                Some(h) => Some(Hash32::from_hex(&h)?),
                None => None,
            };
            let gate = ConsentGateReceipt::issue(&operator, interface, node_addr, scope, 0, root_grant_hash);
            let receipt_id = gate.receipt_hash;
            let sensor_types: Vec<String> = sensors.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            println!("{}", send(&tx, TxPayload::ApproveSensorConnection { node_id: node_addr, device_id, device_platform, sensor_types, gate },).await?);
            println!("gate_receipt_id {receipt_id}");
        }
        Cmd::SubmitLigi { tx, node_key, telemetry_file, gate_receipt } => {
            let node = KeyFile::load(&node_key)?;
            let mut telemetry: LigiTelemetry =
                serde_json::from_str(&std::fs::read_to_string(&telemetry_file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            telemetry.state_hash = telemetry.compute_state_hash();
            let node_signature = telemetry.sign(&node);
            let gate_receipt_id = Hash32::from_hex(&gate_receipt)?;
            println!("{}", send(&tx, TxPayload::SubmitLigiTelemetry { node_id: node.address(), telemetry, gate_receipt_id, node_signature },).await?);
        }
        Cmd::RecordKnowledge { tx, domain, title, content_file, label, gate_receipt } => {
            let bytes = std::fs::read(&content_file).map_err(|e| format!("{}: {e}", content_file.display()))?;
            let content_hash = civ1_core::crypto::hash(b"civ1/knowledge/content/v1", &bytes);
            let record_id = civ1_core::crypto::hash_borsh(b"civ1/knowledge/id/v1", &(&domain, &title, content_hash));
            let label: EvidenceLabel = parse_enum(&label, "label")?;
            let gate_receipt_id = match gate_receipt {
                Some(h) => Some(Hash32::from_hex(&h)?),
                None => None,
            };
            println!("{}", send(&tx, TxPayload::RecordKnowledge { record_id, content_hash, domain, title, label, gate_receipt_id }).await?);
            println!("record_id {record_id}");
        }
        Cmd::HsmTest { pkcs11_lib, pin, key_label } => {
            let mut bridge = civ1_node::hsm::HsmAuditBridge::new(pkcs11_lib.as_deref(), pin.as_deref(), key_label.as_deref())?;
            let ev = bridge.sign_and_record(aegisnet_hsm::Channel::A2m, b"civ1-hsm-selftest")?;
            bridge.verify_timeline()?;
            println!("{}", serde_json::to_string_pretty(&ev).map_err(|e| e.to_string())?);
        }
        Cmd::UnisolateNode { tx, node_id, reason } => {
            let operator = KeyFile::load(&tx.key)?;
            let node_addr = Hash32::from_hex(&node_id)?;
            let gate = ConsentGateReceipt::issue(&operator, InterfaceDirection::H2M, node_addr, "immune:unisolate", 0, None);
            println!("{}", send(&tx, TxPayload::UnisolateNode { node_id: node_addr, reason, gate: Some(gate) }).await?);
        }
        Cmd::SubmitBigi { tx, node_key, telemetry_file, gate_receipt, ligi_record } => {
            let node = KeyFile::load(&node_key)?;
            let mut telemetry: BigiTelemetry =
                serde_json::from_str(&std::fs::read_to_string(&telemetry_file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            telemetry.state_hash = telemetry.compute_state_hash();
            let node_signature = telemetry.sign(&node);
            let gate_receipt_id = Hash32::from_hex(&gate_receipt)?;
            let ligi_record_id = match ligi_record {
                Some(h) => Some(Hash32::from_hex(&h)?),
                None => None,
            };
            println!(
                "{}",
                send(&tx, TxPayload::SubmitBigiTelemetry { node_id: node.address(), telemetry, ligi_record_id, gate_receipt_id, node_signature },).await?
            );
        }
        Cmd::KemKeygen { out } => {
            let kp = PqKemKeypair::generate()?;
            let kf = PqKemKeyFile::from_keypair(&kp);
            std::fs::write(&out, serde_json::to_string_pretty(&kf).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", out.display()))?;
            println!("{}", kf.encapsulation_key_hex);
        }
        Cmd::SealEvidence { recipient, aad, input, out } => {
            let ek_bytes = if std::path::Path::new(&recipient).exists() {
                let kf: PqKemKeyFile = serde_json::from_str(&std::fs::read_to_string(&recipient).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                hex::decode(kf.encapsulation_key_hex.trim()).map_err(|e| format!("invalid ek hex: {e}"))?
            } else {
                hex::decode(recipient.trim()).map_err(|e| format!("invalid recipient ek hex: {e}"))?
            };
            let plaintext = std::fs::read(&input).map_err(|e| format!("{}: {e}", input.display()))?;
            let env = pq_vault::seal_evidence(&ek_bytes, aad.as_bytes(), &plaintext)?;
            let pc = env.plaintext_commitment;
            let ec = env.envelope_commitment();
            std::fs::write(&out, serde_json::to_string_pretty(&env).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", out.display()))?;
            println!("plaintext_commitment {pc}");
            println!("envelope_commitment {ec}");
        }
        Cmd::OpenEvidence { kem_key, aad, input, out } => {
            let kf: PqKemKeyFile = serde_json::from_str(&std::fs::read_to_string(&kem_key).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            let kp = kf.to_keypair()?;
            let env: PqSealedEnvelope = serde_json::from_str(&std::fs::read_to_string(&input).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            let plaintext = pq_vault::open_evidence(&kp, aad.as_bytes(), &env)?;
            std::fs::write(&out, &plaintext).map_err(|e| format!("{}: {e}", out.display()))?;
            println!("verified plaintext_commitment {}", env.plaintext_commitment);
        }
    }
    Ok(())
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    // Parsing and the future of every subcommand together outgrow the 1 MB main-thread stack
    // Windows gives unoptimised builds (boxing the future was no longer enough), so the runtime
    // runs on a thread with a larger one.
    let worker = std::thread::Builder::new()
        .name("civ1-main".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(|| tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?.block_on(Box::pin(real_main())))
        .expect("spawn the main thread");
    if let Err(e) = worker.join().unwrap_or_else(|_| Err("panicked".into())) {
        eprintln!("error: {e}");
        // 3 = halted for a protocol upgrade: supervisors must not restart it (systemd:
        // RestartPreventExitStatus=3) until the operator installs the new release.
        std::process::exit(if e.starts_with(node::UPGRADE_HALT) { 3 } else { 1 });
    }
}
