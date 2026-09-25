//! Validator runtime: TCP peer mesh, consensus event loop, gossip, catch-up sync, persistence.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use borsh::{BorshDeserialize, BorshSerialize};
use tessarq_core::chain::{Chain, FinalizedBlock};
use tessarq_core::consensus::{Engine, Message, Output, Step};
use tessarq_core::crypto::{Address, Hash32};
use tessarq_core::state::TxError;
use tessarq_core::types::SignedTx;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

use crate::config::{load_genesis, KeyFile, NodeConfig};
use crate::store::BlockStore;

const MAX_FRAME: usize = 32 * 1024 * 1024;
const SYNC_BATCH: u64 = 50;

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub enum NetMsg {
    Hello { chain_id: String, genesis_hash: Hash32, node: String },
    Consensus(Message),
    Tx(SignedTx),
    Status { height: u64 },
    SyncRequest { from: u64 },
    SyncResponse { blocks: Vec<FinalizedBlock> },
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

/// State shared with the RPC server.
pub struct Shared {
    pub chain: RwLock<Chain>,
    pub consensus: Mutex<String>,
    pub peers: AtomicU64,
    pub validator: Option<Address>,
    pub events: mpsc::UnboundedSender<Event>,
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

async fn read_frame(s: &mut (impl AsyncReadExt + Unpin)) -> std::io::Result<NetMsg> {
    let len = s.read_u32_le().await? as usize;
    if len > MAX_FRAME {
        return Err(std::io::Error::other("frame too large"));
    }
    let mut buf = vec![0u8; len];
    s.read_exact(&mut buf).await?;
    borsh::from_slice(&buf).map_err(std::io::Error::other)
}

async fn write_frame(s: &mut (impl AsyncWriteExt + Unpin), msg: &NetMsg) -> std::io::Result<()> {
    let body = borsh::to_vec(msg).map_err(std::io::Error::other)?;
    s.write_u32_le(body.len() as u32).await?;
    s.write_all(&body).await?;
    s.flush().await
}

static NEXT_CONN: AtomicU64 = AtomicU64::new(1);

/// Handshake, then pump frames both ways until either side fails.
async fn run_conn(stream: TcpStream, hello: NetMsg, events: mpsc::UnboundedSender<Event>) {
    let _ = stream.set_nodelay(true);
    let (mut rd, mut wr) = stream.into_split();
    if write_frame(&mut wr, &hello).await.is_err() {
        return;
    }
    let NetMsg::Hello { chain_id, genesis_hash, .. } = &hello else { unreachable!() };
    match read_frame(&mut rd).await {
        Ok(NetMsg::Hello { chain_id: c, genesis_hash: g, node }) if &c == chain_id && &g == genesis_hash => debug!(peer = %node, "handshake ok"),
        Ok(NetMsg::Hello { node, .. }) => {
            warn!(peer = %node, "peer is on a different chain or genesis; disconnecting");
            return;
        }
        _ => return,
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
    while let Ok(msg) = read_frame(&mut rd).await {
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
    let key = cfg.key_file.as_ref().map(|p| KeyFile::load(&base.join(p))).transpose()?;
    let me = key.as_ref().map(|k| k.address());
    let mut chain = Chain::new(genesis.clone(), me.unwrap_or(Hash32::ZERO))?;
    if let Some(v) = max_protocol_version {
        chain.max_protocol_version = v;
    }
    let mut store = BlockStore::open(&base.join(&cfg.data_dir))?;
    let replayed = store.replay(&mut chain)?;
    info!(node = %cfg.name, replayed, height = chain.height(), protocol_version = chain.state.protocol_version, "block log verified and replayed");
    if let Some(reason) = chain.upgrade_halt() {
        return Err(format!("halted for protocol upgrade: {reason}"));
    }
    if let Some(a) = me {
        if chain.validator_set().get(&a).is_none() {
            warn!("key {a} is not in the validator set; running as a non-voting node");
        }
    }

    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let engine = Engine::new(genesis.chain_id.clone(), key, chain.validator_set().clone(), (&cfg.timeouts).into(), chain.height() + 1, chain.last_commit());
    let shared = Arc::new(Shared {
        chain: RwLock::new(chain),
        consensus: Mutex::new(String::new()),
        peers: AtomicU64::new(0),
        validator: me,
        events: events_tx.clone(),
    });

    let hello = NetMsg::Hello { chain_id: genesis.chain_id.clone(), genesis_hash: genesis.hash(), node: cfg.name.clone() };
    let listener = TcpListener::bind(&cfg.p2p_listen).await.map_err(|e| format!("p2p bind {}: {e}", cfg.p2p_listen))?;
    info!(addr = %cfg.p2p_listen, "p2p listening");
    {
        let (hello, ev) = (hello.clone(), events_tx.clone());
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                tokio::spawn(run_conn(s, hello.clone(), ev.clone()));
            }
        });
    }
    for peer in cfg.peers.clone() {
        let (hello, ev) = (hello.clone(), events_tx.clone());
        tokio::spawn(async move {
            loop {
                if let Ok(s) = TcpStream::connect(&peer).await {
                    run_conn(s, hello.clone(), ev.clone()).await;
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
    crate::rpc::serve(cfg.rpc_listen.clone(), shared.clone()).await?;

    let mut node = Node { shared, engine, store, conns: HashMap::new(), events: events_tx, sync_in_flight: None };
    let outs = node.with_chain(|e, c| e.start(c));
    node.handle(outs);
    while let Some(ev) = events_rx.recv().await {
        node.on_event(ev);
        if let Some(reason) = node.shared.chain.read().unwrap().upgrade_halt() {
            tracing::error!(%reason, "halting for protocol upgrade");
            return Err(format!("halted for protocol upgrade: {reason}"));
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
        r
    }

    fn broadcast(&self, msg: NetMsg) {
        for tx in self.conns.values() {
            let _ = tx.send(msg.clone());
        }
    }

    fn handle(&mut self, outs: Vec<Output>) {
        for o in outs {
            match o {
                Output::Broadcast(m) => self.broadcast(NetMsg::Consensus(m)),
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
                }
                Output::Evidence(ev) => warn!(validator = %ev.first.validator, kind = ?ev.first.kind, round = ev.first.round, "EQUIVOCATION detected"),
                Output::Behind { height } => {
                    debug!(height, "peer is ahead; requesting sync");
                    self.request_sync(None);
                }
            }
        }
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
                        self.broadcast(NetMsg::Consensus(m));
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
            NetMsg::Hello { .. } => {}
            NetMsg::Consensus(m) => {
                let outs = self.with_chain(|e, c| e.on_message(m, c));
                self.handle(outs);
            }
            NetMsg::Tx(tx) => {
                let mut chain = self.shared.chain.write().unwrap();
                chain.now_ms = now_ms();
                let _ = chain.submit_tx(tx);
            }
            NetMsg::Status { height } => {
                if height >= self.engine.height {
                    self.request_sync(Some(conn));
                }
            }
            NetMsg::SyncRequest { from } => {
                let chain = self.shared.chain.read().unwrap();
                let to = chain.height().min(from.saturating_add(SYNC_BATCH - 1));
                let blocks: Vec<FinalizedBlock> = (from.max(1)..=to).filter_map(|h| chain.block(h).cloned()).collect();
                drop(chain);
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
                if got as u64 == SYNC_BATCH {
                    self.request_sync(Some(conn));
                }
            }
        }
    }
}
