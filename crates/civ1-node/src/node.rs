//! Validator runtime: TCP peer mesh, consensus event loop, gossip, catch-up sync, persistence.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use borsh::{BorshDeserialize, BorshSerialize};
use civ1_core::chain::{Chain, FinalizedBlock};
use civ1_core::consensus::{Engine, Message, Output, Proposal, Step};
use civ1_core::crypto::{random_bytes, Address, Hash32, Keypair, PublicKey, Signature};
use civ1_core::state::TxError;
use civ1_core::types::SignedTx;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

use crate::compact::{CompactProposal, Reassembler, Received, MAX_FETCH};
use crate::config::{load_genesis, KeyFile, NodeConfig};
use crate::handshake::{self, PeerAddr, PeerPolicy, P2P_VERSION};
use crate::store::{self, BlockIndex, BlockStore};

const MAX_FRAME: usize = 32 * 1024 * 1024;
const SYNC_BATCH: u64 = 50;
/// Error prefix for a clean halt at a protocol upgrade (the binary exits with status 3).
pub const UPGRADE_HALT: &str = "halted for protocol upgrade";
/// Sync replies stop adding blocks past this size, so a batch always fits in one frame.
const SYNC_MAX_BYTES: usize = 8 * 1024 * 1024;
/// A peer must complete the handshake within this time.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Per-connection budget per second; a peer that exceeds it is disconnected.
const MAX_MSGS_PER_SEC: u64 = 20_000;
const MAX_BYTES_PER_SEC: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub enum NetMsg {
    Hello {
        chain_id: String,
        genesis_hash: Hash32,
        node: String,
        p2p_version: u32,
        nonce: [u8; 32],
        public_key: Option<PublicKey>,
    },
    Consensus(Message),
    Tx(SignedTx),
    Status {
        height: u64,
    },
    SyncRequest {
        from: u64,
    },
    SyncResponse {
        blocks: Vec<FinalizedBlock>,
    },
    /// Handshake proof: our signature over both sessions' nonces (see `handshake`).
    Auth {
        signature: Option<Signature>,
    },
    /// A block proposal with transaction hashes instead of transactions (see `compact`).
    CompactProposal(CompactProposal),
    /// Ask the sender of a compact proposal for the transactions we don't have.
    GetTxs {
        hashes: Vec<Hash32>,
    },
    Txs {
        txs: Vec<SignedTx>,
    },
}

/// Proposal propagation counters, reported by `/status`.
#[derive(Default)]
pub struct Propagation {
    /// Bytes of compact proposals sent (summed over peers)...
    pub compact_bytes_sent: AtomicU64,
    /// ...and what the same sends would have cost as full proposals.
    pub full_bytes_equivalent: AtomicU64,
    /// Proposals rebuilt entirely from the local mempool or known blocks.
    pub rebuilt_locally: AtomicU64,
    /// Proposals that needed a transaction fetch, and the transactions fetched.
    pub rebuilt_after_fetch: AtomicU64,
    pub txs_fetched: AtomicU64,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

/// State shared with the RPC server.
pub struct Shared {
    pub chain: RwLock<Chain>,
    pub consensus: Mutex<String>,
    /// The round the consensus engine is in for the next block (for `/metrics`).
    pub round: AtomicU64,
    pub peers: AtomicU64,
    pub validator: Option<Address>,
    pub events: mpsc::UnboundedSender<Event>,
    pub propagation: Propagation,
    /// The on-disk block log, for blocks no longer held in memory.
    pub blocks: Arc<BlockIndex>,
}

impl Shared {
    /// Any finalised block: from memory if recent, otherwise from the block log.
    pub fn block(&self, height: u64) -> Option<FinalizedBlock> {
        if let Some(fb) = self.chain.read().unwrap().block(height) {
            return Some(fb.clone());
        }
        self.blocks.read(height).unwrap_or_else(|e| {
            warn!(height, "cannot read block from the log: {e}");
            None
        })
    }
}

pub enum Event {
    Net { conn: u64, msg: NetMsg },
    Connected { conn: u64, tx: mpsc::UnboundedSender<NetMsg> },
    Disconnected { conn: u64 },
    Timeout { height: u64, round: u32, step: Step },
    SubmitTx { tx: SignedTx, reply: oneshot::Sender<Result<Hash32, String>> },
    Gossip,
    StatusTick,
}

async fn read_frame(s: &mut (impl AsyncReadExt + Unpin)) -> std::io::Result<(NetMsg, usize)> {
    let len = s.read_u32_le().await? as usize;
    if len > MAX_FRAME {
        return Err(std::io::Error::other("frame too large"));
    }
    let mut buf = vec![0u8; len];
    s.read_exact(&mut buf).await?;
    borsh::from_slice(&buf).map(|m| (m, len)).map_err(std::io::Error::other)
}

async fn read_handshake_frame(s: &mut (impl AsyncReadExt + Unpin)) -> Result<NetMsg, String> {
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, read_frame(s)).await {
        Ok(Ok((m, _))) => Ok(m),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("handshake timed out".into()),
    }
}

