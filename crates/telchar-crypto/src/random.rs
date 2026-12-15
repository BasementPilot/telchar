//! Random bytes for keys, salts and initialization vectors.
//!
//! The standard library has no stable interface to the operating system's
//! random number generator. [`Random::from_system`] therefore uses
//!
//! - `/dev/urandom` on Unix;
//! - on Windows, the keys of [`std::hash::RandomState`]. The standard
//!   library takes 128 bits per thread from the system generator
//!   (`ProcessPrng`). Several new threads supply independent keys, and
//!   SHA-512 condenses what can be learnt from them into the seed. This is
//!   how std works, not something it promises; see ADR 0006.
//!
//! Other systems report [`EntropyUnavailable`]; there, and wherever the
//! application has a better source, use [`Random::from_seed`].

use crate::sha2::sha512;

/// The operating system's random numbers cannot be obtained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntropyUnavailable(pub String);

impl std::fmt::Display for EntropyUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no random numbers from the operating system: {}", self.0)
    }
}

impl std::error::Error for EntropyUnavailable {}

/// A deterministic generator with a secret state: every step hashes the
/// state with SHA-512, outputs one half and keeps the other, so earlier
/// output cannot be computed from the current state.
#[derive(Clone)]
pub struct Random {
    state: [u8; 32],
}

impl std::fmt::Debug for Random {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Random(..)")
    }
}

impl Random {
    /// A generator seeded by the operating system.
    pub fn from_system() -> Result<Self, EntropyUnavailable> {
        Ok(Self::from_seed(&system_seed()?))
    }

    /// A generator whose output depends only on `seed`.
    ///
    /// The seed shall be secret, contain at least 256 bits of entropy and be
    /// used only once. A fixed seed is acceptable only for tests.
    #[must_use]
    pub fn from_seed(seed: &[u8]) -> Self {
        Self { state: Self::halves(&sha512(seed)).0 }
    }

    fn halves(digest: &[u8; 64]) -> ([u8; 32], [u8; 32]) {
        (std::array::from_fn(|i| digest[i]), std::array::from_fn(|i| digest[i + 32]))
    }

    /// Fills `out` with random bytes.
    pub fn fill(&mut self, out: &mut [u8]) {
        for chunk in out.chunks_mut(32) {
            let (state, output) = Self::halves(&sha512(&self.state));
            self.state = state;
            chunk.copy_from_slice(&output[..chunk.len()]);
        }
    }

    /// `N` random bytes.
    pub fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0; N];
        self.fill(&mut out);
        out
    }
}

#[cfg(unix)]
fn system_seed() -> Result<Vec<u8>, EntropyUnavailable> {
    use std::io::Read;
    let mut seed = vec![0; 64];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut seed))
        .map_err(|e| EntropyUnavailable(format!("/dev/urandom: {e}")))?;
    Ok(seed)
}

#[cfg(windows)]
fn system_seed() -> Result<Vec<u8>, EntropyUnavailable> {
    use std::hash::{BuildHasher, RandomState};
    /// 128 bits each; twice the 256 bits a key needs.
    const THREADS: usize = 4;
    let mut seed = Vec::with_capacity(THREADS * 32);
    for _ in 0..THREADS {
        let keys = std::thread::Builder::new()
            .spawn(|| {
                let state = RandomState::new();
                [0u64, 1, 2, 3].map(|n| state.hash_one(n))
            })
            .map_err(|e| EntropyUnavailable(format!("cannot start a thread: {e}")))?
            .join()
            .map_err(|_| EntropyUnavailable("a thread failed".into()))?;
        seed.extend(keys.iter().flat_map(|k| k.to_le_bytes()));
    }
    Ok(seed)
}

#[cfg(not(any(unix, windows)))]
fn system_seed() -> Result<Vec<u8>, EntropyUnavailable> {
    Err(EntropyUnavailable("this system is not supported; supply a seed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn system_generators_differ() {
        let mut all = BTreeSet::new();
        for _ in 0..20 {
            let mut random = Random::from_system().unwrap();
            for _ in 0..50 {
                assert!(all.insert(random.bytes::<16>()));
            }
        }
    }

    /// Every thread contributes keys of its own.
    #[test]
    fn system_seed_does_not_repeat() {
        let seeds: Vec<u8> = (0..20).flat_map(|_| system_seed().unwrap()).collect();
        let words: BTreeSet<&[u8]> = seeds.chunks(8).collect();
        assert_eq!(words.len(), seeds.len() / 8);
    }

    #[test]
    fn seeded_generator_is_reproducible() {
        let (mut a, mut b) = (Random::from_seed(b"seed"), Random::from_seed(b"seed"));
        assert_eq!(a.bytes::<100>(), b.bytes::<100>());
        assert_ne!(a.bytes::<32>(), Random::from_seed(b"other").bytes::<32>());
        assert_eq!(format!("{a:?}"), "Random(..)", "the state is secret");
        let ones: u32 = a.bytes::<10_000>().iter().map(|b| b.count_ones()).sum();
        assert!((39_000..41_000).contains(&ones), "{ones}");
    }
}
