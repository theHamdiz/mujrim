//! Polyglot opening book reader.
//!
//! Reads a `.bin` polyglot book file and probes it for moves
//! based on the current board position's hash.
//!
//! The polyglot format:
//! - Each entry is 16 bytes: 8 bytes key, 2 bytes move, 2 bytes weight, 4 bytes learn
//! - Entries are sorted by key for binary search
//! - The key is a Zobrist hash computed with polyglot's own hashing scheme

use std::path::{Path, PathBuf};

use crate::chess_move::MoveFlag;
use crate::{Board, Color, Move, Piece, Square};

/// A single entry from a polyglot opening book.
#[derive(Clone, Copy, Debug)]
struct BookEntry {
    key: u64,
    raw_move: u16,
    weight: u16,
}

/// A legal book move with its polyglot weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeightedBookMove {
    pub mv: Move,
    pub weight: u16,
}

/// Polyglot opening book.
pub struct OpeningBook {
    entries: Vec<BookEntry>,
}

impl OpeningBook {
    /// Loads a polyglot book from raw bytes.
    pub fn from_bytes(data: &[u8]) -> Result<Self, String> {
        if !data.len().is_multiple_of(16) {
            return Err("Invalid polyglot book: size not multiple of 16".to_string());
        }
        let count = data.len() / 16;
        let mut entries = Vec::with_capacity(count);

        for i in 0..count {
            let offset = i * 16;
            let key = u64::from_be_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
                data[offset + 4],
                data[offset + 5],
                data[offset + 6],
                data[offset + 7],
            ]);
            let raw_move = u16::from_be_bytes([data[offset + 8], data[offset + 9]]);
            let weight = u16::from_be_bytes([data[offset + 10], data[offset + 11]]);
            // learn field at offset+12..16 is ignored

            entries.push(BookEntry {
                key,
                raw_move,
                weight,
            });
        }

        Ok(Self { entries })
    }

    /// Loads a supported opening-book file into memory.
    pub fn load(path: &Path) -> Result<Self, String> {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        if !extension.eq_ignore_ascii_case("bin") {
            return Err(format!(
                "unsupported opening-book format '{}'; supported: Polyglot .bin",
                path.display()
            ));
        }
        let data = std::fs::read(path).map_err(|error| {
            format!("failed to read opening book '{}': {error}", path.display())
        })?;
        if data.is_empty() {
            return Err(format!("opening book '{}' is empty", path.display()));
        }
        Self::from_bytes(&data)
    }

    /// The first book in a `books` folder near the program, or the one that `MUJRIM_BOOK` names.
    pub fn load_default() -> Result<Self, String> {
        let books = book_candidates();
        let first = books.iter().find_map(|path| Self::load(path).ok());
        first.ok_or_else(|| "no opening book was found in a folder named books".to_owned())
    }

    /// Probes the book for a move in the given position.
    /// Uses polyglot hashing to find the position, then picks
    /// a weighted random move from all matching entries.
    pub fn probe(&self, board: &Board) -> Option<Move> {
        let matches = self.entries_for(board);
        if matches.is_empty() {
            return None;
        }

        // Pick the highest-weight move (deterministic, strongest line)
        let best = matches.iter().max_by_key(|e| e.weight)?;
        decode_polyglot_move(board, best.raw_move)
    }

    /// What the book knows about a position. Nothing about variants, whose moves mean
    /// something else.
    fn entries_for(&self, board: &Board) -> Vec<BookEntry> {
        if board.game().is_some() {
            return Vec::new();
        }
        self.find_entries(polyglot_hash(board))
    }

    /// Every legal book reply in `board`, highest weight first.
    pub fn weighted_moves(&self, board: &Board) -> Vec<WeightedBookMove> {
        let mut moves = Vec::new();
        for entry in self.entries_for(board) {
            if let Some(mv) = decode_polyglot_move(board, entry.raw_move) {
                moves.push(WeightedBookMove {
                    mv,
                    weight: entry.weight,
                });
            }
        }
        moves.sort_by(|left, right| {
            right
                .weight
                .cmp(&left.weight)
                .then_with(|| left.mv.to_uci().cmp(&right.mv.to_uci()))
        });
        moves
    }

    pub fn contains_position(&self, board: &Board) -> bool {
        !self.entries_for(board).is_empty()
    }

    /// Binary search to find all entries matching the key.
    fn find_entries(&self, key: u64) -> Vec<BookEntry> {
        let mut result = Vec::new();

        // Binary search for first match
        let idx = match self.entries.binary_search_by_key(&key, |e| e.key) {
            Ok(i) => i,
            Err(_) => return result,
        };

        // Scan backwards for more matches
        let mut i = idx;
        while i > 0 && self.entries[i - 1].key == key {
            i -= 1;
        }

        // Collect all matches
        while i < self.entries.len() && self.entries[i].key == key {
            result.push(self.entries[i]);
            i += 1;
        }

        result
    }
}

