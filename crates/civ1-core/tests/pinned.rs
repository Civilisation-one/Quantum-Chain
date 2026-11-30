//! The chain's identity, pinned.
//!
//! Every value below is a function of the cryptography and the encodings alone: a key from a
//! fixed seed, a signature over fixed bytes, a transaction hash, the hash of a fixed genesis and
//! the state root that genesis produces. A node that computes any of them differently is on
//! another chain, and cannot verify this one's blocks.
//!
//! This test is meant to fail when that happens by accident: a dependency update that changes
//! ML-DSA or SHA3 output, a reordered field, a changed default in the genesis parameters, a
//! renamed signing context. If a value changes and the change is intended, it is a new chain:
//! say so in CHANGELOG.md and replace the value. If it is not intended, the change that caused
//! it must not ship. Never update a value here to make the test pass without knowing which.

mod common;

use civ1_core::crypto::{self, ctx, Keypair};
use civ1_core::state::State;
use civ1_core::types::{Transaction, TxPayload};

fn key() -> Keypair {
    Keypair::from_seed([7; 32])
}

#[test]
fn a_seed_gives_the_same_key_and_address() {
    let k = key();
    assert_eq!(k.public().0.len(), crypto::PUBLIC_KEY_LEN);
    assert_eq!(crypto::hash(b"civ1/test/pinned/v1", &k.public().0).to_hex(), PUBLIC_KEY_DIGEST, "ML-DSA-65 key generation from a seed changed");
    assert_eq!(k.address().to_hex(), ADDRESS, "the address of a public key changed");
}

#[test]
fn signing_is_deterministic_and_gives_the_same_signature() {
    let sig = key().sign(ctx::TX, b"civ1 pinned message");
    assert_eq!(sig.0.len(), crypto::SIGNATURE_LEN);
    assert_eq!(crypto::hash(b"civ1/test/pinned/v1", &sig.0).to_hex(), SIGNATURE_DIGEST, "ML-DSA-65 deterministic signing changed");
    assert!(crypto::verify_uncached(key().public(), ctx::TX, b"civ1 pinned message", &sig));
}

#[test]
fn a_transaction_has_the_same_hash() {
    let tx = Transaction {
        chain_id: common::CHAIN_ID.into(),
        sender_public_key: key().public().clone(),
        nonce: 3,
        fee: 1_000_000,
        payload: TxPayload::Transfer { to: common::user_key(0).address(), amount: 42 },
    }
    .sign(&key());
    assert_eq!(tx.hash().to_hex(), TX_HASH, "the encoding, signature or hash of a transaction changed");
}

#[test]
fn a_genesis_has_the_same_hash_and_state_root() {
    let g = common::genesis(4);
    assert_eq!(g.hash().to_hex(), GENESIS_HASH, "the genesis encoding, the default parameters or the allocation changed");
    let state = State::from_genesis(&g).unwrap();
    assert_eq!(state.state_root().to_hex(), GENESIS_STATE_ROOT, "the state encoding or the state tree changed");
    assert_eq!(state.state_root(), state.state_root_from_scratch());
}

const PUBLIC_KEY_DIGEST: &str = "50d2a87fda9c07525a31e22a4a7c7aff9285f906ac13fae510dc83e02a85b3a3";
const ADDRESS: &str = "4466579fa143300910d7899bb6f2c60d1c625b5e7294523ac6450fa8133bc8a7";
const SIGNATURE_DIGEST: &str = "59d04c6c24a1d7acb2194eeab647547a205e43f2d0108d5a5fd986e1cd447e4d";
const TX_HASH: &str = "78e846ce6780910e178d618a11f1f0401ff970ba43752a85a43a14109e4faa42";
const GENESIS_HASH: &str = "ac9587e35a3d96006ce29ae6c48154eb74e261aba4ad08143e549ddf548ef68a";
const GENESIS_STATE_ROOT: &str = "e82589d22986b06f8cb6404d43b384797f64621ceb6262a55ae07f09a9df5756";
