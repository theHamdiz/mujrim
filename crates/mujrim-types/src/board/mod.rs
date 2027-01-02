pub mod attack_tables;
mod mailbox;
mod move_gen;
mod variant;
pub mod zobrist;

pub use variant::{color_of, name_fen, split_fen};

use self::zobrist::zobrist;
use crate::bitboard::*;
use crate::chess_move::{Move, MoveFlag};
use crate::piece::{Color, Piece};
use crate::square::Square;
use std::fmt;

// ── Castling rights bit flags ───────────────────────────────────────────────
pub const WHITE_KING_CASTLE: u8 = 0b0001;
pub const WHITE_QUEEN_CASTLE: u8 = 0b0010;
pub const BLACK_KING_CASTLE: u8 = 0b0100;
pub const BLACK_QUEEN_CASTLE: u8 = 0b1000;
pub const ALL_CASTLING: u8 = 0b1111;
const EMPTY_PIECE_ID: u8 = u8::MAX;

/// Information needed to undo a move — stored on a stack.
#[derive(Copy, Clone, Debug)]
pub struct UndoInfo {
    pub captured_piece: Option<Piece>,
    pub castling_rights: u8,
    pub en_passant: Option<Square>,
    pub halfmove_clock: u32,
    pub plies_from_null: usize,
    pub hash: u64,
}

/// The chess board state.
#[derive(Clone)]
pub struct Board {
    /// `pieces[color][piece_type]` — one bitboard per color per piece.
    pub pieces: [[Bitboard; 6]; 2],
    /// Occupancy per color.
    pub occupancy: [Bitboard; 2],
    /// Piece/color id by square (`piece * 2 + color`), or `u8::MAX` when empty.
    piece_at: [u8; 64],
    /// Side to move.
    pub side_to_move: Color,
    /// Castling rights encoded as 4 bits.
    pub castling_rights: u8,
    /// When set, castling is encoded as king-takes-rook (UCI Chess960).
    chess960: bool,
    /// King start files used to revoke Chess960 castling rights `[white, black]`.
    castling_king_file: [u8; 2],
    /// Rook start files `[white KS, white QS, black KS, black QS]`.
    castling_rook_file: [u8; 4],
    /// En passant target square (the square behind the double-pushed pawn).
    pub en_passant: Option<Square>,
    /// Halfmove clock (for 50-move rule).
    pub halfmove_clock: u32,
    /// Fullmove number.
    pub fullmove_number: u32,
    /// Zobrist hash of the current position.
    pub hash: u64,
    /// Number of real moves since the last null move.
    plies_from_null: usize,
    /// Undo stack for unmake_move.
    history: Vec<UndoInfo>,
    /// Hash history for repetition detection.
    /// Each entry is the hash BEFORE the move was made.
    pub hash_history: Vec<u64>,
    /// The game behind a board whose rules are not those of chess.
    ruled: Option<Box<variant::Ruled>>,
}

impl Default for Board {
    fn default() -> Self {
        Board::from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1")
            .expect("starting position FEN is valid")
    }
}

impl Board {
    /// Creates a new board in the standard starting position.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an empty board (no pieces).
    pub fn empty() -> Self {
        Self {
            pieces: [[0; 6]; 2],
            occupancy: [0; 2],
            piece_at: [EMPTY_PIECE_ID; 64],
            side_to_move: Color::White,
            castling_rights: 0,
            chess960: false,
            castling_king_file: [4, 4],
            castling_rook_file: [7, 0, 7, 0],
            en_passant: None,
            halfmove_clock: 0,
            fullmove_number: 1,
            hash: 0,
            plies_from_null: 0,
            history: Vec::with_capacity(256),
            hash_history: Vec::with_capacity(256),
            ruled: None,
        }
    }

    // ── Piece access ────────────────────────────────────────────────────────

    /// Returns the bitboard for a given piece type and color.
    #[inline(always)]
    pub fn piece_bb(&self, piece: Piece, color: Color) -> Bitboard {
        self.pieces[color.index()][piece.index()]
    }

    /// Returns the total occupancy (all pieces of both colors).
    #[inline(always)]
    pub fn all_occupancy(&self) -> Bitboard {
        self.occupancy[0] | self.occupancy[1]
    }

    /// Returns the occupancy for a given color.
    #[inline(always)]
    pub fn color_occupancy(&self, color: Color) -> Bitboard {
        self.occupancy[color.index()]
    }

    /// Recomputes occupancy bitboards from piece bitboards.
    pub fn update_occupancy(&mut self) {
        self.piece_at.fill(EMPTY_PIECE_ID);
        for color in 0..2 {
            self.occupancy[color] = self.pieces[color].iter().fold(0, |acc, &bb| acc | bb);
            for piece in 0..Piece::COUNT {
                let mut occupied = self.pieces[color][piece];
                while occupied != 0 {
                    let square = occupied.trailing_zeros() as usize;
                    occupied &= occupied - 1;
                    self.piece_at[square] = (piece * 2 + color) as u8;
                }
            }
        }
    }

    /// Places a piece on the board (used during setup / FEN parsing).
    pub fn put_piece(&mut self, piece: Piece, color: Color, square: Square) {
        set_bit(
            &mut self.pieces[color.index()][piece.index()],
            square.index(),
        );
        set_bit(&mut self.occupancy[color.index()], square.index());
        self.piece_at[square.index()] = (piece.index() * 2 + color.index()) as u8;
        // Update hash
        self.hash ^= zobrist().piece_keys[color.index()][piece.index()][square.index()];
    }

    /// Removes a piece from the board.
    pub fn remove_piece(&mut self, piece: Piece, color: Color, square: Square) {
        clear_bit(
            &mut self.pieces[color.index()][piece.index()],
            square.index(),
        );
        clear_bit(&mut self.occupancy[color.index()], square.index());
        self.piece_at[square.index()] = EMPTY_PIECE_ID;
        self.hash ^= zobrist().piece_keys[color.index()][piece.index()][square.index()];
    }

    #[inline(always)]
    fn relocate_piece(&mut self, piece: Piece, color: Color, from: Square, to: Square) {
        let from_bit = 1u64 << from.index();
        let to_bit = 1u64 << to.index();
        let moved = from_bit | to_bit;
        let color_i = color.index();
        let piece_i = piece.index();
        self.pieces[color_i][piece_i] ^= moved;
        self.occupancy[color_i] ^= moved;
        self.piece_at[from.index()] = EMPTY_PIECE_ID;
        self.piece_at[to.index()] = (piece_i * 2 + color_i) as u8;
        let keys = &zobrist().piece_keys[color_i][piece_i];
        self.hash ^= keys[from.index()] ^ keys[to.index()];
    }

    /// Returns what piece (if any) is on a given square.
    #[inline]
    pub fn piece_on(&self, square: Square) -> Option<(Piece, Color)> {
        let id = self.piece_at[square.index()];
        let piece = Piece::from_index(usize::from(id) / 2)?;
        let color = if id & 1 == 0 {
            Color::White
        } else {
            Color::Black
        };
        Some((piece, color))
    }