fn book_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(explicit) = std::env::var_os("MUJRIM_BOOK") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            candidates.push(path);
        } else {
            collect_book_files(&path, 0, &mut candidates);
        }
    }
    if let Ok(executable) = std::env::current_exe() {
        for ancestor in executable
            .parent()
            .into_iter()
            .flat_map(|path| path.ancestors())
            .take(7)
        {
            collect_book_files(&ancestor.join("books"), 0, &mut candidates);
        }
    }
    if let Ok(current) = std::env::current_dir() {
        collect_book_files(&current.join("books"), 0, &mut candidates);
        collect_book_files(&current.join("dist").join("books"), 0, &mut candidates);
    }
    candidates
}

fn collect_book_files(directory: &Path, depth: usize, output: &mut Vec<PathBuf>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_book_files(&path, depth + 1, output);
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("bin"))
        {
            output.push(path);
        }
    }
}

/// Decode a polyglot raw move into a Move struct.
/// Polyglot encoding: bits 0-5: to_file*8 + to_rank (but reversed)
///   bits 0-2: to file, bits 3-5: to rank, bits 6-8: from file, bits 9-11: from rank
///   bits 12-14: promotion piece (0=none, 1=knight, 2=bishop, 3=rook, 4=queen)
fn decode_polyglot_move(board: &Board, raw: u16) -> Option<Move> {
    let mut board_clone = board.clone();
    let to_file = (raw & 0x07) as usize;
    let to_rank = ((raw >> 3) & 0x07) as usize;
    let from_file = ((raw >> 6) & 0x07) as usize;
    let from_rank = ((raw >> 9) & 0x07) as usize;
    let promotion = ((raw >> 12) & 0x07) as usize;

    let from_sq = Square::from_file_rank(from_file as u8, from_rank as u8);
    let to_sq = Square::from_file_rank(to_file as u8, to_rank as u8);

    // Handle castling: polyglot encodes castling as king captures rook
    if let Some((Piece::King, _color)) = board.piece_on(from_sq) {
        let from_f = from_file;
        let to_f = to_file;

        // Kingside castling
        if from_f == 4 && to_f == 7 {
            let castle_to = Square::from_file_rank(6, from_rank as u8);
            let legal = board_clone.generate_legal_moves();
            return legal
                .iter()
                .find(|m| m.from == from_sq && m.to == castle_to && m.flag == MoveFlag::KingCastle)
                .copied();
        }
        // Queenside castling
        if from_f == 4 && to_f == 0 {
            let castle_to = Square::from_file_rank(2, from_rank as u8);
            let legal = board_clone.generate_legal_moves();
            return legal
                .iter()
                .find(|m| m.from == from_sq && m.to == castle_to && m.flag == MoveFlag::QueenCastle)
                .copied();
        }
    }

    // Handle promotion
    if promotion > 0 {
        let promo_piece = match promotion {
            1 => Piece::Knight,
            2 => Piece::Bishop,
            3 => Piece::Rook,
            4 => Piece::Queen,
            _ => Piece::Queen,
        };
        let legal = board_clone.generate_legal_moves();
        return legal
            .iter()
            .find(|m| m.from == from_sq && m.to == to_sq && m.promotion == Some(promo_piece))
            .copied();
    }

    // Normal move — match against legal moves
    let legal = board_clone.generate_legal_moves();
    legal
        .iter()
        .find(|m| m.from == from_sq && m.to == to_sq)
        .copied()
}

// ── Polyglot Zobrist hashing ────────────────────────────────────────────────
// Polyglot uses its own Zobrist keys, different from the engine's internal ones.

