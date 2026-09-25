//! Binary SHA3 Merkle tree with domain-separated leaves/nodes. An odd node at the end of a
//! level is promoted unchanged, so proofs carry no padding siblings.

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::crypto::{hash, hash_parts, Hash32};

pub fn leaf_hash(data: &[u8]) -> Hash32 {
    hash(b"tessarq/merkle/leaf", data)
}

fn node_hash(l: &Hash32, r: &Hash32) -> Hash32 {
    hash_parts(b"tessarq/merkle/node", &[&l.0, &r.0])
}

pub fn root(leaves: &[Hash32]) -> Hash32 {
    if leaves.is_empty() {
        return hash(b"tessarq/merkle/empty", &[]);
    }
    let mut level = leaves.to_vec();
    while level.len() > 1 {
        level = level.chunks(2).map(|c| if c.len() == 2 { node_hash(&c[0], &c[1]) } else { c[0] }).collect();
    }
    level[0]
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct MerkleProof {
    pub index: u64,
    pub leaf_count: u64,
    pub siblings: Vec<Hash32>,
}

pub fn prove(leaves: &[Hash32], index: usize) -> Option<MerkleProof> {
    if index >= leaves.len() {
        return None;
    }
    let mut siblings = Vec::new();
    let mut level = leaves.to_vec();
    let mut idx = index;
    while level.len() > 1 {
        let sib = idx ^ 1;
        if sib < level.len() {
            siblings.push(level[sib]);
        }
        level = level.chunks(2).map(|c| if c.len() == 2 { node_hash(&c[0], &c[1]) } else { c[0] }).collect();
        idx /= 2;
    }
    Some(MerkleProof { index: index as u64, leaf_count: leaves.len() as u64, siblings })
}

pub fn verify(root_hash: &Hash32, leaf: &Hash32, proof: &MerkleProof) -> bool {
    if proof.index >= proof.leaf_count {
        return false;
    }
    let (mut idx, mut len) = (proof.index, proof.leaf_count);
    let mut acc = *leaf;
    let mut sibs = proof.siblings.iter();
    while len > 1 {
        let sib = idx ^ 1;
        if sib < len {
            let Some(s) = sibs.next() else { return false };
            acc = if idx % 2 == 0 { node_hash(&acc, s) } else { node_hash(s, &acc) };
        }
        idx /= 2;
        len = len.div_ceil(2);
    }
    sibs.next().is_none() && acc == *root_hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_leaf_proves_for_many_sizes() {
        for n in 1..40usize {
            let leaves: Vec<_> = (0..n).map(|i| leaf_hash(&(i as u64).to_le_bytes())).collect();
            let r = root(&leaves);
            for i in 0..n {
                let p = prove(&leaves, i).unwrap();
                assert!(verify(&r, &leaves[i], &p), "n={n} i={i}");
                let other = leaf_hash(b"forged");
                assert!(!verify(&r, &other, &p));
                let mut moved = p.clone();
                moved.index = (moved.index + 1) % n as u64;
                if n > 1 {
                    assert!(!verify(&r, &leaves[i], &moved), "index must bind n={n} i={i}");
                }
            }
        }
    }
}
