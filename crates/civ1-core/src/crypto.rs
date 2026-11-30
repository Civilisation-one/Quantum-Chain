//! Post-quantum primitives: ML-DSA-65 (FIPS 204) signatures and SHA3-256 hashing.
//!
//! Every signature is bound to a domain context string (FIPS 204 `ctx`) so a signature
//! produced for one message class can never be replayed as another.

use std::fmt;

use borsh::{BorshDeserialize, BorshSerialize};
use ml_dsa::{EncodedVerifyingKey, ExpandedSigningKey, MlDsa65, Signature as MlSignature, VerifyingKey, B32};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use sha3::{Digest, Sha3_256};

pub const PUBLIC_KEY_LEN: usize = 1952;
pub const SIGNATURE_LEN: usize = 3309;

pub mod ctx {
    pub const TX: &[u8] = b"civ1/tx/v1";
    pub const VOTE: &[u8] = b"civ1/vote/v1";
    pub const PROPOSAL: &[u8] = b"civ1/proposal/v1";
    /// v2: the node also signs its class and whether it is simulated.
    pub const ENROLL: &[u8] = b"civ1/depin/enroll/v2";
    pub const EVENT: &[u8] = b"civ1/depin/event/v1";
    pub const HEARTBEAT: &[u8] = b"civ1/depin/heartbeat/v1";
    pub const P2P_HANDSHAKE: &[u8] = b"civ1/p2p/handshake/v1";
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, BorshSerialize, BorshDeserialize)]
pub struct Hash32(pub [u8; 32]);

pub type Address = Hash32;

impl Hash32 {
    pub const ZERO: Hash32 = Hash32([0; 32]);

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, String> {
        let bytes = hex::decode(s.trim_start_matches("0x")).map_err(|e| e.to_string())?;
        let arr: [u8; 32] = bytes.try_into().map_err(|_| "expected 32 bytes".to_string())?;
        Ok(Hash32(arr))
    }
}

impl fmt::Debug for Hash32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", &self.to_hex()[..12])
    }
}

impl fmt::Display for Hash32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Hash32 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Hash32 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Hash32::from_hex(&<String as Deserialize>::deserialize(d)?).map_err(de::Error::custom)
    }
}

/// Byte vectors that travel as hex in JSON and as length-prefixed bytes in borsh.
macro_rules! hex_bytes {
    ($name:ident) => {
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, BorshSerialize, BorshDeserialize)]
        pub struct $name(pub Vec<u8>);

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let h = hex::encode(&self.0[..self.0.len().min(6)]);
                write!(f, "{}({}..,{}B)", stringify!($name), h, self.0.len())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&hex::encode(&self.0))
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = <String as Deserialize>::deserialize(d)?;
                hex::decode(s.trim_start_matches("0x")).map($name).map_err(de::Error::custom)
            }
        }
    };
}

hex_bytes!(PublicKey);
hex_bytes!(Signature);
hex_bytes!(Bytes);

/// Domain-separated SHA3-256 over length-prefixed parts (no concatenation ambiguity).
pub fn hash_parts(domain: &[u8], parts: &[&[u8]]) -> Hash32 {
    let mut h = Sha3_256::new();
    h.update((domain.len() as u64).to_le_bytes());
    h.update(domain);
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p);
    }
    Hash32(h.finalize().into())
}

pub fn hash(domain: &[u8], data: &[u8]) -> Hash32 {
    hash_parts(domain, &[data])
}

/// Hash of a value's canonical borsh encoding.
pub fn hash_borsh<T: BorshSerialize>(domain: &[u8], value: &T) -> Hash32 {
    hash(domain, &borsh::to_vec(value).expect("borsh encoding into Vec cannot fail"))
}

/// Bytes from the operating system's secure random source.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("operating system RNG unavailable");
    b
}

pub fn address_of(pk: &PublicKey) -> Address {
    hash(b"civ1/address/v1", &pk.0)
}

