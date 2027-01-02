//! Game state management for the Mujrim UI.

use mujrim_study::board_marks::{ArrowRole, BoardArrow, MarkColor};
use types::{Board, Color, Piece, Square};

use super::arrows::{ArrowColor, user_arrow};
use super::premove::{self, MAX_PREMOVES, Premove, Preview};

/// Maps a board display cell `(row, col)` (0 = top/left of the widget) to a chess square.
pub fn display_to_square(row: usize, col: usize, flipped: bool) -> Square {
    let rank = if flipped { row } else { 7 - row };
    let file = if flipped { 7 - col } else { col };
    Square::from_index(rank * 8 + file)
}

/// Maps a board-local pointer position to a display cell `(row, col)`.
pub fn point_to_display(x: f32, y: f32, sq_size: f32) -> Option<(usize, usize)> {
    if !(sq_size.is_finite() && sq_size > 0.0) {
        return None;
    }
    let col = (x / sq_size).floor() as i32;
    let row = (y / sq_size).floor() as i32;
    if (0..8).contains(&col) && (0..8).contains(&row) {
        Some((row as usize, col as usize))
    } else {
        None
    }
}

/// Holds the current game state.
#[derive(Clone)]
pub struct GameState {
    pub board: Board,
    /// Currently selected square (for move input).
    pub selected_square: Option<Square>,
    /// The piece out of the hand that is being dropped.
    pub dropping: Option<Piece>,
    /// Squares highlighted as legal move targets.
    pub legal_highlights: Vec<Square>,
    /// Last move from/to squares for highlighting.
    pub last_move_squares: Vec<Square>,
    /// Whether the board is flipped (black at bottom).
    pub flipped: bool,
    /// Whether the game is over.
    pub game_over: bool,
    /// Moves made in advance, the next one first.
    pub premove_queue: Vec<Premove>,
    /// User-drawn annotation arrows.
    pub arrows: Vec<BoardArrow>,
    /// Squares a person has marked.
    pub marks: Vec<(Square, MarkColor)>,
    /// A pawn's move that waits for the piece it becomes.
    pub promoting: Option<(Square, Square)>,
    /// Engine / coach / ponder / last-move overlay arrows.
    pub overlay_arrows: Vec<BoardArrow>,
    /// Starting square of an arrow being drawn (right-click drag).
    pub arrow_start: Option<Square>,
    /// Piece drag origin (left-button press).
    pub drag_from: Option<Square>,
    /// Square currently under the pointer while dragging.
    pub drag_over: Option<Square>,
    /// Whether the pressed piece was chosen before, so that letting go gives it up.
    pressed_again: bool,
}

/// What letting go of a piece came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// Its square is one of those it can go to.
    Go {
        from: Square,
        dropped: bool,
    },
    /// A piece out of the hand can come down there.
    Drop(Piece),
    Nothing,
}

impl GameState {
    pub fn new(board: Board) -> Self {
        Self {
            board,
            selected_square: None,
            dropping: None,
            legal_highlights: Vec::new(),
            last_move_squares: Vec::new(),
            flipped: false,
            game_over: false,
            premove_queue: Vec::new(),
            arrows: Vec::new(),
            marks: Vec::new(),
            promoting: None,
            overlay_arrows: Vec::new(),
            arrow_start: None,
            drag_from: None,
            drag_over: None,
            pressed_again: false,
        }
    }

    /// The arrows of the last move, of the answer an engine expects and of its analysis. Which of
    /// them are drawn is up to the settings.
    pub fn refresh_move_overlays(
        &mut self,
        ponder: Option<(Square, Square)>,
        analysis: &[BoardArrow],
    ) {
        let mut overlays = Vec::new();
        if self.last_move_squares.len() == 2 {
            overlays.push(
                BoardArrow::new(
                    self.last_move_squares[0],
                    self.last_move_squares[1],
                    MarkColor::Gold,
                    ArrowRole::LastMove,
                )
                .with_opacity(0.85),
            );
        }
        if let Some((from, to)) = ponder {
            overlays.push(
                BoardArrow::new(from, to, MarkColor::Cyan, ArrowRole::Ponder).with_opacity(0.35),
            );
        }
        overlays.extend(analysis.iter().cloned());
        self.overlay_arrows = overlays;
    }

