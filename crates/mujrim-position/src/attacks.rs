use crate::types::{Color, Square};

const FILE_A: u64 = 0x0101_0101_0101_0101;
const FILE_H: u64 = FILE_A << 7;

struct Slider {
    mask: u64,
    #[cfg_attr(pext, expect(dead_code))]
    magic: u64,
    offset: u32,
    #[cfg_attr(pext, expect(dead_code))]
    shift: u32,
}

include!(concat!(env!("OUT_DIR"), "/sliders.rs"));

impl Slider {
    #[inline]
    fn attacks(&self, occupied: u64) -> u64 {
        #[cfg(pext)]
        // SAFETY: the build script sets `pext` only when the target has BMI2.
        let index = unsafe { std::arch::x86_64::_pext_u64(occupied, self.mask) };
        #[cfg(not(pext))]
        let index = (occupied & self.mask).wrapping_mul(self.magic) >> self.shift;
        // SAFETY: the build script reserved one entry for every index either
        // formula can produce for this square.
        unsafe { *ATTACKS.get_unchecked(self.offset as usize + index as usize) }
    }
}

#[inline]
pub fn bishop(square: Square, occupied: u64) -> u64 {
    BISHOP[square.index()].attacks(occupied)
}

#[inline]
pub fn rook(square: Square, occupied: u64) -> u64 {
    ROOK[square.index()].attacks(occupied)
}

#[inline]
pub fn knight(square: Square) -> u64 {
    KNIGHT[square.index()]
}

#[inline]
pub fn king(square: Square) -> u64 {
    KING[square.index()]
}

#[inline]
pub fn pawn(color: Color, square: Square) -> u64 {
    pawns(color, square.bit())
}

/// Squares attacked by a set of pawns.
#[inline]
pub const fn pawns(color: Color, pawns: u64) -> u64 {
    let (left, right) = ((pawns & !FILE_A) >> 1, (pawns & !FILE_H) << 1);
    match color {
        Color::White => (left | right) << 8,
        Color::Black => (left | right) >> 8,
    }
}

/// Squares strictly between two squares that share a line, otherwise none.
#[inline]
pub fn between(a: Square, b: Square) -> u64 {
    LINES.0[a.index()][b.index()]
}

/// The whole line through two squares, or nothing when they share none.
#[inline]
pub fn line(a: Square, b: Square) -> u64 {
    LINES.1[a.index()][b.index()]
}

/// Squares reached from `from` by the given (file, rank) steps.
const fn leaper(steps: [(i32, i32); 8]) -> [u64; 64] {
    let mut table = [0; 64];
    let mut from = 0;
    while from < 64 {
        let mut i = 0;
        while i < steps.len() {
            let file = from % 8 + steps[i].0;
            let rank = from / 8 + steps[i].1;
            if file >= 0 && file < 8 && rank >= 0 && rank < 8 {
                table[from as usize] |= 1 << (rank * 8 + file);
            }
            i += 1;
        }
        from += 1;
    }
    table
}

const ALL_DIRECTIONS: [(i32, i32); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];

static KING: [u64; 64] = leaper(ALL_DIRECTIONS);
static KNIGHT: [u64; 64] = leaper([
    (1, 2),
    (2, 1),
    (2, -1),
    (1, -2),
    (-1, -2),
    (-2, -1),
    (-2, 1),
    (-1, 2),
]);

/// The squares between two others, and the line through them, filled by walking every ray once.
static LINES: ([[u64; 64]; 64], [[u64; 64]; 64]) = {
    let mut between = [[0; 64]; 64];
    let mut line = [[0; 64]; 64];
    let mut from = 0i32;
    while from < 64 {
        let mut i = 0;
        while i < 8 {
            let (file_step, rank_step) = ALL_DIRECTIONS[i];
            // The full line: from the far end behind `from` to the other end.
            let (mut file, mut rank) = (from % 8, from / 8);
            while file - file_step >= 0
                && file - file_step < 8
                && rank - rank_step >= 0
                && rank - rank_step < 8
            {
                file -= file_step;
                rank -= rank_step;
            }
            let mut whole = 0u64;
            while file >= 0 && file < 8 && rank >= 0 && rank < 8 {
                whole |= 1 << (rank * 8 + file);
                file += file_step;
                rank += rank_step;
            }
            let mut passed = 0u64;
            let (mut file, mut rank) = (from % 8 + file_step, from / 8 + rank_step);
            while file >= 0 && file < 8 && rank >= 0 && rank < 8 {
                let to = (rank * 8 + file) as usize;
                between[from as usize][to] = passed;
                line[from as usize][to] = whole;
                passed |= 1 << to;
                file += file_step;
                rank += rank_step;
            }
            i += 1;
        }
        from += 1;
    }
    (between, line)
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Squares;

    /// Walks the board square by square.
    fn walk(from: Square, occupied: u64, diagonal: bool) -> u64 {
        let mut reached = 0;
        for (file_step, rank_step) in ALL_DIRECTIONS {
            if (file_step != 0 && rank_step != 0) != diagonal {
                continue;
            }
            let (mut file, mut rank) = (from.file() as i32, from.rank() as i32);
            loop {
                file += file_step;
                rank += rank_step;
                if !(0..8).contains(&file) || !(0..8).contains(&rank) {
                    break;
                }
                let bit = Square::at(file as usize, rank as usize).bit();
                reached |= bit;
                if occupied & bit != 0 {
                    break;
                }
            }
        }
        reached
    }

    #[test]
    fn slider_lookups_match_walking_the_rays() {
        let mut occupied = 0x1234_5678_9ABC_DEF1u64;
        for _ in 0..500 {
            occupied ^= occupied << 13;
            occupied ^= occupied >> 7;
            occupied ^= occupied << 17;
            for occupied in [occupied, occupied & occupied.rotate_left(17)] {
                for square in Squares(!0) {
                    assert_eq!(bishop(square, occupied), walk(square, occupied, true));
                    assert_eq!(rook(square, occupied), walk(square, occupied, false));
                }
            }
        }
    }

    #[test]
    fn between_and_line_agree_with_the_sliders() {
        for a in Squares(!0) {
            for b in Squares(!0) {
                let along_rook = rook(a, 0) & b.bit() != 0;
                let along_bishop = bishop(a, 0) & b.bit() != 0;
                let (gap, whole) = if along_rook {
                    let both = rook(a, 0) & rook(b, 0) | a.bit() | b.bit();
                    (rook(a, b.bit()) & rook(b, a.bit()), both)
                } else if along_bishop {
                    let both = bishop(a, 0) & bishop(b, 0) | a.bit() | b.bit();
                    (bishop(a, b.bit()) & bishop(b, a.bit()), both)
                } else {
                    (0, 0)
                };
                assert_eq!(between(a, b), gap, "{a}{b}");
                assert_eq!(line(a, b), whole, "{a}{b}");
            }
        }
    }

    #[test]
    fn pawns_do_not_wrap_around_the_board() {
        let a4 = Square::at(0, 3);
        assert_eq!(pawn(Color::White, a4), Square::at(1, 4).bit());
        assert_eq!(pawn(Color::Black, Square::at(7, 3)), Square::at(6, 2).bit());
        assert_eq!(pawn(Color::White, Square::at(4, 7)), 0);
    }
}
