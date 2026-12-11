//! 4096-bit Binary Spatter Code Hyperdimensional Computing (HDC) engine.
//!
//! Uses `[u64; 64]` bit-packed hypervectors for zero-GPU, L1-cache-friendly
//! associative memory:
//! - `from_seed`: deterministic FNV-1a + SplitMix64 quasi-orthogonal basis vectors
//! - `bind`: bitwise XOR (exact self-inverse, distributes over bundle & permute)
//! - `permute`: exact cyclic bit rotation across all 4096 bits
//! - `bundle`: bitwise majority vote with deterministic, order-independent tie-breaker
//! - `similarity`: normalized POPCNT Hamming similarity in `[0.0, 1.0]` (~0.50 for random pairs)

/// Total dimensionality of each hypervector in bits.
pub const HYPERVECTOR_BITS: usize = 4096;

/// Number of `u64` words per hypervector (`4096 / 64`).
pub const HYPERVECTOR_WORDS: usize = 64;

/// Serialized byte length of a hypervector (`4096 / 8`).
pub const HYPERVECTOR_BYTES: usize = 512;

/// A 4096-bit binary hypervector stored as 64 `u64` words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HyperVector {
    pub words: [u64; 64],
}

impl Default for HyperVector {
    fn default() -> Self {
        Self::zero()
    }
}

#[inline]
fn fnv1a_64(bytes: &[u8], offset_basis: u64) -> u64 {
    let mut hash = offset_basis;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

#[inline]
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl HyperVector {
    /// Returns the all-zero 4096-bit hypervector.
    pub const fn zero() -> Self {
        Self { words: [0u64; 64] }
    }

    /// Deterministically generates a quasi-orthogonal 4096-bit hypervector
    /// from an arbitrary label using FNV-1a hashing and SplitMix64 expansion.
    pub fn from_seed(label: &str) -> Self {
        let bytes = label.as_bytes();
        let h1 = fnv1a_64(bytes, 0xCBF2_9CE4_8422_2325);
        let h2 = fnv1a_64(bytes, 0xAF63_DC4C_8601_EC8C ^ (bytes.len() as u64));
        let mut state = h1 ^ h2.rotate_left(17) ^ 0xD6E8_FEB8_6659_FD93;

        // Warm up generator to eliminate any low-entropy seed correlation
        let _ = splitmix64(&mut state);
        let mut words = [0u64; 64];
        for w in &mut words {
            *w = splitmix64(&mut state);
        }
        Self { words }
    }

    /// Binds two hypervectors via bitwise XOR (`a ⊕ b`).
    ///
    /// Self-inverse: `a.bind(&b).bind(&b) == a`.
    pub fn bind(&self, other: &Self) -> Self {
        let mut words = [0u64; 64];
        for (dst, (&a, &b)) in words.iter_mut().zip(self.words.iter().zip(&other.words)) {
            *dst = a ^ b;
        }
        Self { words }
    }

    /// Cyclically rotates all 4096 bits by `shift` positions.
    ///
    /// Preserves Hamming weight and distance; `v.permute(k).permute(4096 - k) == v`.
    pub fn permute(&self, shift: usize) -> Self {
        let s = shift % HYPERVECTOR_BITS;
        if s == 0 {
            return *self;
        }

        let word_shift = s / 64;
        let bit_shift = s % 64;
        let mut words = [0u64; 64];

        if bit_shift == 0 {
            for (i, dst) in words.iter_mut().enumerate() {
                let src_idx = (i + 64 - word_shift) % 64;
                *dst = self.words[src_idx];
            }
        } else {
            let inv_bits = 64 - bit_shift;
            for (i, dst) in words.iter_mut().enumerate() {
                let curr_idx = (i + 64 - word_shift) % 64;
                let prev_idx = (i + 64 - word_shift - 1) % 64;
                *dst = (self.words[curr_idx] << bit_shift) | (self.words[prev_idx] >> inv_bits);
            }
        }

        Self { words }
    }

    /// Superposes (bundles) a slice of hypervectors via bitwise majority vote
    /// with a deterministic, order-independent tie-breaker for even counts.
    pub fn bundle(vectors: &[Self]) -> Self {
        let n = vectors.len();
        if n == 0 {
            return Self::zero();
        }
        if n == 1 {
            return vectors[0];
        }

        // Order-independent seed for breaking exact 50/50 ties when `n` is even.
        let mut tie_seed = (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for v in vectors {
            tie_seed = tie_seed
                .wrapping_add(v.words[0].rotate_left(13))
                .wrapping_add(v.words[31].rotate_right(7))
                .wrapping_add(v.words[63]);
        }

        let half = n / 2;
        let is_even = n.is_multiple_of(2);
        let mut out = [0u64; 64];

        for (w_idx, out_word) in out.iter_mut().enumerate() {
            let tie_mask = splitmix64(&mut tie_seed);
            let mut counts = [0u32; 64];

            for v in vectors {
                let mut bits = v.words[w_idx];
                while bits != 0 {
                    let tz = bits.trailing_zeros() as usize;
                    counts[tz] += 1;
                    bits &= bits - 1;
                }
            }

            let mut word = 0u64;
            for (bit, &cnt) in counts.iter().enumerate() {
                let c = cnt as usize;
                let set = if c > half {
                    true
                } else if is_even && c == half {
                    ((tie_mask >> bit) & 1) == 1
                } else {
                    false
                };
                if set {
                    word |= 1u64 << bit;
                }
            }
            *out_word = word;
        }

        Self { words: out }
    }

    /// Computes raw Hamming distance (number of differing bits in `0..=4096`).
    #[inline]
    pub fn hamming_distance(&self, other: &Self) -> u32 {
        let mut dist = 0u32;
        for i in 0..64 {
            dist += (self.words[i] ^ other.words[i]).count_ones();
        }
        dist
    }

    /// Normalized Hamming similarity: `1.0 - hamming_distance / 4096.0`.
    ///
    /// Range is `0.0..=1.0`. Identical vectors yield `1.0`; unrelated random
    /// vectors cluster tightly around `0.50` (std dev ≈ `0.0078`).
    #[inline]
    pub fn similarity(&self, other: &Self) -> f64 {
        1.0 - (self.hamming_distance(other) as f64) / (HYPERVECTOR_BITS as f64)
    }

    /// Serializes the hypervector into 512 little-endian bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HYPERVECTOR_BYTES);
        for w in self.words {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out
    }

    /// Deserializes a 512-byte little-endian slice into a `HyperVector`.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != HYPERVECTOR_BYTES {
            return None;
        }
        let mut words = [0u64; 64];
        let (chunks, remainder) = bytes.as_chunks::<8>();
        if !remainder.is_empty() || chunks.len() != 64 {
            return None;
        }
        for (dst, &chunk) in words.iter_mut().zip(chunks) {
            *dst = u64::from_le_bytes(chunk);
        }
        Some(Self { words })
    }
}

