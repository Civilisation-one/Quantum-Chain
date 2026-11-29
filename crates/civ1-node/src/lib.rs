//! Tessarq node library: networking, consensus driving, persistence, RPC and key handling,
//! shared by the `tessarq` node and CLI and the `tessarq-agent` device agent.

pub mod client;
pub mod compact;
pub mod config;
pub mod eth;
pub mod handshake;
pub mod node;
pub mod rpc;
pub mod store;
