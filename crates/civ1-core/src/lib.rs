//! Civ1 core.
//!
//! A standalone proof-of-authority BFT chain whose native transactions implement the
//! Civilisation.One DePIN contribution lifecycle, secured with post-quantum ML-DSA-65 signatures
//! and SHA3-256 commitments. See `docs/ARCHITECTURE.md`.

pub mod amm;
pub mod bridge;
pub mod chain;
pub mod clearing;
pub mod consensus;
pub mod crypto;
pub mod economics;
pub mod exchange;
pub mod frx;
pub mod genesis;
pub mod merkle;
pub mod nexus;
pub mod pq_vault;
pub mod recogniser;
pub mod smt;
pub mod state;
pub mod thinline;
pub mod types;
