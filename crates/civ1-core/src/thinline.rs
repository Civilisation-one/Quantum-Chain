//! Thin Line Engine contracts carried on-chain: evidence labels and the canonical experiment
//! record E = (H, M, D, C, P, R, Sigma, Pi). The chain stores commitments, never raw data, and
//! never upgrades a self-declared label: "no generated report is automatically a publication".

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::crypto::Hash32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceLabel {
    VerifiedImplementation,
    ReproducedResult,
    EmpiricallySupported,
    Preliminary,
    Hypothetical,
    Speculative,
    Symbolic,
    Rejected,
}

impl EvidenceLabel {
    /// Evidential strength; the chain always keeps the most conservative label a quorum supports.
    pub fn strength(self) -> u8 {
        match self {
            EvidenceLabel::EmpiricallySupported => 7,
            EvidenceLabel::ReproducedResult => 6,
            EvidenceLabel::VerifiedImplementation => 5,
            EvidenceLabel::Preliminary => 4,
            EvidenceLabel::Hypothetical => 3,
            EvidenceLabel::Speculative => 2,
            EvidenceLabel::Symbolic => 1,
            EvidenceLabel::Rejected => 0,
        }
    }

    /// Labels a submitter may assign to its own record without independent attestation.
    pub fn is_self_declarable(self) -> bool {
        self.strength() <= EvidenceLabel::Preliminary.strength() && self != EvidenceLabel::Rejected
    }

    /// Labels an accepting validator may attach to a verified contribution.
    pub fn is_acceptance_label(self) -> bool {
        self.strength() >= EvidenceLabel::Preliminary.strength()
    }
}

/// Commitments (hashes) to each component of a Thin Line experiment record.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ExperimentRecord {
    pub hypothesis: Hash32,
    pub model: Hash32,
    pub data: Hash32,
    pub constraints: Hash32,
    pub procedure: Hash32,
    pub result: Hash32,
    pub uncertainty: Hash32,
    pub provenance: Hash32,
    /// Source commit of the code that produced the result (e.g. a git SHA).
    pub source_commit: String,
    pub claimed_label: EvidenceLabel,
}

impl ExperimentRecord {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.claimed_label.is_self_declarable() {
            return Err("self-declared label may not exceed `preliminary`");
        }
        if self.source_commit.is_empty() || self.source_commit.len() > 128 {
            return Err("source_commit must be 1..=128 bytes");
        }
        Ok(())
    }
}
