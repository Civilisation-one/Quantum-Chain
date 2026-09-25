//! Peer authentication for the P2P mesh.
//!
//! Each side sends a fresh random nonce and (if it has one) its ML-DSA public key, then signs the
//! transcript `(chain_id, genesis_hash, own nonce, peer's nonce, own public key)` under the
//! context `tessarq/p2p/handshake/v1`. Signing the *peer's* fresh nonce proves the key is held
//! right now, so a recorded handshake can't be replayed. The peer policy then decides who may
//! stay connected.
//!
//! This authenticates who connects; it does not encrypt or integrity-protect the stream after the
//! handshake. Run validators on a private network (VPN/WireGuard) until hybrid post-quantum
//! transport lands. Consensus messages are individually signed regardless.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use tessarq_core::crypto::{self, address_of, ctx, Address, Hash32, Keypair, PublicKey, Signature};

/// Wire version of the P2P protocol; peers on a different version are refused.
/// 2: proposals travel as compact proposals (transaction hashes), with transaction fetches.
pub const P2P_VERSION: u32 = 2;

fn transcript(chain_id: &str, genesis_hash: &Hash32, signer_nonce: &[u8; 32], peer_nonce: &[u8; 32], signer: &PublicKey) -> Vec<u8> {
    borsh::to_vec(&(chain_id, genesis_hash, signer_nonce, peer_nonce, signer)).unwrap()
}

/// Our handshake signature over our nonce and the peer's.
pub fn sign(key: &Keypair, chain_id: &str, genesis_hash: &Hash32, own_nonce: &[u8; 32], peer_nonce: &[u8; 32]) -> Signature {
    key.sign(ctx::P2P_HANDSHAKE, &transcript(chain_id, genesis_hash, own_nonce, peer_nonce, key.public()))
}

/// Check the peer's signature: it must cover the peer's nonce and *our* nonce for this session.
pub fn verify(peer: &PublicKey, sig: &Signature, chain_id: &str, genesis_hash: &Hash32, peer_nonce: &[u8; 32], own_nonce: &[u8; 32]) -> bool {
    crypto::verify(peer, ctx::P2P_HANDSHAKE, &transcript(chain_id, genesis_hash, peer_nonce, own_nonce, peer), sig)
}

/// Who may connect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerPolicy {
    /// Only peers that authenticate as a validator or a `trusted_peers` entry (default).
    #[default]
    ValidatorsOnly,
    /// Anyone, authenticated or not (public full nodes; don't use on validators).
    Open,
}

/// A configured peer: `host:port`, or `node_id@host:port` to pin the identity it must prove.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerAddr {
    pub node_id: Option<Address>,
    pub addr: String,
}

impl PeerAddr {
    pub fn parse(s: &str) -> Result<PeerAddr, String> {
        match s.split_once('@') {
            Some((id, addr)) => Ok(PeerAddr { node_id: Some(Hash32::from_hex(id).map_err(|e| format!("peer `{s}`: {e}"))?), addr: addr.to_string() }),
            None => Ok(PeerAddr { node_id: None, addr: s.to_string() }),
        }
    }
}

/// Decide whether an authenticated (or anonymous, `None`) peer may stay connected.
pub fn admit(policy: PeerPolicy, allowed: &BTreeSet<Address>, peer: Option<Address>, expected: Option<Address>) -> Result<(), String> {
    if let Some(want) = expected {
        match peer {
            Some(got) if got == want => {}
            Some(got) => return Err(format!("peer proved identity {got}, expected {want}")),
            None => return Err(format!("peer did not authenticate; expected {want}")),
        }
    }
    match (policy, peer) {
        (PeerPolicy::Open, _) => Ok(()),
        (PeerPolicy::ValidatorsOnly, Some(id)) if allowed.contains(&id) => Ok(()),
        (PeerPolicy::ValidatorsOnly, Some(id)) => Err(format!("peer {id} is not a validator or trusted peer")),
        (PeerPolicy::ValidatorsOnly, None) => Err("peer did not authenticate".into()),
    }
}

/// Identity a verified handshake proves.
pub fn identity(pk: &PublicKey) -> Address {
    address_of(pk)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAIN: &str = "tessarq-test";
    const G: Hash32 = Hash32([9; 32]);

    #[test]
    fn signature_binds_both_nonces_chain_and_key() {
        let (a, b) = (Keypair::from_seed([1; 32]), Keypair::from_seed([2; 32]));
        let (na, nb) = ([3u8; 32], [4u8; 32]);
        let sig = sign(&a, CHAIN, &G, &na, &nb);
        assert!(verify(a.public(), &sig, CHAIN, &G, &na, &nb), "b verifies a");
        assert!(!verify(a.public(), &sig, CHAIN, &G, &na, &[5; 32]), "replayed into a session with a different nonce");
        assert!(!verify(a.public(), &sig, CHAIN, &G, &nb, &na), "nonces swapped");
        assert!(!verify(a.public(), &sig, "other-chain", &G, &na, &nb), "other chain");
        assert!(!verify(a.public(), &sig, CHAIN, &Hash32([8; 32]), &na, &nb), "other genesis");
        assert!(!verify(b.public(), &sig, CHAIN, &G, &na, &nb), "claimed by a different key");
        let tx_sig = a.sign(ctx::TX, &transcript(CHAIN, &G, &na, &nb, a.public()));
        assert!(!verify(a.public(), &tx_sig, CHAIN, &G, &na, &nb), "signature from another context");
    }

    #[test]
    fn policy_and_pinning() {
        let v = Keypair::from_seed([1; 32]).address();
        let stranger = Keypair::from_seed([7; 32]).address();
        let allowed: BTreeSet<Address> = [v].into();
        assert!(admit(PeerPolicy::ValidatorsOnly, &allowed, Some(v), None).is_ok());
        assert!(admit(PeerPolicy::ValidatorsOnly, &allowed, Some(stranger), None).is_err());
        assert!(admit(PeerPolicy::ValidatorsOnly, &allowed, None, None).is_err());
        assert!(admit(PeerPolicy::Open, &allowed, None, None).is_ok());
        assert!(admit(PeerPolicy::Open, &allowed, Some(stranger), Some(v)).is_err(), "pinning applies under any policy");
        assert!(admit(PeerPolicy::ValidatorsOnly, &allowed, Some(v), Some(v)).is_ok());
    }

    #[test]
    fn peer_addresses() {
        let id = Keypair::from_seed([1; 32]).address();
        assert_eq!(PeerAddr::parse("127.0.0.1:26650").unwrap(), PeerAddr { node_id: None, addr: "127.0.0.1:26650".into() });
        assert_eq!(PeerAddr::parse(&format!("{id}@10.0.0.2:26650")).unwrap(), PeerAddr { node_id: Some(id), addr: "10.0.0.2:26650".into() });
        assert!(PeerAddr::parse("nothex@10.0.0.2:1").is_err());
    }
}