    /// Returns the piece of `color` on `square` when the color is already known.
    #[inline(always)]
    pub fn piece_of_color_on(&self, square: Square, color: Color) -> Option<Piece> {
        let id = self.piece_at[square.index()];
        (id & 1 == color.index() as u8)
            .then(|| Piece::from_index(usize::from(id) / 2))
            .flatten()
    }

    /// Returns the square of the king for the given color.
    #[inline(always)]
    pub fn king_square(&self, color: Color) -> Square {
        let king_bb = self.piece_bb(Piece::King, color);
        debug_assert!(king_bb != 0, "king must exist on the board");
        Square::from_index(get_lsb(king_bb))
    }

    /// The king of a side, which some variants can do without.
    pub fn find_king(&self, color: Color) -> Option<Square> {
        (self.piece_bb(Piece::King, color) != 0).then(|| self.king_square(color))
    }

    #[inline(always)]
    pub const fn is_chess960(&self) -> bool {
        self.chess960
    }

    #[inline(always)]
    pub fn set_chess960(&mut self, enabled: bool) {
        self.chess960 = enabled;
        if enabled {
            self.refresh_castling_origins();
        }
    }

    #[inline(always)]
    pub fn castling_king_landing(color: Color, kingside: bool) -> Square {
        match (color, kingside) {
            (Color::White, true) => Square::G1,
            (Color::White, false) => Square::C1,
            (Color::Black, true) => Square::G8,
            (Color::Black, false) => Square::C8,
        }
    }

    #[inline(always)]
    pub fn castling_rook_landing(color: Color, kingside: bool) -> Square {
        match (color, kingside) {
            (Color::White, true) => Square::F1,
            (Color::White, false) => Square::D1,
            (Color::Black, true) => Square::F8,
            (Color::Black, false) => Square::D8,
        }
    }

    #[inline(always)]
    pub fn castling_rook_from(&self, color: Color, kingside: bool) -> Square {
        let file = self.castling_rook_file[Self::rook_file_index(color, kingside)];
        let rank = if color == Color::White { 0 } else { 7 };
        Square::from_file_rank(file, rank)
    }

    #[inline(always)]
    pub fn castle_uci_to(&self, color: Color, kingside: bool) -> Square {
        if self.chess960 {
            self.castling_rook_from(color, kingside)
        } else {
            Self::castling_king_landing(color, kingside)
        }
    }

    #[inline(always)]
    const fn rook_file_index(color: Color, kingside: bool) -> usize {
        match (color, kingside) {
            (Color::White, true) => 0,
            (Color::White, false) => 1,
            (Color::Black, true) => 2,
            (Color::Black, false) => 3,
        }
    }

    fn refresh_castling_origins(&mut self) {
        for color in [Color::White, Color::Black] {
            if self.piece_bb(Piece::King, color) != 0 {
                self.castling_king_file[color.index()] = self.king_square(color).file();
            }
        }
        if !self.chess960 {
            self.castling_rook_file = [7, 0, 7, 0];
            return;
        }
        for color in [Color::White, Color::Black] {
            let king_file = self.castling_king_file[color.index()];
            let rank = if color == Color::White { 0 } else { 7 };
            let mut rooks = self.piece_bb(Piece::Rook, color);
            let mut queenside = None;
            let mut kingside = None;
            while rooks != 0 {
                let sq = Square::from_index(rooks.trailing_zeros() as usize);
                rooks &= rooks - 1;
                if sq.rank() != rank {
                    continue;
                }
                if sq.file() > king_file {
                    kingside = Some(kingside.map_or(sq.file(), |file: u8| file.max(sq.file())));
                } else if sq.file() < king_file {
                    queenside = Some(queenside.map_or(sq.file(), |file: u8| file.min(sq.file())));
                }
            }
            if let Some(file) = kingside {
                self.castling_rook_file[Self::rook_file_index(color, true)] = file;
            }
            if let Some(file) = queenside {
                self.castling_rook_file[Self::rook_file_index(color, false)] = file;
            }
        }
    }

    /// Returns the count of a specific piece type for a given color.
    #[inline(always)]
    pub fn piece_count(&self, piece: Piece, color: Color) -> u32 {
        count_bits(self.piece_bb(piece, color))
    }

    /// Returns a list of squares occupied by a given piece/color.
    pub fn piece_squares(&self, piece: Piece, color: Color) -> Vec<Square> {
        iter_bits(self.piece_bb(piece, color))
            .map(Square::from_index)
            .collect()
    }

    /// Returns the pawn bitboard for a color.
    #[inline(always)]
    pub fn pawns(&self, color: Color) -> Bitboard {
        self.piece_bb(Piece::Pawn, color)
    }

    // ── Make / Unmake move ───────────────────────────────────────────────────

    /// Plays a move.
    pub fn make_move(&mut self, mv: Move) {
        if self.ruled.is_some() {
            return self.play_ruled(mv);
        }
        // Track hash for repetition detection
        self.hash_history.push(self.hash);
        let z = zobrist();
        let us = self.side_to_move;
        let them = us.opponent();
        let from = mv.from;
        let to = mv.to;

        self.history.push(UndoInfo {
            captured_piece: None,
            castling_rights: self.castling_rights,
            en_passant: self.en_passant,
            halfmove_clock: self.halfmove_clock,
            plies_from_null: self.plies_from_null,
            hash: self.hash,
        });

        // Determine what piece is moving
        let piece = self
            .piece_of_color_on(from, us)
            .expect("make_move: no piece on source square");

        // Clear en passant from hash (will set new one if applicable)
        if let Some(ep) = self.en_passant {
            self.hash ^= z.en_passant_keys[ep.file() as usize];
        }
        self.en_passant = None;

        let mut captured = None;
        match mv.flag {
            MoveFlag::Capture | MoveFlag::PromotionCapture => {
                if let Some(cap_piece) = self.piece_of_color_on(to, them) {
                    self.remove_piece(piece, us, from);
                    self.remove_piece(cap_piece, them, to);
                    self.put_piece(piece, us, to);
                    captured = Some(cap_piece);
                }
            }
            _ => {}
        }

        // Update captured piece in undo info
        if let Some(last) = self.history.last_mut() {
            last.captured_piece = captured;
        }

        // Non-captures relocate normally. Castling moves the king to c/g even
        // when UCI Chess960 encodes the move as king-takes-rook.
        if captured.is_none() && !mv.is_castling() {
            self.relocate_piece(piece, us, from, to);
        }

        if mv.flag == MoveFlag::EnPassant {
            let cap_sq = Square::from_file_rank(to.file(), from.rank());
            self.remove_piece(Piece::Pawn, them, cap_sq);
            captured = Some(Piece::Pawn);
            if let Some(last) = self.history.last_mut() {
                last.captured_piece = captured;
            }
        }

        if let Some(promotion) = mv.promotion {
            self.remove_piece(piece, us, to);
            self.put_piece(promotion, us, to);
        }

        if mv.is_castling() {
            let kingside = mv.flag == MoveFlag::KingCastle;
            let king_to = Self::castling_king_landing(us, kingside);
            let rook_from = self.castling_rook_from(us, kingside);
            let rook_to = Self::castling_rook_landing(us, kingside);
            // In Chess960 the rook may stand where the king goes, and makes room first.
            let makes_room = rook_from == king_to;
            if makes_room {
                self.remove_piece(Piece::Rook, us, rook_from);
            }
            if from != king_to {
                self.relocate_piece(piece, us, from, king_to);
            }
            if makes_room {
                self.put_piece(Piece::Rook, us, rook_to);
            } else if rook_from != rook_to {
                self.relocate_piece(Piece::Rook, us, rook_from, rook_to);
            }
        }

        // Set en passant square for double pawn push (the square between from and to)
        if mv.flag == MoveFlag::DoublePawn {
            let ep_rank = (from.rank() as i32 + (to.rank() as i32 - from.rank() as i32) / 2) as u8;
            let ep_sq = Square::from_file_rank(from.file(), ep_rank);
            self.en_passant = Some(ep_sq);
            self.hash ^= z.en_passant_keys[ep_sq.file() as usize];
        }

        // Update castling rights
        let old_castling = self.castling_rights;
        self.castling_rights = self.castling_rights_after(from, to);
        if old_castling != self.castling_rights {
            self.hash ^= z.castling_keys[old_castling as usize];
            self.hash ^= z.castling_keys[self.castling_rights as usize];
        }

        // Update halfmove clock
        if piece == Piece::Pawn || captured.is_some() {
            self.halfmove_clock = 0;
        } else {
            self.halfmove_clock += 1;
        }
        self.plies_from_null += 1;

        // Update fullmove number
        if us == Color::Black {
            self.fullmove_number += 1;
        }

        // Switch side
        self.side_to_move = them;
        self.hash ^= z.side_to_move_key;
    }

