//! Boards with the rules of a chess variant.
//!
//! A board of chess knows nothing of this but a pointer that is empty. One of a variant asks
//! [`Game`] for everything and shows its pieces. In text its FEN begins with the name of the
//! variant, as in `atomic rnbqkbnr/… w KQkq - 0 1`, so that whatever keeps a FEN keeps the
//! variant too.

use variants::{Ending, Game, Variant, Verdict, start_of};

use super::{BLACK_KING_CASTLE, BLACK_QUEEN_CASTLE, Board, WHITE_KING_CASTLE, WHITE_QUEEN_CASTLE};
use crate::chess_move::{Move, MoveFlag, MoveList};
use crate::piece::{Color, Piece};
use crate::square::Square;

/// The game behind a board of a variant.
#[derive(Clone)]
pub(super) struct Ruled {
    game: Game,
    /// For taking moves back.
    past: Vec<Game>,
}

const fn theirs(color: Color) -> position::Color {
    match color {
        Color::White => position::Color::White,
        Color::Black => position::Color::Black,
    }
}

/// The colour as this crate has it.
pub const fn color_of(color: position::Color) -> Color {
    match color {
        position::Color::White => Color::White,
        position::Color::Black => Color::Black,
    }
}

const fn piece_of(kind: position::Kind) -> Piece {
    Piece::ALL[kind.index()]
}

/// The name of a variant at the front of a FEN, and the FEN that other programs understand.
pub fn split_fen(fen: &str) -> (Variant, &str) {
    let fen = fen.trim();
    fen.split_once(char::is_whitespace)
        .filter(|(name, _)| !name.contains('/'))
        .and_then(|(name, rest)| Some((name.parse().ok()?, rest.trim_start())))
        .unwrap_or((Variant::Standard, fen))
}

/// A FEN with the name of its variant in front, unless it is that of chess.
pub fn name_fen(variant: Variant, fen: &str) -> String {
    match variant {
        Variant::Standard => fen.to_owned(),
        _ => format!("{} {fen}", variant.uci()),
    }
}

impl Board {
    /// The start of a variant.
    pub fn start(variant: Variant) -> Self {
        Self::of_variant(variant, start_of(variant)).expect("the starts are valid")
    }

    /// Reads a FEN without a name in front.
    pub fn of_variant(variant: Variant, fen: &str) -> Result<Self, String> {
        if variant == Variant::Standard {
            return Self::from_fen(fen);
        }
        let mut board = Self::empty();
        board.ruled = Some(Box::new(Ruled {
            game: Game::from_fen(variant, fen)?,
            past: Vec::new(),
        }));
        board.show();
        Ok(board)
    }

    pub fn variant(&self) -> Variant {
        self.game().map_or(Variant::Standard, Game::variant)
    }

    /// The game of a variant, unless this is chess.
    pub fn game(&self) -> Option<&Game> {
        self.ruled.as_ref().map(|ruled| &ruled.game)
    }

    /// How many pieces of a kind a side can drop.
    pub fn in_hand(&self, color: Color, piece: Piece) -> u8 {
        self.game().map_or(0, |game| {
            let kind = position::Kind::ALL[piece.index()];
            game.position().hand(theirs(color), kind)
        })
    }

    /// The checks a side has given, where they are counted.
    pub fn checks_given(&self, color: Color) -> Option<u8> {
        self.game()
            .filter(|game| game.variant() == Variant::ThreeCheck)
            .map(|game| game.position().checks(theirs(color)))
    }

    /// How the game ended in this position, if it did.
    pub fn verdict(&self) -> Option<Verdict> {
        let end = |winner, how| Some(Verdict { winner, how });
        if let Some(game) = self.game() {
            return game.verdict().or_else(|| {
                self.has_threefold_repetition().then_some(Verdict {
                    winner: None,
                    how: Ending::Repetition,
                })
            });
        }
        if self.clone().generate_legal_moves().is_empty() {
            return if self.in_check() {
                end(Some(!theirs(self.side_to_move)), Ending::Checkmate)
            } else {
                end(None, Ending::Stalemate)
            };
        }
        if self.has_threefold_repetition() {
            return end(None, Ending::Repetition);
        }
        if self.is_insufficient_material() {
            return end(None, Ending::BareKings);
        }
        (self.halfmove_clock >= 100).then_some(Verdict {
            winner: None,
            how: Ending::FiftyMoves,
        })
    }