/// An ML-DSA-65 key pair. Only the 32-byte seed is secret material worth storing.
pub struct Keypair {
    seed: [u8; 32],
    /// Boxed: the expanded key is tens of KB and must not live on small (1 MB) thread stacks.
    sk: Box<ExpandedSigningKey<MlDsa65>>,
    pk: PublicKey,
}

impl Clone for Keypair {
    fn clone(&self) -> Self {
        Keypair::from_seed(self.seed)
    }
}

impl fmt::Debug for Keypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Keypair({:?})", self.address())
    }
}

impl Keypair {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        let sk = Box::new(ExpandedSigningKey::<MlDsa65>::from_seed(&B32::from(seed)));
        let pk = PublicKey(sk.verifying_key().encode().to_vec());
        Keypair { seed, sk, pk }
    }

    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).expect("operating system RNG unavailable");
        Self::from_seed(seed)
    }

    pub fn seed(&self) -> [u8; 32] {
        self.seed
    }

    pub fn public(&self) -> &PublicKey {
        &self.pk
    }

    pub fn address(&self) -> Address {
        address_of(&self.pk)
    }

    /// Deterministic ML-DSA signature (FIPS 204 Algorithm 2, deterministic variant) under `context`.
    pub fn sign(&self, context: &[u8], msg: &[u8]) -> Signature {
        let sig = self.sk.sign_deterministic(msg, context).expect("context strings are < 255 bytes");
        Signature(sig.encode().to_vec())
    }
}

/// Verify an ML-DSA-65 signature, remembering the ones that hold (see `memo`).
pub fn verify(pk: &PublicKey, context: &[u8], msg: &[u8], sig: &Signature) -> bool {
    if !memo::enabled() {
        return verify_uncached(pk, context, msg, sig);
    }
    let key = memo::key(pk, context, msg, sig);
    if memo::contains(&key) {
        return true;
    }
    let ok = verify_uncached(pk, context, msg, sig);
    if ok {
        memo::insert(key);
    }
    ok
}

/// One signature to check: what `verify` takes, with the message owned so jobs can cross threads.
pub struct SigJob<'a> {
    pub public_key: &'a PublicKey,
    pub context: &'static [u8],
    pub message: Vec<u8>,
    pub signature: &'a Signature,
}