    /// Undoes the last move, restoring the board to its previous state.
    pub fn unmake_move(&mut self, mv: Move) {
        if self.ruled.is_some() {
            return self.take_back_ruled();
        }
        self.hash_history.pop();
        let them = self.side_to_move; // The side that just moved is now "them"
        let us = them.opponent();

        self.side_to_move = us;

        let undo = self
            .history
            .pop()
            .expect("unmake_move: empty history stack");

        let from = mv.from;
        let to = mv.to;

        if mv.is_castling() {
            let kingside = mv.flag == MoveFlag::KingCastle;
            let king_to = Self::castling_king_landing(us, kingside);
            let rook_from = self.castling_rook_from(us, kingside);
            let rook_to = Self::castling_rook_landing(us, kingside);
            if rook_from != rook_to {
                self.remove_piece(Piece::Rook, us, rook_to);
            }
            if from != king_to {
                self.relocate_piece(Piece::King, us, king_to, from);
            }
            if rook_from != rook_to {
                self.put_piece(Piece::Rook, us, rook_from);
            }
        } else {
            // Determine the piece that was placed (after promotion, it might differ)
            let placed_piece = mv.promotion.unwrap_or_else(|| {
                self.piece_of_color_on(to, us)
                    .expect("unmake_move: no piece on target square")
            });

            // Restore the moving piece. Promotions reverse their material change;
            // ordinary moves only relocate the existing piece.
            if mv.is_promotion() {
                self.remove_piece(placed_piece, us, to);
                self.put_piece(Piece::Pawn, us, from);
            } else {
                self.relocate_piece(placed_piece, us, to, from);
            }

            // Restore captured piece
            match mv.flag {
                MoveFlag::Capture | MoveFlag::PromotionCapture => {
                    if let Some(cap_piece) = undo.captured_piece {
                        self.put_piece(cap_piece, them, to);
                    }
                }
                MoveFlag::EnPassant => {
                    let cap_sq = Square::from_file_rank(to.file(), from.rank());
                    self.put_piece(Piece::Pawn, them, cap_sq);
                }
                _ => {}
            }
        }

        // Restore state
        self.castling_rights = undo.castling_rights;
        self.en_passant = undo.en_passant;
        self.halfmove_clock = undo.halfmove_clock;
        self.plies_from_null = undo.plies_from_null;
        self.hash = undo.hash;

        if us == Color::Black {
            self.fullmove_number -= 1;
        }
    }

    /// Passes the turn to the other side.
    pub fn make_null_move(&mut self) {
        if self.ruled.is_some() {
            return self.pass_ruled();
        }
        self.hash_history.push(self.hash);
        let z = zobrist();
        self.history.push(UndoInfo {
            captured_piece: None,
            castling_rights: self.castling_rights,
            en_passant: self.en_passant,
            halfmove_clock: self.halfmove_clock,
            plies_from_null: self.plies_from_null,
            hash: self.hash,
        });

        if let Some(ep) = self.en_passant {
            self.hash ^= z.en_passant_keys[ep.file() as usize];
        }
        self.en_passant = None;
        self.plies_from_null = 0;
        self.side_to_move = self.side_to_move.opponent();
        self.hash ^= z.side_to_move_key;
    }

    /// Undoes a null move.
    pub fn unmake_null_move(&mut self) {
        if self.ruled.is_some() {
            return self.take_back_ruled();
        }
        self.hash_history.pop();
        let undo = self.history.pop().expect("unmake_null_move: empty history");
        self.side_to_move = self.side_to_move.opponent();
        self.en_passant = undo.en_passant;
        self.plies_from_null = undo.plies_from_null;
        self.hash = undo.hash;
    }

    // ── FEN ─────────────────────────────────────────────────────────────────

