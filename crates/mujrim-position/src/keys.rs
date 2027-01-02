use crate::types::{Color, Piece, Square};

/// Random numbers that identify each feature of a position.
struct Keys {
    pieces: [[u64; 64]; 12],
    castling: [u64; 16],
    en_passant: [u64; 8],
    black_to_move: u64,
}

const fn next(state: &mut u64) -> u64 {
    // SplitMix64, Steele et al. 2014.
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

const RANDOM: Keys = {
    let mut state = 0x4D75_6A72_696D_3230;
    let mut keys = Keys {
        pieces: [[0; 64]; 12],
        castling: [0; 16],
        en_passant: [0; 8],
        black_to_move: next(&mut state),
    };
    let mut i = 0;
    while i < 12 * 64 {
        keys.pieces[i / 64][i % 64] = next(&mut state);
        i += 1;
    }
    i = 1;
    while i < 16 {
        keys.castling[i] = next(&mut state);
        i += 1;
    }
    i = 0;
    while i < 8 {
        keys.en_passant[i] = next(&mut state);
        i += 1;
    }
    keys
};

static KEYS: Keys = RANDOM;

pub fn piece(piece: Piece, square: Square) -> u64 {
    KEYS.pieces[piece.index()][square.index()]
}

pub fn castling(rights: u8) -> u64 {
    KEYS.castling[usize::from(rights & 15)]
}

pub fn en_passant(square: Option<Square>) -> u64 {
    square.map_or(0, |square| KEYS.en_passant[square.file()])
}

/// How the key changes when a piece moves quietly and the turn passes.
pub const fn move_difference(piece: usize, from: usize, to: usize) -> u64 {
    RANDOM.pieces[piece][from] ^ RANDOM.pieces[piece][to] ^ RANDOM.black_to_move
}

pub const fn side(color: Color) -> u64 {
    match color {
        Color::White => 0,
        Color::Black => RANDOM.black_to_move,
    }
}