/// Check many signatures on every available core, so that the checks made afterwards, one by one
/// and in order, find the valid ones already remembered. Nothing is returned and nothing is
/// decided here: a signature that fails is simply not remembered, and the sequential check
/// rejects it in its place with its own error. A node that receives a block it has not seen the
/// transactions of (catching up, or replaying its log at start-up) spends nearly all its time on
/// signatures; this spreads that time over the cores.
pub fn verify_all(jobs: &[SigJob<'_>]) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(jobs.len() / MIN_JOBS_PER_THREAD);
    if threads < 2 || !memo::enabled() || cfg!(target_arch = "wasm32") {
        return; // the sequential checks will do the work
    }
    std::thread::scope(|scope| {
        for chunk in jobs.chunks(jobs.len().div_ceil(threads)) {
            scope.spawn(move || {
                for j in chunk {
                    verify(j.public_key, j.context, &j.message, j.signature);
                }
            });
        }
    });
}

/// Below this many signatures per thread, starting threads costs more than it saves.
const MIN_JOBS_PER_THREAD: usize = 4;

/// Signatures that have verified in this process.
///
/// A node checks the same signature several times over: when it admits a transaction, when it
/// builds or validates a block holding it, and when it applies that block. A check is a pure
/// function of four byte strings (public key, context, message, signature), and costs about
/// 0.2 ms. So a check that succeeded is remembered under the SHA3-256 of exactly those four
/// strings, each length-prefixed, and is not repeated.
///
/// This cannot change what the chain accepts. An entry exists only because `verify_uncached`
/// returned true for those exact bytes; a different key, context, message or signature has a
/// different entry. Failures are never remembered. The memory is not part of `State`: it is not
/// serialised, hashed or compared, it is bounded, and losing it costs time and nothing else.
pub mod memo {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, MutexGuard, OnceLock};

    use super::{hash_parts, Hash32, PublicKey, Signature};

    /// Entries per generation. Two generations are kept, so between this many and twice this
    /// many of the most recent successes are remembered: about 4 MB at most.
    pub const GENERATION: usize = 1 << 16;

    #[derive(Default)]
    pub(super) struct Memo {
        young: HashSet<Hash32>,
        old: HashSet<Hash32>,
    }

    impl Memo {
        pub(super) fn contains(&self, key: &Hash32) -> bool {
            self.young.contains(key) || self.old.contains(key)
        }

        /// Remember `key`. When the young generation is full it becomes the old one, and what
        /// was old is forgotten.
        pub(super) fn insert(&mut self, key: Hash32, generation: usize) {
            if self.young.len() >= generation {
                self.old = std::mem::take(&mut self.young);
            }
            self.young.insert(key);
        }

        pub(super) fn len(&self) -> usize {
            self.young.len() + self.old.len()
        }
    }

    static ENABLED: AtomicBool = AtomicBool::new(true);
    static MEMO: OnceLock<Mutex<Memo>> = OnceLock::new();

    fn lock() -> MutexGuard<'static, Memo> {
        // A panic can't leave the sets half-written, so a poisoned lock is still good.
        MEMO.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn key(pk: &PublicKey, context: &[u8], msg: &[u8], sig: &Signature) -> Hash32 {
        hash_parts(b"civ1/sig-memo/v1", &[&pk.0, context, msg, &sig.0])
    }

    pub(super) fn contains(key: &Hash32) -> bool {
        lock().contains(key)
    }

    pub(super) fn insert(key: Hash32) {
        lock().insert(key, GENERATION);
    }

    pub fn enabled() -> bool {
        ENABLED.load(Ordering::Relaxed)
    }

    /// Turn remembering off or on for the whole process. For measurements and for tests that
    /// compare the two; a node never calls it.
    pub fn set_enabled(on: bool) {
        ENABLED.store(on, Ordering::Relaxed);
    }

    /// Forget everything: what a freshly started node knows.
    pub fn clear() {
        *lock() = Memo::default();
    }

    /// How many successes are remembered now.
    pub fn len() -> usize {
        lock().len()
    }
}

