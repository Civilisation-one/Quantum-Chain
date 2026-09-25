//! Compact sparse Merkle tree over 256-bit keys: the authenticated structure behind the state root.
//!
//! - Canonical: a subtree holding exactly one leaf *is* that leaf (no chain of single-child
//!   branches above it), and an empty subtree hashes to zero. The root therefore depends only on
//!   the key/value set, never on the order of updates, so an incrementally maintained tree and one
//!   rebuilt from scratch always agree.
//! - Persistent: nodes are shared through `Arc`, so cloning a tree is O(1) and an update copies and
//!   rehashes only the path to its key (about log2(n) hashes).
//! - Proofs are the sibling hashes along the path, one per depth from the root to the leaf.

use std::sync::Arc;

use crate::crypto::{hash_parts, Hash32};

#[derive(Debug)]
enum Node {
    Leaf { key: Hash32, value: Hash32, hash: Hash32 },
    Branch { children: [Option<Arc<Node>>; 2], hash: Hash32 },
}

impl Node {
    fn hash(&self) -> Hash32 {
        match self {
            Node::Leaf { hash, .. } | Node::Branch { hash, .. } => *hash,
        }
    }
}

type Link = Option<Arc<Node>>;

fn link_hash(l: &Link) -> Hash32 {
    l.as_ref().map_or(Hash32::ZERO, |n| n.hash())
}

pub fn leaf_hash(key: &Hash32, value: &Hash32) -> Hash32 {
    hash_parts(b"tessarq/smt/leaf/v1", &[&key.0, &value.0])
}

fn branch_hash(left: &Hash32, right: &Hash32) -> Hash32 {
    hash_parts(b"tessarq/smt/node/v1", &[&left.0, &right.0])
}

/// Bit `depth` of `key`, most significant bit first.
fn bit(key: &Hash32, depth: usize) -> usize {
    ((key.0[depth / 8] >> (7 - depth % 8)) & 1) as usize
}

fn leaf(key: Hash32, value: Hash32) -> Arc<Node> {
    Arc::new(Node::Leaf { key, value, hash: leaf_hash(&key, &value) })
}

/// Canonical branch: an empty pair vanishes and a lone leaf moves up in place of the branch.
fn branch(children: [Link; 2]) -> Link {
    match &children {
        [None, None] => None,
        [Some(n), None] | [None, Some(n)] if matches!(**n, Node::Leaf { .. }) => Some(n.clone()),
        _ => {
            let hash = branch_hash(&link_hash(&children[0]), &link_hash(&children[1]));
            Some(Arc::new(Node::Branch { children, hash }))
        }
    }
}

/// Two leaves with distinct keys, placed under a common subtree at `depth`.
fn split(depth: usize, a: Arc<Node>, a_key: &Hash32, b: Arc<Node>, b_key: &Hash32) -> Arc<Node> {
    let (ba, bb) = (bit(a_key, depth), bit(b_key, depth));
    let mut children: [Link; 2] = [None, None];
    if ba != bb {
        children[ba] = Some(a);
        children[bb] = Some(b);
    } else {
        children[ba] = Some(split(depth + 1, a, a_key, b, b_key));
    }
    let hash = branch_hash(&link_hash(&children[0]), &link_hash(&children[1]));
    Arc::new(Node::Branch { children, hash })
}

fn set(node: &Link, depth: usize, key: &Hash32, value: Option<Hash32>) -> Link {
    let Some(n) = node else { return value.map(|v| leaf(*key, v)) };
    match &**n {
        Node::Leaf { key: k, .. } if k == key => value.map(|v| leaf(*key, v)),
        Node::Leaf { key: k, .. } => match value {
            None => node.clone(), // deleting an absent key
            Some(v) => Some(split(depth, n.clone(), k, leaf(*key, v), key)),
        },
        Node::Branch { children, .. } => {
            let b = bit(key, depth);
            let mut next = children.clone();
            next[b] = set(&children[b], depth + 1, key, value);
            branch(next)
        }
    }
}

fn build(items: &[(Hash32, Hash32)], depth: usize) -> Link {
    match items {
        [] => None,
        [(k, v)] => Some(leaf(*k, *v)),
        _ => {
            let mid = items.partition_point(|(k, _)| bit(k, depth) == 0);
            branch([build(&items[..mid], depth + 1), build(&items[mid..], depth + 1)])
        }
    }
}

#[derive(Clone, Default)]
pub struct Smt {
    root: Link,
}

impl std::fmt::Debug for Smt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Smt({:?})", self.root())
    }
}