/// What every connection needs to run the handshake and apply the peer policy.
pub struct ConnCtx {
    pub chain_id: String,
    pub genesis_hash: Hash32,
    pub name: String,
    pub key: Option<Keypair>,
    pub policy: PeerPolicy,
    /// Validators plus configured trusted peers.
    pub allowed: BTreeSet<Address>,
}

/// Exchange hellos and signed nonces; return the peer's name and proven identity if admitted.
async fn handshake(
    rd: &mut (impl AsyncReadExt + Unpin),
    wr: &mut (impl AsyncWriteExt + Unpin),
    c: &ConnCtx,
    expected: Option<Address>,
) -> Result<(String, Option<Address>), String> {
    let nonce: [u8; 32] = random_bytes();
    let hello = NetMsg::Hello {
        chain_id: c.chain_id.clone(),
        genesis_hash: c.genesis_hash,
        node: c.name.clone(),
        p2p_version: P2P_VERSION,
        nonce,
        public_key: c.key.as_ref().map(|k| k.public().clone()),
    };
    write_frame(wr, &hello).await.map_err(|e| e.to_string())?;
    let NetMsg::Hello { chain_id, genesis_hash, node, p2p_version, nonce: peer_nonce, public_key } = read_handshake_frame(rd).await? else {
        return Err("expected hello".into());
    };
    if chain_id != c.chain_id || genesis_hash != c.genesis_hash {
        return Err(format!("peer {node} is on a different chain or genesis"));
    }
    if p2p_version != P2P_VERSION {
        return Err(format!("peer {node} speaks P2P version {p2p_version}, we speak {P2P_VERSION}"));
    }
    let signature = c.key.as_ref().map(|k| handshake::sign(k, &c.chain_id, &c.genesis_hash, &nonce, &peer_nonce));
    write_frame(wr, &NetMsg::Auth { signature }).await.map_err(|e| e.to_string())?;
    let NetMsg::Auth { signature: peer_sig } = read_handshake_frame(rd).await? else {
        return Err(format!("peer {node}: expected auth"));
    };
    let peer = match (public_key, peer_sig) {
        (Some(pk), Some(sig)) if handshake::verify(&pk, &sig, &c.chain_id, &c.genesis_hash, &peer_nonce, &nonce) => Some(handshake::identity(&pk)),
        (Some(_), Some(_)) => return Err(format!("peer {node}: handshake signature invalid")),
        _ => None,
    };
    handshake::admit(c.policy, &c.allowed, peer, expected).map_err(|e| format!("peer {node}: {e}"))?;
    Ok((node, peer))
}

async fn write_frame(s: &mut (impl AsyncWriteExt + Unpin), msg: &NetMsg) -> std::io::Result<()> {
    let body = borsh::to_vec(msg).map_err(std::io::Error::other)?;
    s.write_u32_le(body.len() as u32).await?;
    s.write_all(&body).await?;
    s.flush().await
}

static NEXT_CONN: AtomicU64 = AtomicU64::new(1);