    /// Parses a FEN string into a Board. That of a variant has its name in front.
    pub fn from_fen(fen: &str) -> Result<Self, String> {
        let (named, fen) = split_fen(fen);
        if named != variants::Variant::Standard {
            return Self::of_variant(named, fen);
        }
        let parts: Vec<&str> = fen.split_whitespace().collect();
        if parts.len() != 6 {
            return Err(format!("FEN must have 6 fields, got {}", parts.len()));
        }

        let mut board = Self::empty();

        // 1. Piece placement (rank 8 first in FEN, which is our rank index 7)
        let rows: Vec<&str> = parts[0].split('/').collect();
        if rows.len() != 8 {
            return Err("FEN piece placement must have 8 ranks".into());
        }
        for (row_idx, row) in rows.iter().enumerate() {
            let rank = 7 - row_idx; // FEN starts from rank 8 (top)
            let mut file = 0usize;
            for ch in row.chars() {
                if let Some(skip) = ch.to_digit(10) {
                    file += skip as usize;
                } else {
                    let color = if ch.is_uppercase() {
                        Color::White
                    } else {
                        Color::Black
                    };
                    let piece = Piece::from_char(ch)
                        .ok_or_else(|| format!("invalid piece char in FEN: '{ch}'"))?;
                    if file >= 8 {
                        return Err(format!("FEN file overflow at rank {rank}"));
                    }
                    board.put_piece(piece, color, Square::from_file_rank(file as u8, rank as u8));
                    file += 1;
                }
            }
        }

        // 2. Active color
        board.side_to_move = match parts[1] {
            "w" => Color::White,
            "b" => {
                board.hash ^= zobrist().side_to_move_key;
                Color::Black
            }
            _ => return Err(format!("invalid active color: '{}'", parts[1])),
        };

        // 3. Castling availability (KQkq or Shredder-FEN file letters)
        if board.piece_bb(Piece::King, Color::White) != 0 {
            board.castling_king_file[0] = board.king_square(Color::White).file();
        }
        if board.piece_bb(Piece::King, Color::Black) != 0 {
            board.castling_king_file[1] = board.king_square(Color::Black).file();
        }
        board.castling_rights = 0;
        for ch in parts[2].chars() {
            match ch {
                'K' => {
                    board.castling_rights |= WHITE_KING_CASTLE;
                    board.castling_rook_file[0] = 7;
                }
                'Q' => {
                    board.castling_rights |= WHITE_QUEEN_CASTLE;
                    board.castling_rook_file[1] = 0;
                }
                'k' => {
                    board.castling_rights |= BLACK_KING_CASTLE;
                    board.castling_rook_file[2] = 7;
                }
                'q' => {
                    board.castling_rights |= BLACK_QUEEN_CASTLE;
                    board.castling_rook_file[3] = 0;
                }
                'A'..='H' => {
                    board.chess960 = true;
                    let file = ch as u8 - b'A';
                    if file > board.castling_king_file[0] {
                        board.castling_rights |= WHITE_KING_CASTLE;
                        board.castling_rook_file[0] = file;
                    } else {
                        board.castling_rights |= WHITE_QUEEN_CASTLE;
                        board.castling_rook_file[1] = file;
                    }
                }
                'a'..='h' => {
                    board.chess960 = true;
                    let file = ch as u8 - b'a';
                    if file > board.castling_king_file[1] {
                        board.castling_rights |= BLACK_KING_CASTLE;
                        board.castling_rook_file[2] = file;
                    } else {
                        board.castling_rights |= BLACK_QUEEN_CASTLE;
                        board.castling_rook_file[3] = file;
                    }
                }
                '-' => {}
                _ => return Err(format!("invalid castling char: '{ch}'")),
            }
        }
        board.hash ^= zobrist().castling_keys[board.castling_rights as usize];
        if board.castles_from_elsewhere() {
            board.set_chess960(true);
        }

        // 4. En passant target square
        if parts[3] != "-" {
            let ep_sq: Square = parts[3]
                .parse()
                .map_err(|e: String| format!("invalid en passant square: {e}"))?;
            board.en_passant = Some(ep_sq);
            board.hash ^= zobrist().en_passant_keys[ep_sq.file() as usize];
        }

        // 5. Halfmove clock
        board.halfmove_clock = parts[4]
            .parse()
            .map_err(|_| format!("invalid halfmove clock: '{}'", parts[4]))?;

        // 6. Fullmove number
        board.fullmove_number = parts[5]
            .parse()
            .map_err(|_| format!("invalid fullmove number: '{}'", parts[5]))?;

        Ok(board)
    }

    /// Serializes the board to a FEN string, with the name of a variant in front.
    pub fn to_fen(&self) -> String {
        if let Some(game) = self.game() {
            return name_fen(game.variant(), &game.to_fen());
        }
        let mut fen = String::with_capacity(80);

        // 1. Piece placement
        for rank in (0..8).rev() {
            let mut empty_count = 0u32;
            for file in 0..8 {
                let sq = Square::from_file_rank(file, rank);
                if let Some((piece, color)) = self.piece_on(sq) {
                    if empty_count > 0 {
                        fen.push(char::from_digit(empty_count, 10).unwrap());
                        empty_count = 0;
                    }
                    let ch = piece.to_char();
                    if color == Color::Black {
                        fen.push(ch.to_ascii_lowercase());
                    } else {
                        fen.push(ch);
                    }
                } else {
                    empty_count += 1;
                }
            }
            if empty_count > 0 {
                fen.push(char::from_digit(empty_count, 10).unwrap());
            }
            if rank > 0 {
                fen.push('/');
            }
        }

        // 2. Active color
        fen.push(' ');
        fen.push(if self.side_to_move == Color::White {
            'w'
        } else {
            'b'
        });

        // 3. Castling
        fen.push(' ');
        self.write_castling_fen(&mut fen);

        // 4. En passant
        fen.push(' ');
        match self.en_passant {
            Some(sq) => fen.push_str(&sq.to_string()),
            None => fen.push('-'),
        }

        // 5 & 6. Halfmove clock and fullmove number
        fen.push_str(&format!(
            " {} {}",
            self.halfmove_clock, self.fullmove_number
        ));

        fen
    }

    // ── Game state queries ──────────────────────────────────────────────────

    /// Returns true if the given side's king is in check.
    pub fn is_in_check(&self, color: Color) -> bool {
        if let Some(game) = self.game() {
            return color == self.side_to_move && game.in_check();
        }
        let king_sq = self.king_square(color);
        self.is_square_attacked(king_sq, color.opponent())
    }

    /// Returns true if the current side to move is in check.
    #[inline(always)]
    pub fn in_check(&self) -> bool {
        self.is_in_check(self.side_to_move)
    }

    /// Returns true if the position is checkmate (current side has no legal moves and is in check).
    pub fn is_checkmate(&mut self) -> bool {
        if let Some(game) = self.game() {
            let mate = |verdict: variants::Verdict| verdict.how == variants::Ending::Checkmate;
            return game.verdict().is_some_and(mate);
        }
        self.in_check() && self.generate_legal_moves().is_empty()
    }

    /// Returns true if the position is stalemate (no legal moves, not in check).
    pub fn is_stalemate(&mut self) -> bool {
        if let Some(game) = self.game() {
            let stuck = |verdict: variants::Verdict| verdict.how == variants::Ending::Stalemate;
            return game.verdict().is_some_and(stuck);
        }
        !self.in_check() && self.generate_legal_moves().is_empty()
    }

    /// Returns true if the game is over (checkmate, stalemate, or draw).
    pub fn is_game_over(&mut self) -> bool {
        if self.ruled.is_some() {
            return self.verdict().is_some();
        }
        self.is_checkmate() || self.is_stalemate() || self.is_draw()
    }

    #[inline]
    fn draw_by_fifty_move_rule(&self) -> bool {
        if self.halfmove_clock >= 100 {
            if !self.in_check() {
                return true;
            }
            let mut board = self.clone();
            if !board.generate_legal_moves().is_empty() {
                return true;
            }
        }
        false
    }

    /// Draw detection for an actual game position.
    pub fn is_draw(&self) -> bool {
        if self.ruled.is_some() {
            return self.verdict().is_some_and(|end| end.winner.is_none());
        }
        self.draw_by_fifty_move_rule()
            || self.has_threefold_repetition()
            || self.is_insufficient_material()
    }

    /// Whether the position has been there twice before.
    pub fn has_threefold_repetition(&self) -> bool {
        // A capture, a pawn move or a pass is never taken back. The same side is to move every
        // second time, and nobody gets back in two.
        let since = (self.halfmove_clock as usize)
            .min(self.plies_from_null)
            .min(self.hash_history.len());
        let earlier = self.hash_history.iter().rev().take(since);
        let again = earlier.skip(3).step_by(2);
        again.filter(|&&hash| hash == self.hash).count() >= 2
    }

    fn is_insufficient_material(&self) -> bool {
        let all_pieces = self.all_occupancy();
        let total = count_bits(all_pieces);
        if total == 2 {
            return true; // K vs K
        }
        if total == 3 {
            // K+minor vs K
            for color in [Color::White, Color::Black] {
                if count_bits(self.piece_bb(Piece::Knight, color)) == 1
                    || count_bits(self.piece_bb(Piece::Bishop, color)) == 1
                {
                    return true;
                }
            }
        }
        false
    }
}