/// Compute the polyglot hash for a board position.
fn polyglot_hash(board: &Board) -> u64 {
    let mut hash = 0u64;

    // Pieces
    for sq_idx in 0..64 {
        let sq = Square::from_index(sq_idx);
        if let Some((piece, color)) = board.piece_on(sq) {
            let poly_piece = polyglot_piece_index(piece, color);
            // Polyglot squares: rank*8+file (a1=0, b1=1, ..., h8=63)
            let poly_sq = sq_idx;
            hash ^= POLY_RANDOM[64 * poly_piece + poly_sq];
        }
    }

    // Castling
    if board.castling_rights & crate::board::WHITE_KING_CASTLE != 0 {
        hash ^= POLY_RANDOM[768];
    }
    if board.castling_rights & crate::board::WHITE_QUEEN_CASTLE != 0 {
        hash ^= POLY_RANDOM[769];
    }
    if board.castling_rights & crate::board::BLACK_KING_CASTLE != 0 {
        hash ^= POLY_RANDOM[770];
    }
    if board.castling_rights & crate::board::BLACK_QUEEN_CASTLE != 0 {
        hash ^= POLY_RANDOM[771];
    }

    // En passant (only if there's actually a pawn that can capture)
    if let Some(ep_sq) = board.en_passant {
        let ep_file = ep_sq.file() as usize;
        // Verify there's a pawn that can capture en passant
        let has_ep_capture = match board.side_to_move {
            Color::White => {
                let ep_idx = ep_sq.index();
                let pawns = board.piece_bb(Piece::Pawn, Color::White);
                (ep_idx > 0 && ep_idx % 8 > 0 && pawns & (1u64 << (ep_idx - 9)) != 0)
                    || (ep_idx % 8 < 7 && pawns & (1u64 << (ep_idx - 7)) != 0)
            }
            Color::Black => {
                let ep_idx = ep_sq.index();
                let pawns = board.piece_bb(Piece::Pawn, Color::Black);
                (ep_idx < 56 && ep_idx % 8 > 0 && pawns & (1u64 << (ep_idx + 7)) != 0)
                    || (ep_idx < 56 && ep_idx % 8 < 7 && pawns & (1u64 << (ep_idx + 9)) != 0)
            }
        };
        if has_ep_capture {
            hash ^= POLY_RANDOM[772 + ep_file];
        }
    }

    // Side to move
    if board.side_to_move == Color::White {
        hash ^= POLY_RANDOM[780];
    }

    hash
}

/// Maps Piece + Color to polyglot piece index.
/// Polyglot order: BlackPawn=0, WhitePawn=1, BlackKnight=2, WhiteKnight=3, ...
fn polyglot_piece_index(piece: Piece, color: Color) -> usize {
    let kind = match piece {
        Piece::Pawn => 0,
        Piece::Knight => 1,
        Piece::Bishop => 2,
        Piece::Rook => 3,
        Piece::Queen => 4,
        Piece::King => 5,
    };
    kind * 2 + if color == Color::White { 1 } else { 0 }
}

/// The 781 polyglot random keys (from PolyGlot source).
/// 64 squares * 12 piece types = 768 piece keys
/// + 4 castling keys + 8 en passant files + 1 side to move = 781 total
const POLY_RANDOM: [u64; 781] = include!("polyglot_keys.inc");

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() {
        crate::init();
    }

    #[test]
    fn test_polyglot_hash_startpos() {
        setup();
        let board = Board::new();
        let hash = polyglot_hash(&board);
        // Known polyglot hash for starting position
        assert_eq!(
            hash, 0x463b96181691fc9c,
            "Polyglot hash mismatch for startpos"
        );
    }

    #[test]
    fn test_decode_move_basic() {
        setup();
        let board = Board::new();
        // e2e4 in polyglot: from=(1,4) to=(3,4) → raw = (1<<9)|(4<<6)|(3<<3)|4
        let raw = (1u16 << 9) | (4u16 << 6) | (3u16 << 3) | 4u16;
        let mv = decode_polyglot_move(&board, raw);
        assert!(mv.is_some(), "Should decode e2e4");
        let mv = mv.unwrap();
        assert_eq!(mv.to_uci(), "e2e4");
    }

    #[test]
    fn test_empty_book() {
        setup();
        let book = OpeningBook::from_bytes(&[]).unwrap();
        let board = Board::new();
        assert!(book.probe(&board).is_none());
        assert!(book.weighted_moves(&board).is_empty());
        assert!(!book.contains_position(&board));
    }

    #[test]
    fn a_folder_offers_its_books_in_order() {
        let folder = std::env::temp_dir().join(format!("mujrim-books-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("more")).unwrap();
        for name in ["b.bin", "a.BIN", "notes.txt", "more/c.bin"] {
            std::fs::write(folder.join(name), [0; 16]).unwrap();
        }
        let mut found = Vec::new();
        collect_book_files(&folder, 0, &mut found);
        let all_read = found.iter().all(|path| OpeningBook::load(path).is_ok());
        let wrong_kind = OpeningBook::load(&folder.join("notes.txt")).is_err();
        std::fs::remove_dir_all(&folder).unwrap();
        let names = ["a.BIN", "b.bin", "more/c.bin"];
        assert_eq!(found, names.map(|name| folder.join(name)));
        assert!(all_read && wrong_kind);
    }
}