    /// The piece a person sees on a square: with their premoves played, if there are any.
    pub fn shown_piece(&self, square: Square) -> Option<(Piece, Color)> {
        if self.premove_queue.is_empty() {
            self.board.piece_on(square)
        } else {
            Preview::new(&self.board, &self.premove_queue).piece_on(square)
        }
    }

    /// Selects a square and marks where its piece can go. While it is not the turn of `side`,
    /// that is where a premove can send it.
    pub fn select_square(&mut self, square: Square, side: Color) {
        self.selected_square = Some(square);
        self.dropping = None;
        self.legal_highlights = if self.board.side_to_move == side {
            let moves = self.board.generate_legal_moves();
            let mut squares: Vec<Square> = moves
                .iter()
                .filter(|mv| mv.from == square && mv.dropped().is_none())
                .map(|mv| mv.to)
                .collect();
            // A promotion is four moves to the same square.
            squares.dedup();
            squares
        } else {
            premove::destinations(&self.board, &self.premove_queue, side, square)
        };
    }

    /// Takes a piece out of the hand of the side to move and marks where it can come down.
    pub fn take_from_hand(&mut self, piece: Piece) {
        self.deselect();
        if self.board.in_hand(self.board.side_to_move, piece) == 0 {
            return;
        }
        let moves = self.board.generate_legal_moves();
        let drops = moves.iter().filter(|mv| mv.dropped() == Some(piece));
        self.legal_highlights = drops.map(|mv| mv.to).collect();
        self.dropping = Some(piece);
    }

    /// Whether the board follows the pointer without a button held down.
    pub fn carries(&self) -> bool {
        self.promoting.is_some() || self.dropping.is_some()
    }

    /// Puts the piece out of the hand on `target`.
    pub fn try_drop(&mut self, target: Square) -> Option<types::Move> {
        let piece = self.dropping?;
        let legal = self.board.generate_legal_moves();
        let wanted = |mv: &types::Move| mv.dropped() == Some(piece) && mv.to == target;
        let mv = legal.iter().copied().find(wanted)?;
        self.play(mv);
        Some(mv)
    }

    /// The pieces a pawn can become on `target`, the usual one first.
    pub fn promotions(&self, from: Square, target: Square) -> Vec<Piece> {
        let moves = self.board.clone().generate_legal_moves();
        let here = moves.iter().filter(|mv| (mv.from, mv.to) == (from, target));
        let mut pieces: Vec<Piece> = here.filter_map(|mv| mv.promotion).collect();
        pieces.sort_by_key(|piece| match piece {
            Piece::Queen => 0,
            Piece::Knight => 1,
            Piece::Rook => 2,
            Piece::Bishop => 3,
            _ => 4,
        });
        pieces
    }

    /// Deselect the current square and clear highlights.
    pub fn deselect(&mut self) {
        self.selected_square = None;
        self.dropping = None;
        self.legal_highlights.clear();
        self.drag_from = None;
        self.drag_over = None;
        self.promoting = None;
        self.pressed_again = false;
    }

    /// Keeps a chosen piece in hand when the opponent has moved, as long as it is still there.
    pub fn keep_selection(&mut self, side: Color) {
        let Some(square) = self.selected_square else {
            return;
        };
        if self
            .shown_piece(square)
            .is_some_and(|(_, color)| color == side)
        {
            self.promoting = None;
            self.select_square(square, side);
        } else {
            self.deselect();
        }
    }

