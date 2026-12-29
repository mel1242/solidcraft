//! The ids Unity gives what is inside a model file: the 64-bit xxHash (XXH64, a public algorithm)
//! of the kind and name.

const P: [u64; 5] = [0x9e37_79b1_85eb_ca87, 0xc2b2_ae3d_27d4_eb4f, 0x1656_67b1_9e37_79f9, 0x85eb_ca77_c2b2_ae63, 0x27d4_eb2f_1656_67c5];

fn round(a: u64, input: u64) -> u64 {
    a.wrapping_add(input.wrapping_mul(P[1])).rotate_left(31).wrapping_mul(P[0])
}

/// XXH64 of `bytes`.
pub(super) fn xxh64(bytes: &[u8], seed: u64) -> u64 {
    let (blocks, rest) = bytes.as_chunks::<32>();
    let mut h = if blocks.is_empty() {
        seed.wrapping_add(P[4])
    } else {
        let mut v = [seed.wrapping_add(P[0]).wrapping_add(P[1]), seed.wrapping_add(P[1]), seed, seed.wrapping_sub(P[0])];
        for block in blocks {
            for (a, word) in v.iter_mut().zip(block.as_chunks::<8>().0) {
                *a = round(*a, u64::from_le_bytes(*word));
            }
        }
        let turned = v.iter().zip([1, 7, 12, 18]).fold(0u64, |sum, (a, by)| sum.wrapping_add(a.rotate_left(by)));
        v.iter().fold(turned, |h, a| (h ^ round(0, *a)).wrapping_mul(P[0]).wrapping_add(P[3]))
    };
    h = h.wrapping_add(bytes.len() as u64);
    let (words, rest) = rest.as_chunks::<8>();
    for word in words {
        h = (h ^ round(0, u64::from_le_bytes(*word))).rotate_left(27).wrapping_mul(P[0]).wrapping_add(P[3]);
    }
    let (halves, rest) = rest.as_chunks::<4>();
    for half in halves {
        h = (h ^ u64::from(u32::from_le_bytes(*half)).wrapping_mul(P[0])).rotate_left(23).wrapping_mul(P[1]).wrapping_add(P[2]);
    }
    for byte in rest {
        h = (h ^ u64::from(*byte).wrapping_mul(P[4])).rotate_left(11).wrapping_mul(P[0]);
    }
    h = (h ^ h >> 33).wrapping_mul(P[1]);
    h = (h ^ h >> 29).wrapping_mul(P[2]);
    h ^ h >> 32
}

/// The id of the `nth` thing of a kind with this name in a model file.
pub(super) fn file_id(kind: &str, name: &str, nth: usize) -> i64 {
    xxh64(format!("Type:{kind}->{name}{nth}").as_bytes(), 0).cast_signed()
}

/// A GUID made from what it stands for, so that writing the same scene again updates its assets.
pub(super) fn guid(of: &str) -> String {
    let half = |seed| xxh64(of.as_bytes(), seed);
    format!("{:016x}{:016x}", half(0x5c), half(0xc5))
}
