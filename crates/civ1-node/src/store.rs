//! Append-only finalised-block log: `[u32 LE length][borsh FinalizedBlock]` records, plus a
//! state snapshot (`state.snap`) written every few blocks.
//!
//! The log is streamed, never loaded whole: the chain keeps only recent blocks in memory
//! (`Chain::keep_blocks`), and older ones are read back from disk through `BlockIndex` (16 bytes of
//! memory per block). On start-up the chain resumes from the snapshot if `Chain::restore` accepts
//! it against the log, and re-executes only the blocks after it; otherwise every record is
//! re-verified (commit certificate + full re-execution). A torn trailing record from a crash is
//! truncated away.

use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use tessarq_core::chain::{Chain, FinalizedBlock};
use tessarq_core::state::State;
use tracing::warn;

const SNAPSHOT_FILE: &str = "state.snap";

/// Where each finalised block sits in the log, so any height can be read back from disk.
pub struct BlockIndex {
    path: PathBuf,
    /// `(offset of the record body, body length)` for height `i + 1`.
    records: RwLock<Vec<(u64, u32)>>,
}

impl BlockIndex {
    pub fn height(&self) -> u64 {
        self.records.read().unwrap().len() as u64
    }

    /// Read a finalised block from disk. `Ok(None)` if it isn't in the log (yet).
    pub fn read(&self, height: u64) -> Result<Option<FinalizedBlock>, String> {
        let Some((off, len)) = height.checked_sub(1).and_then(|i| self.records.read().unwrap().get(i as usize).copied()) else {
            return Ok(None);
        };
        let mut f = File::open(&self.path).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
        let mut body = vec![0u8; len as usize];
        f.read_exact(&mut body).map_err(|e| e.to_string())?;
        borsh::from_slice(&body).map(Some).map_err(|e| format!("corrupt block log at height {height}: {e}"))
    }
}

pub struct BlockStore {
    path: PathBuf,
    file: File,
    /// Length of the valid log (where the next record goes).
    end: u64,
    index: Arc<BlockIndex>,
}

/// What start-up did: blocks taken on trust from a verified snapshot, and blocks re-executed.
pub struct Replay {
    pub restored: u64,
    pub replayed: u64,
}

/// Streams the log's records in order, noting where each one is and where a torn tail starts.
struct LogReader {
    r: BufReader<File>,
    off: u64,
    records: Vec<(u64, u32)>,
    /// Set if the log ends in an incomplete record (a crash mid-append): its start offset.
    torn_at: Option<u64>,
}

impl LogReader {
    fn open(path: &Path) -> Result<LogReader, String> {
        let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(LogReader { r: BufReader::with_capacity(1 << 20, f), off: 0, records: Vec::new(), torn_at: None })
    }

    /// Read up to `buf.len()` bytes; fewer only at end of file.
    fn fill(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let mut got = 0;
        while got < buf.len() {
            match self.r.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(got)
    }
}

impl Iterator for LogReader {
    type Item = Result<FinalizedBlock, String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.torn_at.is_some() {
            return None;
        }
        let mut len = [0u8; 4];
        let got = match self.fill(&mut len) {
            Ok(n) => n,
            Err(e) => return Some(Err(e)),
        };
        if got == 0 {
            return None;
        }
        let body_len = u32::from_le_bytes(len);
        let mut body = vec![0u8; if got == 4 { body_len as usize } else { 0 }];
        let complete = got == 4
            && match self.fill(&mut body) {
                Ok(n) => n == body.len(),
                Err(e) => return Some(Err(e)),
            };
        if !complete {
            self.torn_at = Some(self.off);
            return None;
        }
        let start = self.off;
        self.off += 4 + body_len as u64;
        self.records.push((start + 4, body_len));
        Some(borsh::from_slice(&body).map_err(|e| format!("corrupt block log at byte {start}: {e}")))
    }
}

impl BlockStore {
    pub fn open(dir: &Path) -> Result<BlockStore, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join("blocks.log");
        let file = OpenOptions::new().create(true).read(true).append(true).open(&path).map_err(|e| e.to_string())?;
        let index = Arc::new(BlockIndex { path: path.clone(), records: RwLock::new(Vec::new()) });
        Ok(BlockStore { path, file, end: 0, index })
    }

    /// Shared read access to the log, for serving old blocks to RPC clients and syncing peers.
    pub fn index(&self) -> Arc<BlockIndex> {
        self.index.clone()
    }

    /// Load the log into a fresh `chain`: from the snapshot when it matches the log, otherwise
    /// by verifying and re-executing every block.
    pub fn replay(&mut self, chain: &mut Chain) -> Result<Replay, String> {
        let snapshot = self.read_snapshot().unwrap_or_else(|e| {
            warn!("ignoring state snapshot: {e}; replaying the whole block log");
            None
        });
        let mut log = LogReader::open(&self.path)?;
        let mut restored = 0;
        if let Some(state) = snapshot {
            let height = state.height;
            match chain.restore(state, log.by_ref().take(height as usize)) {
                Ok(()) => restored = height,
                Err(e) => {
                    warn!("ignoring state snapshot at height {height}: {e}; replaying the whole block log");
                    log = LogReader::open(&self.path)?;
                }
            }
        }
        let mut replayed = 0;
        for fb in log.by_ref() {
            chain.apply_finalized(fb?).map_err(|e| format!("block log failed verification at height {}: {e}", chain.height() + 1))?;
            replayed += 1;
        }
        if let Some(torn) = log.torn_at {
            warn!(at_byte = torn, "truncating a torn record at the end of the block log");
            let f = OpenOptions::new().write(true).open(&self.path).map_err(|e| e.to_string())?;
            f.set_len(torn).map_err(|e| e.to_string())?;
            self.file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
        }
        self.end = log.off;
        *self.index.records.write().unwrap() = log.records;
        Ok(Replay { restored, replayed })
    }

    pub fn snapshot_path(&self) -> PathBuf {
        self.path.with_file_name(SNAPSHOT_FILE)
    }

    fn read_snapshot(&self) -> Result<Option<State>, String> {
        match std::fs::read(self.snapshot_path()) {
            Ok(bytes) => State::decode_snapshot(&bytes).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn append(&mut self, fb: &FinalizedBlock) -> Result<(), String> {
        let body = borsh::to_vec(fb).map_err(|e| e.to_string())?;
        let mut rec = (body.len() as u32).to_le_bytes().to_vec();
        rec.extend(&body);
        self.file.write_all(&rec).map_err(|e| e.to_string())?;
        self.file.sync_data().map_err(|e| e.to_string())?;
        self.index.records.write().unwrap().push((self.end + 4, body.len() as u32));
        self.end += rec.len() as u64;
        Ok(())
    }
}

/// Replace the snapshot atomically: write a temporary file, sync it, then rename it over the old
/// one, so a crash leaves either the old snapshot or the new one, never a torn file.
pub fn write_snapshot(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("snap.tmp");
    let mut f = File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(bytes).and_then(|_| f.sync_all()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}