/// Authenticate, then pump frames both ways until either side fails or the peer exceeds its
/// rate budget.
async fn run_conn(stream: TcpStream, ctx: Arc<ConnCtx>, expected: Option<Address>, events: mpsc::UnboundedSender<Event>) {
    let _ = stream.set_nodelay(true);
    let remote = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    let (mut rd, mut wr) = stream.into_split();
    match handshake(&mut rd, &mut wr, &ctx, expected).await {
        Ok((node, id)) => debug!(peer = %node, id = ?id, "handshake ok"),
        Err(e) => {
            warn!(%remote, "rejected peer: {e}");
            return;
        }
    }
    let conn = NEXT_CONN.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::unbounded_channel::<NetMsg>();
    if events.send(Event::Connected { conn, tx }).is_err() {
        return;
    }
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if write_frame(&mut wr, &m).await.is_err() {
                break;
            }
        }
    });
    let (mut window, mut msgs, mut bytes) = (Instant::now(), 0u64, 0u64);
    while let Ok((msg, len)) = read_frame(&mut rd).await {
        if window.elapsed() >= Duration::from_secs(1) {
            (window, msgs, bytes) = (Instant::now(), 0, 0);
        }
        msgs += 1;
        bytes += len as u64;
        if msgs > MAX_MSGS_PER_SEC || bytes > MAX_BYTES_PER_SEC {
            warn!(%remote, msgs, bytes, "peer exceeded its rate budget; disconnecting");
            break;
        }
        if events.send(Event::Net { conn, msg }).is_err() {
            break;
        }
    }
    writer.abort();
    let _ = events.send(Event::Disconnected { conn });
}

pub struct Node {
    shared: Arc<Shared>,
    engine: Engine,
    store: BlockStore,
    snapshot_interval: u64,
    /// Set while a snapshot is being written in the background.
    snapshotting: Arc<AtomicBool>,
    compact: Reassembler,
    conns: HashMap<u64, mpsc::UnboundedSender<NetMsg>>,
    events: mpsc::UnboundedSender<Event>,
    sync_in_flight: Option<Instant>,
}