/// The check itself, every time.
pub fn verify_uncached(pk: &PublicKey, context: &[u8], msg: &[u8], sig: &Signature) -> bool {
    if pk.0.len() != PUBLIC_KEY_LEN || sig.0.len() != SIGNATURE_LEN {
        return false;
    }
    let Ok(enc) = EncodedVerifyingKey::<MlDsa65>::try_from(pk.0.as_slice()) else {
        return false;
    };
    let vk = VerifyingKey::<MlDsa65>::decode(&enc);
    let Ok(s) = MlSignature::<MlDsa65>::try_from(sig.0.as_slice()) else {
        return false;
    };
    vk.verify_with_context(msg, context, &s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify_and_domain_separation() {
        let kp = Keypair::from_seed([1; 32]);
        let sig = kp.sign(ctx::TX, b"payload");
        assert_eq!(sig.0.len(), SIGNATURE_LEN);
        assert!(verify(kp.public(), ctx::TX, b"payload", &sig));
        assert!(!verify(kp.public(), ctx::VOTE, b"payload", &sig), "context must bind");
        assert!(!verify(kp.public(), ctx::TX, b"payloae", &sig));
        let other = Keypair::from_seed([2; 32]);
        assert!(!verify(other.public(), ctx::TX, b"payload", &sig));
        let mut bad = sig.clone();
        bad.0[100] ^= 1;
        assert!(!verify(kp.public(), ctx::TX, b"payload", &bad));
        assert!(!verify(kp.public(), ctx::TX, b"payload", &Signature(vec![0; 10])));
    }

    /// What is remembered is a success for exactly those bytes. Change the key, the context, the
    /// message or the signature and the check is made afresh, fails, and is not remembered.
    #[test]
    fn remembered_verifications_are_exact() {
        let (kp, other) = (Keypair::from_seed([3; 32]), Keypair::from_seed([4; 32]));
        let sig = kp.sign(ctx::TX, b"message");
        let mut bad = sig.clone();
        bad.0[7] ^= 0x80;
        assert!(verify(kp.public(), ctx::TX, b"message", &sig));
        assert!(memo::contains(&memo::key(kp.public(), ctx::TX, b"message", &sig)), "a success is remembered");
        for _ in 0..2 {
            let changed: [(&PublicKey, &[u8], &[u8], &Signature); 4] = [
                (other.public(), ctx::TX, b"message", &sig),
                (kp.public(), ctx::VOTE, b"message", &sig),
                (kp.public(), ctx::TX, b"messagf", &sig),
                (kp.public(), ctx::TX, b"message", &bad),
            ];
            for (pk, c, m, s) in changed {
                assert!(!verify(pk, c, m, s));
                assert!(!verify_uncached(pk, c, m, s));
                assert!(!memo::contains(&memo::key(pk, c, m, s)), "a failure is never remembered");
            }
            assert!(verify(kp.public(), ctx::TX, b"message", &sig), "and the remembered success still holds");
        }
        assert!(verify_uncached(kp.public(), ctx::TX, b"message", &sig));
        // The four parts are length-prefixed: a byte can't move from one to the next unnoticed.
        assert_ne!(memo::key(kp.public(), b"ab", b"c", &sig), memo::key(kp.public(), b"a", b"bc", &sig));
    }

    #[test]
    fn checking_many_at_once_remembers_the_valid_and_only_the_valid() {
        let keys: Vec<Keypair> = (0..24).map(|i| Keypair::from_seed([40 + i; 32])).collect();
        let sigs: Vec<Signature> = keys
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let mut s = k.sign(ctx::EVENT, &[i as u8; 9]);
                if i % 3 == 0 {
                    s.0[i] ^= 1; // every third signature is forged
                }
                s
            })
            .collect();
        let jobs: Vec<SigJob> = keys
            .iter()
            .zip(&sigs)
            .enumerate()
            .map(|(i, (k, s))| SigJob { public_key: k.public(), context: ctx::EVENT, message: vec![i as u8; 9], signature: s })
            .collect();
        verify_all(&jobs);
        for (i, j) in jobs.iter().enumerate() {
            let valid = i % 3 != 0;
            assert_eq!(verify(j.public_key, j.context, &j.message, j.signature), valid, "job {i}");
            assert_eq!(memo::contains(&memo::key(j.public_key, j.context, &j.message, j.signature)), valid, "job {i}");
        }
        verify_all(&[]); // nothing to do is fine
    }

    #[test]
    fn the_memory_is_bounded_and_forgets_the_oldest() {
        let key = |i: u32| hash(b"test", &i.to_le_bytes());
        let mut m = memo::Memo::default();
        for i in 0..10 {
            m.insert(key(i), 4);
            assert!(m.contains(&key(i)));
            assert!(m.len() <= 8, "never more than two generations");
        }
        // Generations of 4: keys 0..4 were forgotten when 8 arrived; 4..8 are old, 8..10 young.
        assert!((4..10).all(|i| m.contains(&key(i))) && (0..4).all(|i| !m.contains(&key(i))));
    }

    #[test]
    fn keys_are_deterministic_from_seed() {
        assert_eq!(Keypair::from_seed([9; 32]).public(), Keypair::from_seed([9; 32]).public());
        assert_ne!(Keypair::from_seed([9; 32]).address(), Keypair::from_seed([8; 32]).address());
    }

    #[test]
    fn hash_parts_is_unambiguous() {
        assert_ne!(hash_parts(b"d", &[b"ab", b"c"]), hash_parts(b"d", &[b"a", b"bc"]));
        assert_ne!(hash(b"d1", b"x"), hash(b"d2", b"x"));
    }
}