/// Encodes a directed relational triple `(subject, predicate, object)` into a
/// single role-bound 4096-bit hypervector:
/// `subj ⊕ permute(pred, 1) ⊕ permute(obj, 2)`.
pub fn encode_relation(subj: &HyperVector, pred: &HyperVector, obj: &HyperVector) -> HyperVector {
    subj.bind(&pred.permute(1)).bind(&obj.permute(2))
}

/// Builds a context-enriched composite hypervector for a concept from its
/// immutable base identity vector and its relational neighborhood vectors.
///
/// Anchors the base vector strongly enough to preserve identity while allowing
/// shared neighbors and shared relational roles to draw related concepts closer
/// in 4096-bit Hamming space.
pub fn composite_concept_vector(base: &HyperVector, neighbors: &[HyperVector]) -> HyperVector {
    if neighbors.is_empty() {
        return *base;
    }

    let anchor_copies = (neighbors.len() / 3).clamp(1, 6);

    let mut pool = Vec::with_capacity(anchor_copies + neighbors.len());
    for _ in 0..anchor_copies {
        pool.push(*base);
    }
    pool.extend_from_slice(neighbors);
    HyperVector::bundle(&pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_seeds_are_quasi_orthogonal() {
        let a = HyperVector::from_seed("rust");
        let b = HyperVector::from_seed("python");
        let c = HyperVector::from_seed("quantum_mechanics");

        assert_eq!(a, HyperVector::from_seed("rust"));
        assert!((a.similarity(&a) - 1.0).abs() < 1e-12);

        for (x, y) in [(a, b), (a, c), (b, c)] {
            let sim = x.similarity(&y);
            assert!(
                (0.45..=0.55).contains(&sim),
                "expected quasi-orthogonal similarity near 0.50, got {sim}"
            );
        }
    }

    #[test]
    fn bind_is_self_inverse_and_quasi_orthogonal_to_operands() {
        let a = HyperVector::from_seed("subject");
        let b = HyperVector::from_seed("predicate");
        let bound = a.bind(&b);

        assert_eq!(bound.bind(&b), a);
        assert_eq!(bound.bind(&a), b);
        assert!((bound.similarity(&a) - 0.5).abs() < 0.05);
        assert!((bound.similarity(&b) - 0.5).abs() < 0.05);
    }

    #[test]
    fn permute_is_exact_cyclic_rotation() {
        let v = HyperVector::from_seed("cyclic_test");
        for shift in [0usize, 1, 7, 63, 64, 65, 129, 2048, 4095, 4096, 4100] {
            let rot = v.permute(shift);
            let inv = rot.permute(HYPERVECTOR_BITS - (shift % HYPERVECTOR_BITS));
            assert_eq!(inv, v, "failed inverse for shift={shift}");
        }

        // Non-zero rotation moves vector to a quasi-orthogonal position
        let rot1 = v.permute(1);
        assert!((rot1.similarity(&v) - 0.5).abs() < 0.05);

        // Permute preserves pairwise similarity
        let u = HyperVector::from_seed("other_vec");
        let sim_before = v.similarity(&u);
        let sim_after = v.permute(137).similarity(&u.permute(137));
        assert!((sim_before - sim_after).abs() < 1e-12);
    }

    #[test]
    fn bundle_recalls_constituents_and_is_commutative() {
        let a = HyperVector::from_seed("alpha");
        let b = HyperVector::from_seed("beta");
        let c = HyperVector::from_seed("gamma");
        let unrelated = HyperVector::from_seed("unrelated_noise");

        let bundled = HyperVector::bundle(&[a, b, c]);
        let bundled_reordered = HyperVector::bundle(&[c, a, b]);
        assert_eq!(bundled, bundled_reordered);

        assert!(bundled.similarity(&a) > 0.70);
        assert!(bundled.similarity(&b) > 0.70);
        assert!(bundled.similarity(&c) > 0.70);
        assert!((bundled.similarity(&unrelated) - 0.50).abs() < 0.05);

        // Even-length bundle is also deterministic and order-independent
        let even1 = HyperVector::bundle(&[a, b]);
        let even2 = HyperVector::bundle(&[b, a]);
        assert_eq!(even1, even2);
        assert!(even1.similarity(&a) > 0.70);
        assert!(even1.similarity(&b) > 0.70);
    }

    #[test]
    fn bytes_roundtrip_is_lossless() {
        let v = HyperVector::from_seed("serialize_me");
        let bytes = v.to_bytes();
        assert_eq!(bytes.len(), 512);
        assert_eq!(HyperVector::from_bytes(&bytes), Some(v));
        assert_eq!(HyperVector::from_bytes(&bytes[..511]), None);
    }

    #[test]
    fn encode_relation_and_composite_capture_shared_context() {
        let rust = HyperVector::from_seed("rust");
        let cpp = HyperVector::from_seed("c++");
        let banana = HyperVector::from_seed("banana");
        let is_a = HyperVector::from_seed("pred:IsA");
        let uses = HyperVector::from_seed("pred:Uses");
        let lang = HyperVector::from_seed("programming language");
        let llvm = HyperVector::from_seed("llvm");
        let fruit = HyperVector::from_seed("fruit");

        // Exact unbinding of object from encoded relation
        let triple = encode_relation(&rust, &is_a, &lang);
        let recovered = triple.bind(&rust).bind(&is_a.permute(1)).permute(HYPERVECTOR_BITS - 2);
        assert_eq!(recovered, lang);

        // Composite concepts sharing neighbors become significantly closer than unrelated concepts
        let rust_comp = composite_concept_vector(
            &rust,
            &[is_a.permute(1).bind(&lang), lang, uses.permute(1).bind(&llvm), llvm],
        );
        let cpp_comp = composite_concept_vector(
            &cpp,
            &[is_a.permute(1).bind(&lang), lang, uses.permute(1).bind(&llvm), llvm],
        );
        let banana_comp = composite_concept_vector(&banana, &[is_a.permute(1).bind(&fruit), fruit]);

        let sim_related = rust_comp.similarity(&cpp_comp);
        let sim_unrelated = rust_comp.similarity(&banana_comp);
        assert!(
            sim_related > 0.65,
            "expected shared-context similarity > 0.65, got {sim_related}"
        );
        assert!(
            sim_related > sim_unrelated + 0.12,
            "related={sim_related} should beat unrelated={sim_unrelated}"
        );
    }
}