// ── Castling rights update table ────────────────────────────────────────────
// When a piece moves from or to a square, AND the castling rights with this value.
impl Board {
    #[inline(always)]
    fn castling_rights_after(&self, from: Square, to: Square) -> u8 {
        apply_castling_rights_update(
            self.chess960,
            self.castling_rights,
            self.castling_king_file,
            |color, kingside| self.castling_rook_from(color, kingside),
            from,
            to,
        )
    }

    /// Whether `KQkq` stands for a king or a rook that does not begin where it does in chess, as
    /// many programs write the positions of Chess960.
    fn castles_from_elsewhere(&self) -> bool {
        let stands = |piece, color, square| self.piece_on(square) == Some((piece, color));
        [Color::White, Color::Black].into_iter().any(|color| {
            let (rights, rank) = match color {
                Color::White => ([WHITE_KING_CASTLE, WHITE_QUEEN_CASTLE], 0),
                Color::Black => ([BLACK_KING_CASTLE, BLACK_QUEEN_CASTLE], 7),
            };
            let king = self.castling_king_file[color.index()];
            let has_king = stands(Piece::King, color, Square::from_file_rank(king, rank));
            let can = |right: u8| self.castling_rights & right != 0;
            let other = |right, corner: u8, beside: fn(u8, u8) -> bool| {
                let rook = |file| stands(Piece::Rook, color, Square::from_file_rank(file, rank));
                can(right)
                    && (king != 4 || !rook(corner))
                    && (0..8).any(|file| beside(file, king) && rook(file))
            };
            has_king
                && (other(rights[0], 7, |rook, king| rook > king)
                    || other(rights[1], 0, |rook, king| rook < king))
        })
    }

    fn write_castling_fen(&self, fen: &mut String) {
        if self.castling_rights == 0 {
            fen.push('-');
            return;
        }
        if self.chess960 {
            if self.castling_rights & WHITE_KING_CASTLE != 0 {
                fen.push((b'A' + self.castling_rook_file[0]) as char);
            }
            if self.castling_rights & WHITE_QUEEN_CASTLE != 0 {
                fen.push((b'A' + self.castling_rook_file[1]) as char);
            }
            if self.castling_rights & BLACK_KING_CASTLE != 0 {
                fen.push((b'a' + self.castling_rook_file[2]) as char);
            }
            if self.castling_rights & BLACK_QUEEN_CASTLE != 0 {
                fen.push((b'a' + self.castling_rook_file[3]) as char);
            }
            return;
        }
        if self.castling_rights & WHITE_KING_CASTLE != 0 {
            fen.push('K');
        }
        if self.castling_rights & WHITE_QUEEN_CASTLE != 0 {
            fen.push('Q');
        }
        if self.castling_rights & BLACK_KING_CASTLE != 0 {
            fen.push('k');
        }
        if self.castling_rights & BLACK_QUEEN_CASTLE != 0 {
            fen.push('q');
        }
    }
}

#[inline(always)]
fn apply_castling_rights_update(
    chess960: bool,
    rights: u8,
    king_files: [u8; 2],
    rook_from: impl Fn(Color, bool) -> Square,
    from: Square,
    to: Square,
) -> u8 {
    if !chess960 {
        return rights & CASTLING_RIGHTS_UPDATE[from.index()] & CASTLING_RIGHTS_UPDATE[to.index()];
    }
    let mut rights = rights;
    let white_king = Square::from_file_rank(king_files[0], 0);
    let black_king = Square::from_file_rank(king_files[1], 7);
    if from == white_king || to == white_king {
        rights &= !(WHITE_KING_CASTLE | WHITE_QUEEN_CASTLE);
    }
    if from == black_king || to == black_king {
        rights &= !(BLACK_KING_CASTLE | BLACK_QUEEN_CASTLE);
    }
    let wk = rook_from(Color::White, true);
    let wq = rook_from(Color::White, false);
    let bk = rook_from(Color::Black, true);
    let bq = rook_from(Color::Black, false);
    if from == wk || to == wk {
        rights &= !WHITE_KING_CASTLE;
    }
    if from == wq || to == wq {
        rights &= !WHITE_QUEEN_CASTLE;
    }
    if from == bk || to == bk {
        rights &= !BLACK_KING_CASTLE;
    }
    if from == bq || to == bq {
        rights &= !BLACK_QUEEN_CASTLE;
    }
    rights
}

const CASTLING_RIGHTS_UPDATE: [u8; 64] = {
    let mut table = [ALL_CASTLING; 64];
    // White king or rooks move → lose white castling
    table[Square::E1 as usize] = ALL_CASTLING & !WHITE_KING_CASTLE & !WHITE_QUEEN_CASTLE;
    table[Square::A1 as usize] = ALL_CASTLING & !WHITE_QUEEN_CASTLE;
    table[Square::H1 as usize] = ALL_CASTLING & !WHITE_KING_CASTLE;
    // Black king or rooks move → lose black castling
    table[Square::E8 as usize] = ALL_CASTLING & !BLACK_KING_CASTLE & !BLACK_QUEEN_CASTLE;
    table[Square::A8 as usize] = ALL_CASTLING & !BLACK_QUEEN_CASTLE;
    table[Square::H8 as usize] = ALL_CASTLING & !BLACK_KING_CASTLE;
    table
};

// ── Display ─────────────────────────────────────────────────────────────────

impl fmt::Display for Board {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f)?;
        for rank in (0..8).rev() {
            write!(f, "  {} ", rank + 1)?;
            for file in 0..8u8 {
                let sq = Square::from_file_rank(file, rank);
                let ch = match self.piece_on(sq) {
                    Some((piece, color)) => {
                        let c = piece.to_char();
                        if color == Color::Black {
                            c.to_ascii_lowercase()
                        } else {
                            c
                        }
                    }
                    None => '.',
                };
                write!(f, " {ch}")?;
            }
            writeln!(f)?;
        }
        writeln!(f, "\n     a b c d e f g h")?;
        writeln!(f, "\n  Side: {}", self.side_to_move)?;
        write!(f, "  Castling: ")?;
        if self.castling_rights == 0 {
            write!(f, "-")?;
        } else {
            if self.castling_rights & WHITE_KING_CASTLE != 0 {
                write!(f, "K")?;
            }
            if self.castling_rights & WHITE_QUEEN_CASTLE != 0 {
                write!(f, "Q")?;
            }
            if self.castling_rights & BLACK_KING_CASTLE != 0 {
                write!(f, "k")?;
            }
            if self.castling_rights & BLACK_QUEEN_CASTLE != 0 {
                write!(f, "q")?;
            }
        }
        writeln!(f)?;
        write!(f, "  En passant: ")?;
        match self.en_passant {
            Some(sq) => writeln!(f, "{sq}")?,
            None => writeln!(f, "-")?,
        }
        writeln!(f, "  FEN: {}", self.to_fen())?;
        Ok(())
    }
}

impl fmt::Debug for Board {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() {
        crate::init();
    }