    /// Takes over what the game knows, for everybody who looks at the fields of a board.
    fn show(&mut self) {
        let Some(game) = self.game().copied() else {
            return;
        };
        let position = game.position();
        for color in [Color::White, Color::Black] {
            for kind in position::Kind::ALL {
                self.pieces[color.index()][kind.index()] = position.pieces(theirs(color), kind);
            }
        }
        self.update_occupancy();
        self.side_to_move = color_of(position.side());
        self.en_passant = position
            .en_passant()
            .map(|square| Square::from_index(square.index()));
        self.halfmove_clock = position.halfmoves().into();
        self.fullmove_number = position.number().into();
        self.hash = position.key();
        self.castling_rights = 0;
        for (color, kingside, queenside) in [
            (
                position::Color::White,
                WHITE_KING_CASTLE,
                WHITE_QUEEN_CASTLE,
            ),
            (
                position::Color::Black,
                BLACK_KING_CASTLE,
                BLACK_QUEEN_CASTLE,
            ),
        ] {
            for rook in position.castling_rooks(color) {
                let short = position.king(color).is_some_and(|king| rook > king);
                self.castling_rights |= if short { kingside } else { queenside };
            }
        }
    }

    pub(super) fn play_ruled(&mut self, mv: Move) {
        let hash = self.hash;
        let Some(ruled) = &mut self.ruled else { return };
        // A move that is not legal changes nothing.
        let before = ruled.game;
        if let Some(mv) = find(&before, mv) {
            ruled.game = before.play(mv);
        } else {
            debug_assert!(false, "{mv} is not legal in {}", before.to_fen());
        }
        ruled.past.push(before);
        self.hash_history.push(hash);
        self.plies_from_null += 1;
        self.show();
    }

    /// Passes the turn, to see what the other side threatens.
    pub(super) fn pass_ruled(&mut self) {
        let hash = self.hash;
        if let Some(ruled) = &mut self.ruled {
            ruled.past.push(ruled.game);
            ruled.game = ruled.game.pass();
            self.hash_history.push(hash);
            self.plies_from_null = 0;
            self.show();
        }
    }

    pub(super) fn take_back_ruled(&mut self) {
        let Some(ruled) = &mut self.ruled else { return };
        if let Some(before) = ruled.past.pop() {
            ruled.game = before;
            self.hash_history.pop();
            self.plies_from_null = self.plies_from_null.saturating_sub(1);
            self.show();
        }
    }

    pub(super) fn ruled_moves(game: &Game) -> MoveList {
        let mut moves = MoveList::new();
        for &mv in game.legal_moves().iter() {
            moves.push(shown(mv));
        }
        moves
    }
}

/// The move as the rest of the program knows it.
fn shown(mv: variants::Move) -> Move {
    let square = |square: position::Square| Square::from_index(square.index());
    let to = square(mv.to());
    let Some(from) = mv.from().map(square) else {
        let piece = mv.drop().map_or(Piece::Pawn, piece_of);
        return Move::drop(piece, to);
    };
    if mv.is_castling() {
        let king_to = square(mv.castled_king());
        return if king_to.file() == 6 {
            Move::king_castle(from, king_to)
        } else {
            Move::queen_castle(from, king_to)
        };
    }
    let flag = match (mv.promotion(), mv.is_capture()) {
        (Some(_), true) => MoveFlag::PromotionCapture,
        (Some(_), false) => MoveFlag::Promotion,
        (None, _) if mv.is_en_passant() => MoveFlag::EnPassant,
        (None, true) => MoveFlag::Capture,
        (None, false) if mv.is_double_push() => MoveFlag::DoublePawn,
        (None, false) => MoveFlag::Quiet,
    };
    Move {
        from,
        to,
        promotion: mv.promotion().map(piece_of),
        flag,
    }
}

