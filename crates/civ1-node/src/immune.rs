//! AegisNet ImmuneOS (`v8.0.3-sovereign`) & LOKI Kernel (`v8.0.3`) integration for `civ1-node`.
//!
//! Provides sentinel heartbeat tracking (measured, never hardcoded), VFE (Variational Free Energy)
//! anomaly gating, Horizontal Gene Transfer (HGT) policy propagation, and tamper-evident audit
//! logging via [`HsmAuditBridge`].

use std::collections::{BTreeMap, VecDeque};

use aegisnet_hsm::Channel;
use serde::{Deserialize, Serialize};

use crate::hsm::HsmAuditBridge;

pub const IMMUNEOS_VERSION: &str = "8.0.3-sovereign";
pub const LOKI_SYNC_TOKEN: &str = "LOKI-8.0.3-20260622-ARAV-001-SECURE";
pub const SENTINEL_TTL_MS: u64 = 900_000;
pub const MAX_RINGBUFFER: usize = 10_000;
/// Variational Free Energy target (0.009 = 9_000 micro-units).
pub const VFE_TARGET_MICRO: u64 = 9_000;
/// Variational Free Energy anomaly threshold (0.05 = 50_000 micro-units).
pub const VFE_MAX_MICRO: u64 = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SentinelStatus {
    Online,
    Degraded,
    Isolated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentinelRecord {
    pub node_id: String,
    pub last_seen_ms: u64,
    pub vfe_micro: u64,
    pub status: SentinelStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HgtSyncResult {
    pub status: &'static str,
    pub sync_token: &'static str,
    pub nodes_updated: usize,
    pub count_source: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImmuneStatus {
    pub version: &'static str,
    pub loki_sync_token: &'static str,
    pub vfe_target_micro: u64,
    pub vfe_max_micro: u64,
    pub online_sentinels: usize,
    pub isolated_sentinels: usize,
    pub ringbuffer_len: usize,
}

/// LOKI Kernel v8.0.3 + AegisNet ImmuneOS sovereign agent.
pub struct ImmuneAgent {
    sentinels: BTreeMap<String, SentinelRecord>,
    ringbuffer: VecDeque<String>,
}

impl Default for ImmuneAgent {
    fn default() -> Self {
        Self::new()
    }
}

impl ImmuneAgent {
    pub fn new() -> Self {
        Self {
            sentinels: BTreeMap::new(),
            ringbuffer: VecDeque::with_capacity(256),
        }
    }

    /// Register or refresh a sentinel heartbeat, evaluating VFE bounds (`vfe_guard_3946`).
    pub fn heartbeat_sentinel(
        &mut self,
        node_id: impl Into<String>,
        now_ms: u64,
        vfe_micro: u64,
        audit: Option<&mut HsmAuditBridge>,
    ) -> Result<SentinelStatus, String> {
        let node_id = node_id.into();
        let status = if vfe_micro > VFE_MAX_MICRO {
            SentinelStatus::Isolated
        } else if vfe_micro > VFE_TARGET_MICRO {
            SentinelStatus::Degraded
        } else {
            SentinelStatus::Online
        };

        self.sentinels.insert(
            node_id.clone(),
            SentinelRecord {
                node_id: node_id.clone(),
                last_seen_ms: now_ms,
                vfe_micro,
                status,
            },
        );

        if status == SentinelStatus::Isolated {
            let msg = format!("IMMUNEOS_ISOLATE:{node_id}:vfe_micro={vfe_micro}");
            self.push_ring(msg.clone());
            if let Some(bridge) = audit {
                bridge.sign_and_record(Channel::M2m, msg.as_bytes())?;
            }
        }
        Ok(status)
    }

    /// Execute LOKI Horizontal Gene Transfer across measured active sentinels within TTL.
    pub fn execute_hgt_sync(&mut self, payload: impl Into<String>, now_ms: u64) -> HgtSyncResult {
        self.push_ring(payload.into());
        let online = self
            .sentinels
            .values()
            .filter(|s| {
                s.status != SentinelStatus::Isolated
                    && now_ms.saturating_sub(s.last_seen_ms) <= SENTINEL_TTL_MS
            })
            .count();

        HgtSyncResult {
            status: if online > 0 { "HGT_SYNC_COMPLETE" } else { "HGT_SYNC_UNVERIFIED" },
            sync_token: LOKI_SYNC_TOKEN,
            nodes_updated: online,
            count_source: "sentinel_registry",
        }
    }

    pub fn status(&self, now_ms: u64) -> ImmuneStatus {
        let online_sentinels = self
            .sentinels
            .values()
            .filter(|s| {
                s.status != SentinelStatus::Isolated
                    && now_ms.saturating_sub(s.last_seen_ms) <= SENTINEL_TTL_MS
            })
            .count();
        let isolated_sentinels = self
            .sentinels
            .values()
            .filter(|s| s.status == SentinelStatus::Isolated)
            .count();
        ImmuneStatus {
            version: IMMUNEOS_VERSION,
            loki_sync_token: LOKI_SYNC_TOKEN,
            vfe_target_micro: VFE_TARGET_MICRO,
            vfe_max_micro: VFE_MAX_MICRO,
            online_sentinels,
            isolated_sentinels,
            ringbuffer_len: self.ringbuffer.len(),
        }
    }

    fn push_ring(&mut self, entry: String) {
        if self.ringbuffer.len() >= MAX_RINGBUFFER {
            self.ringbuffer.pop_front();
        }
        self.ringbuffer.push_back(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immune_agent_tracks_sentinels_vfe_and_hgt() {
        let mut agent = ImmuneAgent::new();
        let mut audit = HsmAuditBridge::new(None, None, None).unwrap();

        let s1 = agent.heartbeat_sentinel("node-alpha", 1_000_000, 5_000, Some(&mut audit)).unwrap();
        assert_eq!(s1, SentinelStatus::Online);

        let s2 = agent.heartbeat_sentinel("node-rogue", 1_000_100, 90_000, Some(&mut audit)).unwrap();
        assert_eq!(s2, SentinelStatus::Isolated);
        assert_eq!(audit.timeline_len(), 1);
        audit.verify_timeline().unwrap();

        let hgt = agent.execute_hgt_sync("policy-v8.0.3", 1_000_200);
        assert_eq!(hgt.status, "HGT_SYNC_COMPLETE");
        assert_eq!(hgt.nodes_updated, 1);

        let st = agent.status(1_000_200);
        assert_eq!(st.online_sentinels, 1);
        assert_eq!(st.isolated_sentinels, 1);
    }
}