/// Runs until the process is stopped, or until the chain reaches an upgrade this binary can't
/// execute: then it returns an error naming the required version (a clean halt, never a fork).
/// `max_protocol_version` overrides the build's supported version (test builds only).
pub async fn run(config_path: PathBuf, max_protocol_version: Option<u32>) -> Result<(), String> {
    let (cfg, base) = NodeConfig::load(&config_path)?;
    let genesis = load_genesis(&base.join(&cfg.genesis_file))?;
    let key = match &cfg.key_file {
        None => None,
        Some(p) => {
            let kf = KeyFile::read(&base.join(p))?;
            if kf.seed.is_some() {
                warn!("key file {} stores its seed in plaintext; encrypt it with `civ1 key-encrypt` and set key_password_file", p.display());
            }
            let password = match &cfg.key_password_file {
                Some(pf) => Some(crate::config::read_password_file(&base.join(pf))?),
                None => crate::config::password_from_env()?,
            };
            Some(kf.unlock(password.as_deref()).map_err(|e| format!("{}: {e}", p.display()))?)
        }
    };
    let me = key.as_ref().map(|k| k.address());
    let mut chain = Chain::new(genesis.clone(), me.unwrap_or(Hash32::ZERO))?;
    if let Some(v) = max_protocol_version {
        chain.max_protocol_version = v;
    }
    chain.keep_blocks = cfg.blocks_in_memory.max(1);
    let mut store = BlockStore::open(&base.join(&cfg.data_dir))?;
    let replay = store.replay(&mut chain)?;
    info!(node = %cfg.name, restored = replay.restored, replayed = replay.replayed, height = chain.height(), protocol_version = chain.state.protocol_version, "block log verified; state loaded");
    if cfg.snapshot_interval_blocks > 0 && replay.replayed >= cfg.snapshot_interval_blocks {
        store::write_snapshot(&store.snapshot_path(), &chain.state.encode_snapshot())?;
        info!(height = chain.height(), "state snapshot written");
    }
    if let Some(reason) = chain.upgrade_halt() {
        return Err(format!("{UPGRADE_HALT}: {reason}"));
    }
    if let Some(a) = me {
        if chain.validator_set().get(&a).is_none() {
            warn!("key {a} is not in the validator set; running as a non-voting node");
        }
    } else {
        warn!("no key_file: this node can't authenticate, so peers with the validators_only policy will refuse it");
    }
    let peers: Vec<PeerAddr> = cfg.peers.iter().map(|p| PeerAddr::parse(p)).collect::<Result<_, _>>()?;
    let mut allowed: BTreeSet<Address> = chain.validator_set().validators.iter().map(|v| v.address).collect();
    allowed.extend(cfg.trusted_peers.iter().copied());

    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let key_for_peers = key.clone();
    let engine = Engine::new(genesis.chain_id.clone(), key, chain.validator_set().clone(), (&cfg.timeouts).into(), chain.height() + 1, chain.last_commit());
    let shared = Arc::new(Shared {
        chain: RwLock::new(chain),
        consensus: Mutex::new(String::new()),
        round: AtomicU64::new(0),
        peers: AtomicU64::new(0),
        validator: me,
        events: events_tx.clone(),
        propagation: Propagation::default(),
        blocks: store.index(),
    });

    let conn_ctx = Arc::new(ConnCtx {
        chain_id: genesis.chain_id.clone(),
        genesis_hash: genesis.hash(),
        name: cfg.name.clone(),
        key: key_for_peers,
        policy: cfg.peer_policy,
        allowed,
    });
    let listener = TcpListener::bind(&cfg.p2p_listen).await.map_err(|e| format!("p2p bind {}: {e}", cfg.p2p_listen))?;
    info!(addr = %cfg.p2p_listen, "p2p listening");
    {
        let (ctx, ev) = (conn_ctx.clone(), events_tx.clone());
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                tokio::spawn(run_conn(s, ctx.clone(), None, ev.clone()));
            }
        });
    }
    for peer in peers {
        let (ctx, ev) = (conn_ctx.clone(), events_tx.clone());
        tokio::spawn(async move {
            loop {
                if let Ok(s) = TcpStream::connect(&peer.addr).await {
                    run_conn(s, ctx.clone(), peer.node_id, ev.clone()).await;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    for (every, ev) in [(Duration::from_millis(1000), 0u8), (Duration::from_millis(2000), 1)] {
        let tx = events_tx.clone();
        tokio::spawn(async move {
            let mut t = tokio::time::interval(every);
            loop {
                t.tick().await;
                if tx.send(if ev == 0 { Event::Gossip } else { Event::StatusTick }).is_err() {
                    break;
                }
            }
        });
    }
    crate::rpc::serve(cfg.rpc_listen.clone(), shared.clone(), cfg.trust_forwarded_for).await?;

    let mut node = Node {
        shared,
        engine,
        store,
        snapshot_interval: cfg.snapshot_interval_blocks,
        snapshotting: Arc::new(AtomicBool::new(false)),
        compact: Reassembler::default(),
        conns: HashMap::new(),
        events: events_tx,
        sync_in_flight: None,
    };
    let outs = node.with_chain(|e, c| e.start(c));
    node.handle(outs);
    while let Some(ev) = events_rx.recv().await {
        node.on_event(ev);
        if let Some(reason) = node.shared.chain.read().unwrap().upgrade_halt() {
            tracing::error!(%reason, "halting for protocol upgrade");
            return Err(format!("{UPGRADE_HALT}: {reason}"));
        }
    }
    Ok(())
}

impl Node {
    fn with_chain<R>(&mut self, f: impl FnOnce(&mut Engine, &mut Chain) -> R) -> R {
        let mut chain = self.shared.chain.write().unwrap();
        chain.now_ms = now_ms();
        let r = f(&mut self.engine, &mut chain);
        *self.shared.consensus.lock().unwrap() = self.engine.summary();
        self.shared.round.store(self.engine.round as u64, Ordering::Relaxed);
        r
    }

    fn broadcast(&self, msg: NetMsg) {
        for tx in self.conns.values() {
            let _ = tx.send(msg.clone());
        }
    }

    fn send(&self, conn: u64, msg: NetMsg) {
        if let Some(tx) = self.conns.get(&conn) {
            let _ = tx.send(msg);
        }
    }

    /// Consensus messages go out as-is, except proposals: those go out compact.
    fn broadcast_consensus(&mut self, m: Message) {
        let Message::Proposal(p) = m else {
            return self.broadcast(NetMsg::Consensus(m));
        };
        self.compact.remember(&p.block);
        let compact = CompactProposal::of(&p);
        let peers = self.conns.len() as u64;
        let stats = &self.shared.propagation;
        stats.compact_bytes_sent.fetch_add(peers * borsh::object_length(&compact).unwrap_or(0) as u64, Ordering::Relaxed);
        stats.full_bytes_equivalent.fetch_add(peers * borsh::object_length(&p).unwrap_or(0) as u64, Ordering::Relaxed);
        self.broadcast(NetMsg::CompactProposal(compact));
    }

    fn deliver_proposal(&mut self, p: Proposal) {
        let outs = self.with_chain(|e, c| e.on_message(Message::Proposal(p), c));
        self.handle(outs);
    }

    fn handle(&mut self, outs: Vec<Output>) {
        for o in outs {
            match o {
                Output::Broadcast(m) => self.broadcast_consensus(m),
                Output::ScheduleTimeout { height, round, step, after_ms } => {
                    let tx = self.events.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(after_ms)).await;
                        let _ = tx.send(Event::Timeout { height, round, step });
                    });
                }
                Output::Committed { height, block_hash } => {
                    let fb = self.shared.chain.read().unwrap().block(height).cloned().expect("committed block present");
                    if let Err(e) = self.store.append(&fb) {
                        panic!("cannot persist finalised block {height}: {e}");
                    }
                    info!(height, hash = %block_hash, txs = fb.block.txs.len(), round = fb.cert.round, "finalised");
                    self.compact.prune(height);
                    if self.snapshot_interval > 0 && height % self.snapshot_interval == 0 {
                        self.snapshot(height);
                    }
                }
                Output::Evidence(ev) => warn!(validator = %ev.first.validator, kind = ?ev.first.kind, round = ev.first.round, "EQUIVOCATION detected"),
                Output::Behind { height } => {
                    debug!(height, "peer is ahead; requesting sync");
                    self.request_sync(None);
                }
            }
        }
    }

    /// Snapshot the state at `height` (already in the block log). Only a copy is taken under the
    /// chain lock (~50 ms at 1M accounts); encoding and the file write run in the background, and
    /// a snapshot still in progress makes this one skip.
    fn snapshot(&self, height: u64) {
        if self.snapshotting.swap(true, Ordering::AcqRel) {
            return;
        }
        let state = {
            let chain = self.shared.chain.read().unwrap();
            // Committed outputs can arrive in a batch; only the newest block's state is at hand.
            (chain.height() == height).then(|| chain.state.clone())
        };
        let Some(state) = state else {
            self.snapshotting.store(false, Ordering::Release);
            return;
        };
        let (path, busy) = (self.store.snapshot_path(), self.snapshotting.clone());
        tokio::task::spawn_blocking(move || {
            let bytes = state.encode_snapshot();
            match store::write_snapshot(&path, &bytes) {
                Ok(()) => debug!(height, bytes = bytes.len(), "state snapshot written"),
                Err(e) => warn!(height, "cannot write state snapshot: {e}"),
            }
            busy.store(false, Ordering::Release);
        });
    }

    fn request_sync(&mut self, conn: Option<u64>) {
        if self.sync_in_flight.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return;
        }
        let from = self.engine.height;
        let target = conn.and_then(|c| self.conns.get(&c)).or_else(|| self.conns.values().next());
        if let Some(tx) = target {
            let _ = tx.send(NetMsg::SyncRequest { from });
            self.sync_in_flight = Some(Instant::now());
        }
    }

    fn on_event(&mut self, ev: Event) {
        match ev {
            Event::Connected { conn, tx } => {
                let _ = tx.send(NetMsg::Status { height: self.engine.height - 1 });
                self.conns.insert(conn, tx);
                self.shared.peers.store(self.conns.len() as u64, Ordering::Relaxed);
            }
            Event::Disconnected { conn } => {
                self.conns.remove(&conn);
                self.shared.peers.store(self.conns.len() as u64, Ordering::Relaxed);
            }
            Event::Timeout { height, round, step } => {
                let outs = self.with_chain(|e, c| e.on_timeout(height, round, step, c));
                self.handle(outs);
            }
            Event::Gossip => {
                for o in self.engine.rebroadcast() {
                    if let Output::Broadcast(m) = o {
                        self.broadcast_consensus(m);
                    }
                }
            }
            Event::StatusTick => self.broadcast(NetMsg::Status { height: self.engine.height - 1 }),
            Event::SubmitTx { tx, reply } => {
                let r = {
                    let mut chain = self.shared.chain.write().unwrap();
                    chain.now_ms = now_ms();
                    chain.submit_tx(tx.clone()).map_err(|e: TxError| e.to_string())
                };
                if r.is_ok() {
                    self.broadcast(NetMsg::Tx(tx));
                }
                let _ = reply.send(r);
            }
            Event::Net { conn, msg } => self.on_net(conn, msg),
        }
    }

    fn on_net(&mut self, conn: u64, msg: NetMsg) {
        match msg {
            NetMsg::Hello { .. } | NetMsg::Auth { .. } => {} // only valid during the handshake
            NetMsg::Consensus(m) => {
                let outs = self.with_chain(|e, c| e.on_message(m, c));
                self.handle(outs);
            }
            NetMsg::Tx(tx) => {
                let mut chain = self.shared.chain.write().unwrap();
                chain.now_ms = now_ms();
                let _ = chain.submit_tx(tx);
            }
            NetMsg::CompactProposal(c) => {
                // Only the current height and the next few (which the engine buffers).
                if c.height < self.engine.height || c.height > self.engine.height + 2 {
                    return;
                }
                let received = {
                    let chain = self.shared.chain.read().unwrap();
                    if !c.verify(&chain.state.chain_id, chain.validator_set(), chain.state.params.max_txs_per_block as usize) {
                        debug!(conn, height = c.height, round = c.round, "dropping invalid compact proposal");
                        return;
                    }
                    self.compact.on_compact(c, |h| chain.mempool_txs(h), Instant::now())
                };
                match received {
                    Received::Ready(p) => {
                        self.shared.propagation.rebuilt_locally.fetch_add(1, Ordering::Relaxed);
                        self.deliver_proposal(p);
                    }
                    Received::Fetch(hashes) => {
                        debug!(conn, missing = hashes.len(), "fetching proposal transactions");
                        for chunk in hashes.chunks(MAX_FETCH) {
                            self.send(conn, NetMsg::GetTxs { hashes: chunk.to_vec() });
                        }
                    }
                    Received::Nothing => {}
                }
            }
            NetMsg::GetTxs { hashes } => {
                let txs = {
                    let chain = self.shared.chain.read().unwrap();
                    self.compact.serve(&hashes, |h| chain.mempool_txs(h))
                };
                self.send(conn, NetMsg::Txs { txs });
            }
            NetMsg::Txs { txs } => {
                let n = txs.len() as u64;
                let stats = &self.shared.propagation;
                stats.txs_fetched.fetch_add(n, Ordering::Relaxed);
                for p in self.compact.on_txs(txs) {
                    self.shared.propagation.rebuilt_after_fetch.fetch_add(1, Ordering::Relaxed);
                    self.deliver_proposal(p);
                }
            }
            NetMsg::Status { height } => {
                if height >= self.engine.height {
                    self.request_sync(Some(conn));
                }
            }
            NetMsg::SyncRequest { from } => {
                // Old blocks come from the log on disk; only recent ones are in memory.
                let to = self.shared.chain.read().unwrap().height().min(from.saturating_add(SYNC_BATCH - 1));
                let (mut blocks, mut size) = (Vec::new(), 0);
                for h in from.max(1)..=to {
                    let Some(fb) = self.shared.block(h) else { break };
                    size += borsh::object_length(&fb).unwrap_or(0);
                    if !blocks.is_empty() && size > SYNC_MAX_BYTES {
                        break; // the rest follows in the next request
                    }
                    blocks.push(fb);
                }
                if let Some(tx) = self.conns.get(&conn) {
                    let _ = tx.send(NetMsg::SyncResponse { blocks });
                }
            }
            NetMsg::SyncResponse { blocks } => {
                self.sync_in_flight = None;
                let got = blocks.len();
                for fb in blocks {
                    if fb.block.header.height != self.engine.height {
                        continue;
                    }
                    let res = self.with_chain(|e, c| e.apply_synced(fb.block, fb.cert, c));
                    match res {
                        Ok(outs) => self.handle(outs),
                        Err(e) => {
                            warn!("rejected synced block: {e}");
                            break;
                        }
                    }
                }
                if got > 0 {
                    self.request_sync(Some(conn)); // until a reply comes back empty
                }
            }
        }
    }
}