fn find(game: &Game, mv: Move) -> Option<variants::Move> {
    let same = |other: Move| {
        (other.from, other.to, other.promotion) == (mv.from, mv.to, mv.promotion)
            && (other.flag == MoveFlag::Drop) == (mv.flag == MoveFlag::Drop)
    };
    let moves = game.legal_moves();
    moves.iter().copied().find(|&other| same(shown(other)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(board: &mut Board, text: &str) {
        for uci in text.split_whitespace() {
            let wanted = Move::from_uci(uci).unwrap();
            let mv = *board
                .generate_legal_moves()
                .iter()
                .find(|mv| mv.to_uci() == wanted.to_uci())
                .unwrap_or_else(|| panic!("{uci} in {}", board.to_fen()));
            board.make_move(mv);
        }
    }

    #[test]
    fn a_board_of_a_variant_keeps_its_rules_through_its_text() {
        for variant in Variant::ALL {
            let board = Board::start(variant);
            let fen = board.to_fen();
            let again = Board::from_fen(&fen).unwrap();
            assert_eq!(again.variant(), variant, "{fen}");
            assert_eq!(again.to_fen(), fen);
            assert_eq!(name_fen(variant, split_fen(&fen).1), fen);
            assert_eq!(fen.contains(variant.uci()), variant != Variant::Standard);
        }
    }

    #[test]
    fn moves_and_their_return_change_what_is_shown() {
        let mut board = Board::start(Variant::Crazyhouse);
        let start = board.to_fen();
        play(&mut board, "e2e4 d7d5 e4d5 d8d5 b1c3 d5d6");
        assert_eq!(board.in_hand(Color::White, Piece::Pawn), 1);
        play(&mut board, "P@d5");
        assert_eq!(board.in_hand(Color::White, Piece::Pawn), 0);
        let pawn = Some((Piece::Pawn, Color::White));
        assert_eq!(board.piece_on("d5".parse().unwrap()), pawn);
        let drop = Move::from_uci("P@d5").unwrap();
        for _ in 0..7 {
            board.unmake_move(drop);
        }
        board.make_null_move();
        assert_eq!(board.side_to_move, Color::Black);
        board.unmake_null_move();
        assert_eq!(board.to_fen(), start);
        assert!(board.hash_history.is_empty());
    }

    #[test]
    fn castling_works_where_the_rules_allow_it() {
        let mut board = Board::start(Variant::Atomic);
        play(&mut board, "e2e3 e7e6 g1f3 g8f6 f1e2 f8e7 e1g1");
        assert_eq!(
            board.piece_on(Square::F1),
            Some((Piece::Rook, Color::White))
        );
        assert_eq!(
            board.castling_rights,
            BLACK_KING_CASTLE | BLACK_QUEEN_CASTLE
        );
    }

    #[test]
    fn every_end_is_named() {
        let end = |fen: &str, moves: &str| {
            let mut board = Board::from_fen(fen).unwrap();
            play(&mut board, moves);
            board.verdict().map(|verdict| (verdict.winner, verdict.how))
        };
        let start = Board::new().to_fen();
        let white = Some(position::Color::White);
        let black = Some(position::Color::Black);
        assert_eq!(end(&start, ""), None);
        assert_eq!(
            end(&start, "f2f3 e7e5 g2g4 d8h4"),
            Some((black, Ending::Checkmate))
        );
        let around = "g1f3 g8f6 f3g1 f6g8 g1f3 g8f6 f3g1 f6g8";
        assert_eq!(end(&start, around), Some((None, Ending::Repetition)));
        let atomic = Board::start(Variant::Atomic).to_fen();
        assert_eq!(end(&atomic, around), Some((None, Ending::Repetition)));
        assert_eq!(
            end("kingofthehill 4k3/8/8/8/8/3K4/8/8 w - - 0 1", "d3d4"),
            Some((white, Ending::KingOnTheHill))
        );
        assert_eq!(
            end("antichess 8/8/8/8/8/2k5/1P6/8 w - - 0 1", "b2c3"),
            Some((black, Ending::NothingLeft))
        );
        assert_eq!(
            end("4k3/8/8/8/8/8/8/4KN2 w - - 0 1", ""),
            Some((None, Ending::BareKings))
        );
    }
}