    fn play_uci(board: &mut Board, moves: &[&str]) {
        for uci in moves {
            let mv = board
                .generate_legal_moves()
                .iter()
                .find(|mv| mv.to_uci() == *uci)
                .copied()
                .unwrap_or_else(|| panic!("expected legal move {uci}"));
            board.make_move(mv);
        }
    }

    // ── FEN parsing / serialization ─────────────────────────────────────────

    #[test]
    fn test_starting_position_fen_roundtrip() {
        setup();
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let board = Board::from_fen(fen).unwrap();
        assert_eq!(board.to_fen(), fen);
    }

    #[test]
    fn test_fen_with_position() {
        setup();
        let fen = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
        let board = Board::from_fen(fen).unwrap();
        assert_eq!(board.to_fen(), fen);
    }

    #[test]
    fn test_fen_various_positions() {
        setup();
        let fens = [
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1",
            "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w KQkq c6 0 2",
            "8/8/8/8/8/8/8/4K2R w K - 0 1",
            "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
            "r2q1rk1/pP1p2pp/Q4n2/bbp1p3/Np6/1B3NBn/pPPP1PPP/R3K2R b KQ - 0 1",
        ];
        for fen in fens {
            let board =
                Board::from_fen(fen).unwrap_or_else(|e| panic!("Failed to parse FEN '{fen}': {e}"));
            assert_eq!(board.to_fen(), fen, "FEN roundtrip failed for: {fen}");
        }
    }

    #[test]
    fn test_fen_error_handling() {
        setup();
        assert!(Board::from_fen("").is_err());
        assert!(Board::from_fen("garbage").is_err());
        assert!(Board::from_fen("8/8/8/8/8/8/8/8 w KQkq -").is_err()); // missing fields
        assert!(Board::from_fen("8/8/8/8/8/8/8/8 x KQkq - 0 1").is_err()); // invalid color
        assert!(Board::from_fen("8/8/8/8/8/8/8/8 w XQkq - 0 1").is_err()); // invalid castling
    }

    // ── Piece access ────────────────────────────────────────────────────────

    #[test]
    fn test_piece_counts_starting_position() {
        setup();
        let board = Board::new();
        assert_eq!(board.piece_count(Piece::Pawn, Color::White), 8);
        assert_eq!(board.piece_count(Piece::Pawn, Color::Black), 8);
        assert_eq!(board.piece_count(Piece::Rook, Color::White), 2);
        assert_eq!(board.piece_count(Piece::Knight, Color::White), 2);
        assert_eq!(board.piece_count(Piece::Bishop, Color::White), 2);
        assert_eq!(board.piece_count(Piece::Queen, Color::White), 1);
        assert_eq!(board.piece_count(Piece::King, Color::White), 1);
        assert_eq!(board.all_occupancy().count_ones(), 32);
    }

    #[test]
    fn test_king_square() {
        setup();
        let board = Board::new();
        assert_eq!(board.king_square(Color::White), Square::E1);
        assert_eq!(board.king_square(Color::Black), Square::E8);
    }

    #[test]
    fn test_piece_on_starting_position() {
        setup();
        let board = Board::new();
        assert_eq!(
            board.piece_on(Square::E1),
            Some((Piece::King, Color::White))
        );
        assert_eq!(
            board.piece_on(Square::D8),
            Some((Piece::Queen, Color::Black))
        );
        assert_eq!(
            board.piece_on(Square::A2),
            Some((Piece::Pawn, Color::White))
        );
        assert_eq!(board.piece_on(Square::E4), None);
    }

    #[test]
    fn test_piece_of_known_color_on() {
        setup();
        let board = Board::new();
        assert_eq!(
            board.piece_of_color_on(Square::G1, Color::White),
            Some(Piece::Knight)
        );
        assert_eq!(board.piece_of_color_on(Square::G1, Color::Black), None);
        assert_eq!(board.piece_of_color_on(Square::E4, Color::White), None);
    }

    #[test]
    fn mailbox_tracks_bitboards_through_make_unmake() {
        setup();
        let mut board =
            Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1")
                .unwrap();

        let assert_consistent = |board: &Board| {
            for square in 0..64 {
                let square = Square::from_index(square);
                let expected = [Color::White, Color::Black].into_iter().find_map(|color| {
                    Piece::ALL.into_iter().find_map(|piece| {
                        (board.piece_bb(piece, color) & square.bitboard() != 0)
                            .then_some((piece, color))
                    })
                });
                assert_eq!(board.piece_on(square), expected, "{square}");
            }
        };

        assert_consistent(&board);
        let moves = board.generate_legal_moves();
        for &mv in &moves {
            board.make_move(mv);
            assert_consistent(&board);
            board.unmake_move(mv);
            assert_consistent(&board);
        }
    }

    // ── Make / Unmake move ──────────────────────────────────────────────────

    #[test]
    fn test_make_unmake_preserves_board() {
        setup();
        let mut board = Board::new();
        let original_fen = board.to_fen();

        let mv = Move::double_pawn(Square::E2, Square::E4);
        board.make_move(mv);
        assert_ne!(board.to_fen(), original_fen);

        board.unmake_move(mv);
        assert_eq!(board.to_fen(), original_fen);
    }

    #[test]
    fn test_make_unmake_all_legal_moves_starting() {
        setup();
        let mut board = Board::new();
        let original_fen = board.to_fen();
        let original_hash = board.hash;

        let moves = board.generate_legal_moves();
        for mv in &moves {
            board.make_move(*mv);
            board.unmake_move(*mv);
            assert_eq!(
                board.to_fen(),
                original_fen,
                "FEN mismatch after make/unmake of {mv}"
            );
            assert_eq!(
                board.hash, original_hash,
                "Zobrist hash mismatch after make/unmake of {mv}"
            );
        }
    }

    #[test]
    fn test_make_unmake_captures_restore_piece() {
        setup();
        // Position where white can capture: Nxe5
        let fen = "rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 0 3";
        let mut board = Board::from_fen(fen).unwrap();
        let original_fen = board.to_fen();
        let original_hash = board.hash;

        let moves = board.generate_legal_moves();
        for mv in &moves {
            board.make_move(*mv);
            board.unmake_move(*mv);
            assert_eq!(
                board.to_fen(),
                original_fen,
                "FEN mismatch after make/unmake of {mv}"
            );
            assert_eq!(
                board.hash, original_hash,
                "Hash mismatch after make/unmake of {mv}"
            );
        }
    }

    #[test]
    fn test_make_unmake_stress_kiwipete() {
        setup();
        // KiwiPete — complex position with many special moves
        let fen = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        let original_fen = board.to_fen();
        let original_hash = board.hash;

        let moves = board.generate_legal_moves();
        for mv in &moves {
            board.make_move(*mv);
            board.unmake_move(*mv);
            assert_eq!(
                board.to_fen(),
                original_fen,
                "FEN mismatch after make/unmake of {mv} in KiwiPete"
            );
            assert_eq!(
                board.hash, original_hash,
                "Hash mismatch after make/unmake of {mv} in KiwiPete"
            );
        }
    }

