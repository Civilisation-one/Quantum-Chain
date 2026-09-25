//! Append-only finalised-block log: `[u32 LE length][borsh FinalizedBlock]` records, plus a
//! state snapshot (`state.snap`) written every few blocks.
//!
//! On start-up the chain resumes from the snapshot if `Chain::restore` accepts it against the
//! log, and re-executes only the blocks after it; otherwise every record is re-verified (commit
//! certificate + full re-execution). A torn trailing record from a crash is truncated away.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use tessarq_core::chain::{Chain, FinalizedBlock};
use tessarq_core::state::State;
use tracing::warn;

const SNAPSHOT_FILE: &str = "state.snap";

pub struct BlockStore {
    path: PathBuf,
    file: File,
}

/// What start-up did: blocks taken on trust from a verified snapshot, and blocks re-executed.
pub struct Replay {
    pub restored: u64,
    pub replayed: u64,
}

impl BlockStore {
    pub fn open(dir: &Path) -> Result<BlockStore, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join("blocks.log");
        let file = OpenOptions::new().create(true).read(true).append(true).open(&path).map_err(|e| e.to_string())?;
        Ok(BlockStore { path, file })
    }

    /// Load the log into a fresh `chain`: from the snapshot when it matches the log, otherwise
    /// by verifying and re-executing every block.
    pub fn replay(&mut self, chain: &mut Chain) -> Result<Replay, String> {
        let mut blocks = self.read_log()?;
        let mut restored = 0;
        let snapshot = self.read_snapshot().unwrap_or_else(|e| {
            warn!("ignoring state snapshot: {e}; replaying the whole block log");
            None
        });
        if let Some(state) = snapshot {
            let height = state.height;
            if height > blocks.len() as u64 {
                warn!("ignoring state snapshot at height {height}: the block log ends at {}; replaying the whole block log", blocks.len());
            } else {
                let rest = blocks.split_off(height as usize);
                let head = std::mem::replace(&mut blocks, rest);
                if let Err(e) = chain.restore(state, head) {
                    warn!("ignoring state snapshot at height {height}: {e}; replaying the whole block log");
                    blocks = self.read_log()?;
                } else {
                    restored = height;
                }
            }
        }
        let replayed = blocks.len() as u64;
        for fb in blocks {
            chain.apply_finalized(fb).map_err(|e| format!("block log failed verification at height {}: {e}", chain.height() + 1))?;
        }
        Ok(Replay { restored, replayed })
    }

    /// Decode every complete record, truncating a torn trailing one.
    fn read_log(&mut self) -> Result<Vec<FinalizedBlock>, String> {
        let mut bytes = Vec::new();
        File::open(&self.path).and_then(|mut f| f.read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
        let mut off = 0usize;
        let mut blocks = Vec::new();
        while off + 4 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as usize;
            if off + 4 + len > bytes.len() {
                break; // torn write
            }
            blocks.push(borsh::from_slice(&bytes[off + 4..off + 4 + len]).map_err(|e| format!("corrupt block log at byte {off}: {e}"))?);
            off += 4 + len;
        }
        if off < bytes.len() {
            let f = OpenOptions::new().write(true).open(&self.path).map_err(|e| e.to_string())?;
            f.set_len(off as u64).map_err(|e| e.to_string())?;
            self.file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
        }
        Ok(blocks)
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
        rec.extend(body);
        self.file.write_all(&rec).map_err(|e| e.to_string())?;
        self.file.sync_data().map_err(|e| e.to_string())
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