    /// Queues a premove from the selected square to `target`.
    pub fn queue_premove(&mut self, target: Square, human: Color, allow_multi: bool) -> bool {
        let Some(from) = self.selected_square else {
            return false;
        };
        if !allow_multi {
            self.premove_queue.clear();
        }
        let premove = premove::make_premove(&self.board, &self.premove_queue, human, from, target);
        self.deselect();
        match premove {
            Some(premove) if self.premove_queue.len() < MAX_PREMOVES => {
                self.premove_queue.push(premove);
                true
            }
            _ => false,
        }
    }

    pub fn clear_premoves(&mut self) {
        if !self.premove_queue.is_empty() {
            self.premove_queue.clear();
            self.deselect();
        }
    }

    /// The next premove as a move of the board, which is then no longer in the queue. One that
    /// cannot be played takes all behind it along.
    pub fn next_premove(&mut self) -> Option<types::Move> {
        if self.premove_queue.is_empty() {
            return None;
        }
        let next = self.premove_queue.remove(0);
        let moves = self.board.generate_legal_moves();
        let found = moves.iter().copied().find(|mv| {
            (mv.from, mv.to) == (next.from, next.to)
                && mv.dropped().is_none()
                && (mv.promotion.is_none() || mv.promotion == next.promotion)
        });
        if found.is_none() {
            self.clear_premoves();
        }
        found
    }

    /// A press on `square` by the player of `side`: it takes up a piece, or names where the chosen
    /// one goes.
    pub fn press(&mut self, square: Square, side: Color) {
        let chosen = self.selected_square.is_some() || self.dropping.is_some();
        if chosen && self.legal_highlights.contains(&square) {
            return;
        }
        let own = self
            .shown_piece(square)
            .is_some_and(|(_, color)| color == side);
        if own {
            let again = self.selected_square == Some(square);
            self.begin_drag(square);
            self.select_square(square, side);
            self.pressed_again = again;
        } else {
            self.deselect();
        }
    }

    /// Letting go over `square`.
    pub fn release(&mut self, square: Square) -> Release {
        let dropped = self.drag_from.take().is_some();
        self.drag_over = None;
        let Some(from) = self.selected_square else {
            let lands = self.legal_highlights.contains(&square);
            return match self.dropping.filter(|_| lands) {
                Some(piece) => Release::Drop(piece),
                None => Release::Nothing,
            };
        };
        if square == from {
            if self.pressed_again {
                self.deselect();
            }
            return Release::Nothing;
        }
        if self.legal_highlights.contains(&square) {
            return Release::Go { from, dropped };
        }
        Release::Nothing
    }

    /// Takes hold of the piece on a square.
    pub fn begin_drag(&mut self, from: Square) {
        self.drag_from = Some(from);
        self.drag_over = Some(from);
        self.selected_square = Some(from);
    }

    pub fn end_drag(&mut self) -> Option<(Square, Square)> {
        let from = self.drag_from.take()?;
        let to = self.drag_over.take().unwrap_or(from);
        if from == to { None } else { Some((from, to)) }
    }

    /// Whether the selected piece is a pawn that reaches the end of the board on `target`.
    pub fn promotes(&self, target: Square) -> bool {
        self.selected_square.is_some_and(|from| {
            matches!(self.board.piece_on(from), Some((Piece::Pawn, _)))
                && matches!(target.rank(), 0 | 7)
        })
    }

    /// Tries to make a move from the selected square to `target`. A pawn at the end of the board
    /// becomes `promotion`.
    pub fn try_move(&mut self, target: Square, promotion: Piece) -> Option<types::Move> {
        let from = self.selected_square?;
        let legal = self.board.generate_legal_moves();
        let mv = legal.iter().copied().find(|mv| {
            (mv.from, mv.to) == (from, target)
                && mv.dropped().is_none()
                && mv.promotion.is_none_or(|piece| piece == promotion)
        })?;
        self.play(mv);
        Some(mv)
    }