    #[test]
    fn test_make_unmake_deep_sequence() {
        setup();
        let mut board = Board::new();
        let original_fen = board.to_fen();

        // Play a sequence of moves and then undo all of them
        let mut played = Vec::new();
        for _ in 0..10 {
            let moves = board.generate_legal_moves();
            if moves.is_empty() {
                break;
            }
            let mv = moves[0];
            board.make_move(mv);
            played.push(mv);
        }

        // Undo all moves in reverse
        for mv in played.iter().rev() {
            board.unmake_move(*mv);
        }

        assert_eq!(
            board.to_fen(),
            original_fen,
            "Board not restored after deep sequence"
        );
    }

    // ── En passant ──────────────────────────────────────────────────────────

    #[test]
    fn test_en_passant_after_double_push() {
        setup();
        let mut board = Board::new();
        let mv = Move::double_pawn(Square::E2, Square::E4);
        board.make_move(mv);
        assert_eq!(board.en_passant, Some(Square::E3));
    }

    #[test]
    fn test_en_passant_cleared_after_non_double_push() {
        setup();
        let mut board = Board::new();
        // 1. e4 e5 2. Nf3 — en passant should be cleared
        board.make_move(Move::double_pawn(Square::E2, Square::E4));
        assert_eq!(board.en_passant, Some(Square::E3));
        board.make_move(Move::double_pawn(Square::E7, Square::E5));
        assert_eq!(board.en_passant, Some(Square::E6));
        board.make_move(Move::quiet(Square::G1, Square::F3)); // knight move
        assert_eq!(
            board.en_passant, None,
            "EP should be cleared after non-double-push"
        );
    }

    // ── Castling rights ─────────────────────────────────────────────────────

    #[test]
    fn test_castling_rights_revoked_on_king_move() {
        setup();
        let fen = "r3k2r/pppppppp/8/8/8/8/PPPPPPPP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();
        assert_eq!(board.castling_rights, ALL_CASTLING);

        // Move white king
        board.make_move(Move::quiet(Square::E1, Square::F1));
        assert_eq!(
            board.castling_rights & (WHITE_KING_CASTLE | WHITE_QUEEN_CASTLE),
            0,
            "White castling should be revoked after king move"
        );
        // Black castling should be preserved
        assert_ne!(
            board.castling_rights & (BLACK_KING_CASTLE | BLACK_QUEEN_CASTLE),
            0
        );
    }

    #[test]
    fn test_castling_rights_revoked_on_rook_move() {
        setup();
        let fen = "r3k2r/pppppppp/8/8/8/8/PPPPPPPP/R3K2R w KQkq - 0 1";
        let mut board = Board::from_fen(fen).unwrap();

        board.make_move(Move::quiet(Square::H1, Square::G1)); // White kingside rook
        assert_eq!(
            board.castling_rights & WHITE_KING_CASTLE,
            0,
            "White kingside castling should be revoked"
        );
        assert_ne!(
            board.castling_rights & WHITE_QUEEN_CASTLE,
            0,
            "White queenside castling should be preserved"
        );
    }

    #[test]
    fn test_castling_rights_revoked_on_rook_capture() {
        setup();
        // Black rook captures white's a1 rook directly
        let fen = "r3k2r/pppppppp/8/8/8/8/1PPPPPPP/r3K2R w Kkq - 0 1";
        let board = Board::from_fen(fen).unwrap();

        // White's a1 rook is already captured (replaced by black rook)
        // So white queenside castling should already be gone? No — the FEN says only K.
        // Let's test: black rook is ON a1, meaning the white rook was captured.
        assert_eq!(
            board.castling_rights & WHITE_QUEEN_CASTLE,
            0,
            "White queenside castling should not be possible with no rook on a1"
        );
    }

    // ── Zobrist hashing ─────────────────────────────────────────────────────

    #[test]
    fn test_zobrist_incremental_consistency() {
        setup();
        let mut board = Board::new();
        let recalculate_hash = |b: &Board| -> u64 {
            // Rebuild hash from scratch
            let z = zobrist();
            let mut h = 0u64;
            for color in [Color::White, Color::Black] {
                for piece in Piece::ALL {
                    for sq_idx in iter_bits(b.piece_bb(piece, color)) {
                        h ^= z.piece_keys[color.index()][piece.index()][sq_idx];
                    }
                }
            }
            h ^= z.castling_keys[b.castling_rights as usize];
            if let Some(ep) = b.en_passant {
                h ^= z.en_passant_keys[ep.file() as usize];
            }
            if b.side_to_move == Color::Black {
                h ^= z.side_to_move_key;
            }
            h
        };

        // Verify initial hash
        assert_eq!(
            board.hash,
            recalculate_hash(&board),
            "Initial hash mismatch"
        );

        // Play 20 random-ish moves and verify hash at each step
        for _ in 0..20 {
            let moves = board.generate_legal_moves();
            if moves.is_empty() {
                break;
            }
            board.make_move(moves[0]);
            assert_eq!(
                board.hash,
                recalculate_hash(&board),
                "Hash mismatch after move, FEN: {}",
                board.to_fen()
            );
        }
    }

    // ── Null move ───────────────────────────────────────────────────────────

    #[test]
    fn test_null_move_round_trip() {
        setup();
        let mut board = Board::new();
        let original_fen = board.to_fen();
        let original_hash = board.hash;

        board.make_null_move();
        assert_eq!(board.side_to_move, Color::Black);
        assert_eq!(board.en_passant, None);

        board.unmake_null_move();
        assert_eq!(board.to_fen(), original_fen);
        assert_eq!(board.hash, original_hash);
    }

    #[test]
    fn repetition_does_not_cross_null_move_boundaries() {
        setup();
        let mut board =
            Board::from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 20 1").unwrap();
        let original_hash = board.hash;

        board.make_null_move();
        board.make_null_move();

        assert_eq!(board.hash, original_hash);
        board.make_null_move();
        board.make_null_move();
        assert!(!board.has_threefold_repetition());
    }

    // ── Game state ──────────────────────────────────────────────────────────

    #[test]
    fn test_not_in_check_starting() {
        setup();
        let board = Board::new();
        assert!(!board.in_check());
    }

    #[test]
    fn a_position_has_to_come_three_times() {
        setup();
        let cycle = ["g1f3", "g8f6", "f3g1", "f6g8"];
        let mut board = Board::new();
        play_uci(&mut board, &cycle);
        assert!(!board.has_threefold_repetition());
        assert!(!board.is_draw());

        let mut threefold = Board::new();
        play_uci(&mut threefold, &cycle);
        play_uci(&mut threefold, &cycle);
        assert!(threefold.has_threefold_repetition());
        assert!(threefold.is_draw());
    }

    #[test]
    fn test_insufficient_material_kk() {
        setup();
        let board = Board::from_fen("8/8/4k3/8/8/4K3/8/8 w - - 0 1").unwrap();
        assert!(board.is_draw(), "K vs K should be a draw");
    }

    #[test]
    fn test_insufficient_material_kbk() {
        setup();
        let board = Board::from_fen("8/8/4k3/8/8/4K3/8/3B4 w - - 0 1").unwrap();
        assert!(board.is_draw(), "K+B vs K should be a draw");
    }

    #[test]
    fn test_stalemate() {
        setup();
        // Classic stalemate: black king trapped by queen
        let mut board = Board::from_fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        assert!(!board.in_check());
        assert!(board.is_stalemate(), "This should be stalemate");
    }