impl PartialEq for Smt {
    fn eq(&self, other: &Self) -> bool {
        self.root() == other.root()
    }
}
impl Eq for Smt {}

impl Smt {
    /// Build from entries in O(n) hashes. Keys must be distinct.
    pub fn from_entries(mut items: Vec<(Hash32, Hash32)>) -> Smt {
        items.sort_unstable_by_key(|(k, _)| *k);
        debug_assert!(items.windows(2).all(|w| w[0].0 != w[1].0), "duplicate keys");
        Smt { root: build(&items, 0) }
    }

    pub fn root(&self) -> Hash32 {
        link_hash(&self.root)
    }

    /// Insert, update (`Some`) or delete (`None`) the value at `key`.
    pub fn set(&mut self, key: &Hash32, value: Option<Hash32>) {
        self.root = set(&self.root, 0, key, value);
    }

    /// Inclusion proof: the value at `key` and the sibling hashes from the root down to it.
    pub fn prove(&self, key: &Hash32) -> Option<(Hash32, Vec<Hash32>)> {
        let mut siblings = Vec::new();
        let mut node = self.root.as_ref()?;
        loop {
            match &**node {
                Node::Leaf { key: k, value, .. } => return (k == key).then_some((*value, siblings)),
                Node::Branch { children, .. } => {
                    let b = bit(key, siblings.len());
                    siblings.push(link_hash(&children[1 - b]));
                    node = children[b].as_ref()?;
                }
            }
        }
    }
}

/// The root implied by an inclusion proof of `value` at `key`.
pub fn root_from_proof(key: &Hash32, value: &Hash32, siblings: &[Hash32]) -> Hash32 {
    let mut h = leaf_hash(key, value);
    for (depth, sibling) in siblings.iter().enumerate().rev() {
        h = if bit(key, depth) == 0 { branch_hash(&h, sibling) } else { branch_hash(sibling, &h) };
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::hash;
    use std::collections::BTreeMap;

    fn k(i: u64) -> Hash32 {
        hash(b"test/key", &i.to_le_bytes())
    }
    fn v(i: u64) -> Hash32 {
        hash(b"test/value", &i.to_le_bytes())
    }

    #[test]
    fn empty_and_single() {
        let mut t = Smt::default();
        assert_eq!(t.root(), Hash32::ZERO);
        t.set(&k(1), Some(v(1)));
        assert_eq!(t.root(), leaf_hash(&k(1), &v(1)));
        t.set(&k(1), None);
        assert_eq!(t.root(), Hash32::ZERO);
    }

    #[test]
    fn incremental_matches_rebuild_in_any_order_and_proofs_verify() {
        let mut rng = 0x9e3779b97f4a7c15u64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let mut model: BTreeMap<Hash32, Hash32> = BTreeMap::new();
        let mut t = Smt::default();
        for step in 0..3000u64 {
            let key = k(next() % 400);
            let value = (next() % 5 != 0).then(|| v(step)); // ~20% deletes
            t.set(&key, value);
            match value {
                Some(val) => model.insert(key, val),
                None => model.remove(&key),
            };
            if step % 250 == 0 {
                let rebuilt = Smt::from_entries(model.iter().map(|(a, b)| (*a, *b)).collect());
                assert_eq!(t.root(), rebuilt.root(), "history independence at step {step}");
            }
        }
        // Inserting the final set in reverse order gives the same root.
        let mut reversed = Smt::default();
        for (key, val) in model.iter().rev() {
            reversed.set(key, Some(*val));
        }
        assert_eq!(t.root(), reversed.root());

        for (key, val) in &model {
            let (got, siblings) = t.prove(key).expect("present key has a proof");
            assert_eq!(got, *val);
            assert_eq!(root_from_proof(key, val, &siblings), t.root());
            assert_ne!(root_from_proof(key, &v(999_999), &siblings), t.root(), "wrong value");
            if !siblings.is_empty() {
                assert_ne!(root_from_proof(key, val, &siblings[1..]), t.root(), "truncated proof");
                let mut bad = siblings.clone();
                bad[0].0[0] ^= 1;
                assert_ne!(root_from_proof(key, val, &bad), t.root(), "tampered sibling");
            }
        }
        let absent = (0..).map(k).find(|x| !model.contains_key(x)).unwrap();
        assert!(t.prove(&absent).is_none());
    }

    #[test]
    fn clones_are_independent() {
        let mut a = Smt::from_entries((0..50).map(|i| (k(i), v(i))).collect());
        let before = a.root();
        let b = a.clone();
        a.set(&k(7), Some(v(1000)));
        assert_eq!(b.root(), before);
        assert_ne!(a.root(), before);
    }
}