    pub fn play(&mut self, mv: types::Move) {
        self.last_move_squares = crate::app_core::motion::touched(mv);
        self.board.make_move(mv);
        self.deselect();

        if self.board.is_game_over() {
            self.game_over = true;
        }
    }

    /// Begin a right-drag annotation arrow on `from`.
    pub fn begin_arrow(&mut self, from: Square) {
        self.arrow_start = Some(from);
    }

    /// Takes the arrows and marks off the board that a person has drawn.
    pub fn clear_drawings(&mut self) {
        self.arrows.clear();
        self.marks.clear();
        self.arrow_start = None;
    }

    /// Finishes a drawing: an arrow, or the mark of a square when the pointer stayed on it. The
    /// same one again takes it away, and in another colour it changes.
    pub fn finish_arrow(&mut self, to: Square, color: ArrowColor) {
        let Some(from) = self.arrow_start.take() else {
            return;
        };
        if from == to {
            let color = color.to_mark();
            let had = self.marks.contains(&(from, color));
            self.marks.retain(|(square, _)| *square != from);
            if !had {
                self.marks.push((from, color));
            }
            return;
        }
        let arrow = user_arrow(from, to, color);
        let same = |other: &BoardArrow| {
            other.from == from && other.to == to && other.role == ArrowRole::User
        };
        let had = self
            .arrows
            .iter()
            .any(|other| same(other) && other.color == arrow.color);
        self.arrows.retain(|other| !same(other));
        if !had {
            self.arrows.push(arrow);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> GameState {
        types::init();
        GameState::new(Board::new())
    }

    #[test]
    fn test_initial_state() {
        let gs = setup();
        assert!(gs.selected_square.is_none());
        assert!(gs.legal_highlights.is_empty());
        assert!(gs.last_move_squares.is_empty());
        assert!(!gs.flipped);
        assert!(!gs.game_over);
    }

    #[test]
    fn test_select_square_shows_legal_moves() {
        let mut gs = setup();
        let e2 = Square::from_index(12);
        gs.select_square(e2, Color::White);
        assert_eq!(gs.selected_square, Some(e2));
        assert_eq!(gs.legal_highlights.len(), 2);
    }

    #[test]
    fn test_try_move_legal() {
        let mut gs = setup();
        let e2 = Square::from_index(12);
        let e4 = Square::from_index(28);
        gs.select_square(e2, Color::White);
        let result = gs.try_move(e4, Piece::Queen);
        assert!(result.is_some());
        assert_eq!(gs.board.side_to_move, types::Color::Black);
        assert_eq!(gs.last_move_squares, vec![e2, e4]);
    }

    #[test]
    fn test_arrows_toggle() {
        let mut gs = setup();
        let e2 = Square::from_index(12);
        let e4 = Square::from_index(28);
        gs.begin_arrow(e2);
        gs.finish_arrow(e4, ArrowColor::Orange);
        assert_eq!(gs.arrows.len(), 1);
        gs.begin_arrow(e2);
        gs.finish_arrow(e4, ArrowColor::Orange);
        assert!(gs.arrows.is_empty());
    }

    #[test]
    fn a_square_is_marked_and_all_drawings_go_together() {
        let mut gs = setup();
        gs.begin_arrow(Square::A1);
        gs.finish_arrow(Square::A3, ArrowColor::Green);
        // Another colour replaces the arrow.
        gs.begin_arrow(Square::A1);
        gs.finish_arrow(Square::A3, ArrowColor::Blue);
        assert_eq!(gs.arrows.len(), 1);
        assert_eq!(gs.arrows[0].color, MarkColor::Blue);
        for marks in [1, 0, 1] {
            gs.begin_arrow(Square::E4);
            gs.finish_arrow(Square::E4, ArrowColor::Red);
            assert_eq!(gs.marks.len(), marks);
        }
        gs.clear_drawings();
        assert!(gs.arrows.is_empty() && gs.marks.is_empty());
    }

    #[test]
    fn a_piece_is_carried_or_sent_by_two_clicks() {
        let mut gs = setup();
        gs.press(Square::E2, Color::White);
        assert_eq!(
            gs.release(Square::E4),
            Release::Go {
                from: Square::E2,
                dropped: true
            }
        );
        let mut gs = setup();
        gs.press(Square::E2, Color::White);
        assert_eq!(gs.release(Square::E2), Release::Nothing);
        assert_eq!(gs.selected_square, Some(Square::E2));
        gs.press(Square::E4, Color::White);
        assert_eq!(
            gs.release(Square::E4),
            Release::Go {
                from: Square::E2,
                dropped: false
            }
        );
        // A piece that cannot go there stays chosen, and a second click gives it up.
        assert_eq!(gs.release(Square::H8), Release::Nothing);
        assert_eq!(gs.selected_square, Some(Square::E2));
        gs.press(Square::E2, Color::White);
        gs.release(Square::E2);
        assert_eq!(gs.selected_square, None);
        gs.press(Square::E7, Color::White);
        assert_eq!(gs.selected_square, None);
    }

    #[test]
    fn a_piece_in_hand_can_be_dropped_where_the_rules_allow_it() {
        types::init();
        let fen = "crazyhouse 4k3/8/8/8/8/8/8/4K3[PN] w - - 0 1";
        let mut game = GameState::new(Board::from_fen(fen).expect("a position"));
        game.take_from_hand(Piece::Queen);
        assert_eq!(game.dropping, None, "there is none");
        game.take_from_hand(Piece::Pawn);
        assert_eq!(game.dropping, Some(Piece::Pawn));
        assert!(
            !game.legal_highlights.contains(&Square::A1),
            "no pawn on the edge"
        );
        assert_eq!(game.release(Square::A1), Release::Nothing);
        assert_eq!(game.release(Square::A4), Release::Drop(Piece::Pawn));
        let mv = game.try_drop(Square::A4).expect("a drop");
        assert_eq!(mv.to_uci(), "P@a4");
        assert_eq!(game.dropping, None);
        assert_eq!(game.last_move_squares, [Square::A4]);
        assert_eq!(game.board.in_hand(Color::White, Piece::Pawn), 0);
        // The pawn itself moves as any other, and the drops do not count as its moves.
        game.board.make_null_move();
        game.select_square(Square::A4, Color::White);
        assert_eq!(game.legal_highlights, [Square::A5]);
    }

    #[test]
    fn a_pawn_of_antichess_can_become_a_king() {
        types::init();
        let usual = "4k3/P7/8/8/8/8/8/4K3 w - - 0 1";
        let game = |fen: &str| GameState::new(Board::from_fen(fen).expect("a position"));
        let all = [Piece::Queen, Piece::Knight, Piece::Rook, Piece::Bishop];
        assert_eq!(game(usual).promotions(Square::A7, Square::A8), all);
        let given = game("antichess 7k/P7/8/8/8/8/8/8 w - - 0 1");
        let offered = given.promotions(Square::A7, Square::A8);
        assert_eq!(offered[..4], all);
        assert_eq!(offered[4..], [Piece::King]);
    }

    #[test]
    fn a_pawn_becomes_the_piece_it_is_told_to() {
        types::init();
        let fen = "4k3/P7/8/8/8/8/8/4K3 w - - 0 1";
        for piece in [Piece::Queen, Piece::Knight, Piece::Rook, Piece::Bishop] {
            let mut gs = GameState::new(Board::from_fen(fen).expect("a position"));
            gs.press(Square::A7, Color::White);
            assert_eq!(gs.legal_highlights, [Square::A8]);
            assert!(gs.promotes(Square::A8));
            let mv = gs.try_move(Square::A8, piece).expect("a move");
            assert_eq!(mv.promotion, Some(piece));
        }
    }

    #[test]
    fn refresh_overlays_adds_last_move_and_ponder() {
        let mut gs = setup();
        gs.last_move_squares = vec![Square::from_index(12), Square::from_index(28)];
        gs.refresh_move_overlays(Some((Square::from_index(52), Square::from_index(36))), &[]);
        assert_eq!(gs.overlay_arrows.len(), 2);
        assert_eq!(gs.overlay_arrows[0].role, ArrowRole::LastMove);
        assert_eq!(gs.overlay_arrows[1].role, ArrowRole::Ponder);
        assert!((gs.overlay_arrows[1].resolved_opacity() - 0.35).abs() < f32::EPSILON);
    }

    #[test]
    fn test_display_to_square_matches_board_layout() {
        assert_eq!(display_to_square(0, 0, false).index(), 56);
        assert_eq!(display_to_square(7, 7, false).index(), 7);
        assert_eq!(display_to_square(0, 0, true).index(), 7);
        assert_eq!(display_to_square(7, 7, true).index(), 56);
    }

    /// The board after 1. e4, with these premoves of White waiting.
    fn waiting(premoves: &[(Square, Square)]) -> GameState {
        let mut gs = setup();
        gs.press(Square::E2, Color::White);
        gs.try_move(Square::E4, Piece::Queen).expect("legal");
        for &(from, to) in premoves {
            gs.press(from, Color::White);
            assert!(
                matches!(gs.release(to), Release::Go { .. }),
                "{from:?}{to:?}"
            );
            assert!(gs.queue_premove(to, Color::White, true));
        }
        gs
    }

    fn answer(gs: &mut GameState, uci: &str) {
        let moves = gs.board.generate_legal_moves();
        let mv = moves.iter().copied().find(|mv| mv.to_uci() == uci);
        gs.board.make_move(mv.expect("legal"));
    }

    #[test]
    fn premoves_are_played_in_their_order() {
        let mut gs = waiting(&[
            (Square::G1, Square::F3),
            (Square::F3, Square::E5),
            (Square::F1, Square::C4),
        ]);
        assert_eq!(
            gs.shown_piece(Square::E5),
            Some((Piece::Knight, Color::White))
        );
        for (reply, expected) in [("e7e5", "g1f3"), ("b8c6", "f3e5"), ("c6e5", "f1c4")] {
            answer(&mut gs, reply);
            let mv = gs.next_premove().expect("it can be played");
            assert_eq!(mv.to_uci(), expected);
            gs.play(mv);
        }
        assert!(gs.premove_queue.is_empty());
        assert_eq!(gs.next_premove(), None);
    }

    #[test]
    fn a_premove_that_became_impossible_ends_the_queue() {
        let mut gs = waiting(&[(Square::E4, Square::D5), (Square::G1, Square::F3)]);
        answer(&mut gs, "e7e5");
        assert_eq!(gs.next_premove(), None);
        assert!(gs.premove_queue.is_empty());
        assert_eq!(gs.shown_piece(Square::E4), gs.board.piece_on(Square::E4));
    }

    #[test]
    fn without_a_queue_the_last_premove_counts() {
        let mut gs = waiting(&[(Square::G1, Square::F3)]);
        gs.press(Square::B1, Color::White);
        // The knight on f3 is part of the premove that goes.
        assert!(gs.queue_premove(Square::C3, Color::White, false));
        assert_eq!(gs.premove_queue.len(), 1);
        assert_eq!(gs.premove_queue[0].to, Square::C3);
    }

    #[test]
    fn a_piece_in_hand_stays_there_when_the_opponent_moves() {
        let mut gs = waiting(&[]);
        gs.press(Square::E4, Color::White);
        assert!(gs.legal_highlights.contains(&Square::D5));
        answer(&mut gs, "d7d5");
        gs.keep_selection(Color::White);
        assert_eq!(gs.drag_from, Some(Square::E4));
        assert!(gs.legal_highlights.contains(&Square::D5));
        assert!(!gs.legal_highlights.contains(&Square::F5));
    }
}