    #[test]
    fn test_checkmate_precedes_fifty_move_draw() {
        setup();
        let mut mate = Board::from_fen("7k/6Q1/6K1/8/8/8/8/8 b - - 100 1").unwrap();
        assert!(mate.in_check());
        assert!(mate.generate_legal_moves().is_empty());
        assert!(!mate.is_draw());

        let drawable = Board::from_fen("7k/8/6KQ/8/8/8/8/8 w - - 100 1").unwrap();
        assert!(drawable.is_draw());
    }

    #[test]
    fn test_display_does_not_panic() {
        setup();
        let board = Board::new();
        let _ = format!("{board}");

        let board2 =
            Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1")
                .unwrap();
        let _ = format!("{board2}");
    }

    #[test]
    fn chess960_cleared_back_rank_encodes_king_takes_rook() {
        setup();
        let mut board = Board::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
        board.set_chess960(true);
        let moves = board.generate_legal_moves();
        assert!(
            moves
                .iter()
                .any(|mv| mv.to_uci() == "e1h1" && mv.flag == MoveFlag::KingCastle)
        );
        assert!(
            moves
                .iter()
                .any(|mv| mv.to_uci() == "e1a1" && mv.flag == MoveFlag::QueenCastle)
        );
        assert!(!moves.iter().any(|mv| mv.to_uci() == "e1g1"));
        assert!(!moves.iter().any(|mv| mv.to_uci() == "e1c1"));
    }

    #[test]
    fn nobody_castles_onto_a_piece() {
        setup();
        // The king stands beside the rook, and a knight stands where the king would land.
        let castles = |fen: &str| {
            let mut board = Board::from_fen(fen).expect("a position");
            board.set_chess960(true);
            let moves = board.generate_legal_moves();
            moves.iter().filter(|mv| mv.is_castling()).count()
        };
        assert_eq!(castles("4k3/8/8/8/8/8/8/4KRN1 w F - 0 1"), 0);
        assert_eq!(castles("4k3/8/8/8/8/8/8/4KR2 w F - 0 1"), 1);
        assert_eq!(castles("4k3/8/8/8/8/8/8/2NRK3 w D - 0 1"), 0);
        assert_eq!(castles("4k3/8/8/8/8/8/8/3RK3 w D - 0 1"), 1);
    }

    #[test]
    fn chess960_castle_make_unmake_restores_startpos() {
        setup();
        let mut board = Board::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
        board.set_chess960(true);
        let hash = board.hash;
        let fen = board.to_fen();
        let castle = *board
            .generate_legal_moves()
            .iter()
            .find(|mv| mv.to_uci() == "e1h1")
            .expect("FRC kingside");
        board.make_move(castle);
        assert_eq!(
            board.piece_on(Square::G1),
            Some((Piece::King, Color::White))
        );
        assert_eq!(
            board.piece_on(Square::F1),
            Some((Piece::Rook, Color::White))
        );
        assert_eq!(board.piece_on(Square::E1), None);
        assert_eq!(board.piece_on(Square::H1), None);
        board.unmake_move(castle);
        assert_eq!(board.hash, hash);
        assert_eq!(board.to_fen(), fen);
    }

    #[test]
    fn shredder_fen_parses_rook_files() {
        setup();
        let board = Board::from_fen("4k3/8/8/8/8/8/8/4KR2 w F - 0 1").unwrap();
        assert!(board.is_chess960());
        let mut playable = board;
        let moves = playable.generate_legal_moves();
        assert!(
            moves
                .iter()
                .any(|mv| mv.to_uci() == "e1f1" && mv.flag == MoveFlag::KingCastle)
        );
    }

    #[test]
    fn a_king_and_a_rook_of_chess960_can_change_places() {
        setup();
        for (before, castle, after) in [
            (
                "4k3/8/8/8/8/8/8/5KR1 w G - 0 1",
                "f1g1",
                "4k3/8/8/8/8/8/8/5RK1 b - - 1 1",
            ),
            (
                "4k3/8/8/8/8/8/8/4K1R1 w G - 0 1",
                "e1g1",
                "4k3/8/8/8/8/8/8/5RK1 b - - 1 1",
            ),
            (
                "4k3/8/8/8/8/8/8/5K1R w H - 0 1",
                "f1h1",
                "4k3/8/8/8/8/8/8/5RK1 b - - 1 1",
            ),
            (
                "2rk4/8/8/8/8/8/8/4K3 b c - 0 1",
                "d8c8",
                "2kr4/8/8/8/8/8/8/4K3 w - - 1 2",
            ),
            (
                "1rk5/8/8/8/8/8/8/4K3 b b - 0 1",
                "c8b8",
                "2kr4/8/8/8/8/8/8/4K3 w - - 1 2",
            ),
        ] {
            let mut board = Board::from_fen(before).expect("a position");
            let (fen, hash) = (board.to_fen(), board.hash);
            let moves = board.generate_legal_moves();
            let mv = *moves
                .iter()
                .find(|mv| mv.to_uci() == castle && mv.is_castling())
                .unwrap_or_else(|| panic!("{castle} in {before}"));
            let wanted = Board::from_fen(after).expect("a position");
            board.make_move(mv);
            assert_eq!(board.to_fen(), after);
            assert_eq!(board.hash, wanted.hash);
            assert_eq!(board.all_occupancy(), wanted.all_occupancy());
            for square in 0..64 {
                let square = Square::from_index(square);
                assert_eq!(board.piece_on(square), wanted.piece_on(square), "{before}");
            }
            board.unmake_move(mv);
            assert_eq!((board.to_fen(), board.hash), (fen, hash));
        }
    }

    #[test]
    fn chess960_is_known_by_where_the_king_and_the_rooks_stand() {
        setup();
        let castle = |fen: &str| {
            let mut board = Board::from_fen(fen).expect("a position");
            let moves = board.generate_legal_moves();
            let castles = moves
                .iter()
                .filter(|mv| matches!(mv.flag, MoveFlag::KingCastle | MoveFlag::QueenCastle));
            let written: Vec<_> = castles.map(|mv| mv.to_uci()).collect();
            (board.is_chess960(), board.to_fen(), written.join(" "))
        };
        let (is_960, fen, written) = castle("1r2k1r1/6p1/8/8/8/8/8/1R2K1R1 w KQkq - 0 1");
        assert!(is_960);
        assert_eq!(fen, "1r2k1r1/6p1/8/8/8/8/8/1R2K1R1 w GBgb - 0 1");
        assert_eq!(written, "e1g1 e1b1");
        // The rooks are in their corners, but the king is not where it is in chess.
        let (is_960, _, written) = castle("r2k3r/8/8/8/8/8/8/R2K3R w KQkq - 0 1");
        assert!(is_960);
        assert_eq!(written, "d1h1 d1a1");
        let (is_960, _, written) = castle("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
        assert!(!is_960);
        assert_eq!(written, "e1g1 e1c1");
        // Rights that nothing supports do not make it another game.
        assert!(!castle("4k3/8/8/8/8/8/8/4K3 w KQkq - 0 1").0);
    }

    #[test]
    fn standard_startpos_fen_unchanged_without_chess960() {
        setup();
        let board = Board::new();
        assert!(!board.is_chess960());
        assert_eq!(
            board.to_fen(),
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
        );
    }
}
