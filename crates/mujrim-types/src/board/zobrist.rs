use crate::piece::Piece;

/// Zobrist hashing tables for incrementally computing position hashes.
pub struct Zobrist {
    /// `piece_keys[color][piece][square]`
    pub piece_keys: [[[u64; 64]; 6]; 2],
    /// One key per castling combination (4 bits → 16 possibilities).
    pub castling_keys: [u64; 16],
    /// One key per en-passant file (0-7).
    pub en_passant_keys: [u64; 8],
    /// XOR'd when it's Black's turn.
    pub side_to_move_key: u64,
}

/// SplitMix64, evaluated at compile time.
struct KeyStream(u64);

impl KeyStream {
    const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut key = self.0;
        key = (key ^ (key >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        key = (key ^ (key >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        key ^ (key >> 31)
    }

    const fn take<const N: usize>(&mut self) -> [u64; N] {
        let mut keys = [0; N];
        let mut index = 0;
        while index < N {
            keys[index] = self.next();
            index += 1;
        }
        keys
    }
}

impl Zobrist {
    const fn new() -> Self {
        let mut stream = KeyStream(0xDEAD_BEEF_CAFE_BABE);
        let mut piece_keys = [[[0; 64]; Piece::COUNT]; 2];
        let mut index = 0;
        while index < 2 * Piece::COUNT {
            piece_keys[index / Piece::COUNT][index % Piece::COUNT] = stream.take();
            index += 1;
        }
        Self {
            piece_keys,
            castling_keys: stream.take(),
            en_passant_keys: stream.take(),
            side_to_move_key: stream.next(),
        }
    }
}

static ZOBRIST: Zobrist = Zobrist::new();

#[inline(always)]
pub const fn zobrist() -> &'static Zobrist {
    &ZOBRIST
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_key_is_distinct_and_nonzero() {
        let z = zobrist();
        let keys: Vec<u64> = z
            .piece_keys
            .iter()
            .flatten()
            .flatten()
            .chain(&z.castling_keys)
            .chain(&z.en_passant_keys)
            .chain([&z.side_to_move_key])
            .copied()
            .collect();
        assert_eq!(keys.len(), 2 * 6 * 64 + 16 + 8 + 1);
        assert!(!keys.contains(&0));
        assert_eq!(keys.iter().collect::<HashSet<_>>().len(), keys.len());
    }
}
