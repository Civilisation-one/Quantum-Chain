//! Append-only finalised-block log: `[u32 LE length][borsh FinalizedBlock]` records.
//! On start-up every record is re-verified (commit certificate + full re-execution); a torn
//! trailing record from a crash is truncated away.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use tessarq_core::chain::{Chain, FinalizedBlock};

pub struct BlockStore {
    path: PathBuf,
    file: File,
}

impl BlockStore {
    pub fn open(dir: &Path) -> Result<BlockStore, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join("blocks.log");
        let file = OpenOptions::new().create(true).read(true).append(true).open(&path).map_err(|e| e.to_string())?;
        Ok(BlockStore { path, file })
    }

    /// Replay the log into `chain`, verifying each block. Returns the number replayed.
    pub fn replay(&mut self, chain: &mut Chain) -> Result<u64, String> {
        let mut bytes = Vec::new();
        File::open(&self.path).and_then(|mut f| f.read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
        let mut off = 0usize;
        let mut n = 0;
        while off + 4 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as usize;
            if off + 4 + len > bytes.len() {
                break; // torn write
            }
            let fb: FinalizedBlock = borsh::from_slice(&bytes[off + 4..off + 4 + len]).map_err(|e| format!("corrupt block log at byte {off}: {e}"))?;
            chain.apply_finalized(fb).map_err(|e| format!("block log failed verification at height {}: {e}", chain.height() + 1))?;
            off += 4 + len;
            n += 1;
        }
        if off < bytes.len() {
            let f = OpenOptions::new().write(true).open(&self.path).map_err(|e| e.to_string())?;
            f.set_len(off as u64).map_err(|e| e.to_string())?;
            self.file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
        }
        Ok(n)
    }

    pub fn append(&mut self, fb: &FinalizedBlock) -> Result<(), String> {
        let body = borsh::to_vec(fb).map_err(|e| e.to_string())?;
        let mut rec = (body.len() as u32).to_le_bytes().to_vec();
        rec.extend(body);
        self.file.write_all(&rec).map_err(|e| e.to_string())?;
        self.file.sync_data().map_err(|e| e.to_string())
    }
}
