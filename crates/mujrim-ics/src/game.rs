//! A game as it goes on. The server sends positions, and the moves are what leads from one to
//! the next.

use std::time::{Duration, Instant};

use types::chess_move::MoveFlag;
use types::{Board, Color, Move, Variant};

use crate::line::{Diagram, Info};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub name: String,
    pub rating: Option<u32>,
}

/// Both clocks at the moment they arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub left: [Duration; 2],
    pub seen: Instant,
    pub running: Option<Color>,
}

impl Clock {
    /// What is left for a side at a moment.
    pub fn left(&self, side: Color, at: Instant) -> Duration {
        let left = self.left[usize::from(side == Color::Black)];
        if self.running == Some(side) {
            left.saturating_sub(at.saturating_duration_since(self.seen))
        } else {
            left
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    /// As the server says it, such as `Bob resigns`.
    pub words: String,
    /// As it stands in a PGN file.
    pub result: String,
}

#[derive(Clone)]
pub struct Game {
    pub number: u32,
    pub white: Player,
    pub black: Player,
    /// The own side. Without one the game is watched.
    pub me: Option<Color>,
    /// What the server calls the kind of game, such as `blitz`.
    pub kind: String,
    pub rated: bool,
    pub minutes: u32,
    pub increment: u32,
    /// The first position that is known, with the name of a variant in front.
    pub start: String,
    /// The moves from there as [`Board`] writes them.
    pub moves: Vec<String>,
    /// There is none in games without one.
    pub clock: Option<Clock>,
    pub end: Option<End>,
    first: Board,
    board: Board,
}

impl std::fmt::Debug for Game {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Game")
            .field("number", &self.number)
            .field("start", &self.start)
            .field("moves", &self.moves)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

/// The rules behind the name of a kind of game, if the app knows them.
pub fn variant(kind: &str) -> Variant {
    match kind {
        "crazyhouse" => Variant::Crazyhouse,
        "suicide" => Variant::Antichess,
        "atomic" => Variant::Atomic,
        _ => Variant::Standard,
    }
}

impl Game {
    /// Begins with the first position that arrives.
    pub(crate) fn begin(diagram: &Diagram, info: Option<&Info>) -> Option<Self> {
        let kind = info.map_or_else(String::new, |info| info.kind.clone());
        let board = Board::of_variant(variant(&kind), &diagram.fen()).ok()?;
        let [white, black] = [0, 1].map(|side| Player {
            name: diagram.names[side].clone(),
            rating: info.and_then(|info| info.ratings[side]),
        });
        let mut game = Self {
            number: diagram.game,
            white,
            black,
            me: match (diagram.relation, diagram.white_moves) {
                (1, true) | (-1, false) => Some(Color::White),
                (1, false) | (-1, true) => Some(Color::Black),
                _ => None,
            },
            kind,
            rated: info.is_some_and(|info| info.rated),
            minutes: diagram.minutes,
            increment: diagram.increment,
            start: board.to_fen(),
            moves: Vec::new(),
            clock: None,
            end: None,
            first: board.clone(),
            board,
        };
        game.set_clock(diagram);
        Some(game)
    }

    fn set_clock(&mut self, diagram: &Diagram) {
        let timed = self.minutes > 0 || self.increment > 0;
        self.clock = timed.then(|| Clock {
            left: diagram.left,
            seen: Instant::now(),
            running: diagram.clock_runs.then_some(if diagram.white_moves {
                Color::White
            } else {
                Color::Black
            }),
        });
    }

    /// Brings the game to a position that the server has sent.
    pub(crate) fn follow(&mut self, diagram: &Diagram) {
        self.set_clock(diagram);
        if shows(&self.board, diagram) {
            return;
        }
        if let Some(mv) = step(&mut self.board, diagram) {
            self.moves.push(mv.to_uci());
            self.board.make_move(mv);
            return;
        }
        // Moves were taken back, or some are missing.
        let mut board = self.first.clone();
        for ply in 0..self.moves.len() {
            if shows(&board, diagram) && number(&board) == diagram.number {
                self.moves.truncate(ply);
                self.board = board;
                return;
            }
            let Some(mv) = find(&mut board, &self.moves[ply]) else {
                break;
            };
            board.make_move(mv);
        }
        if let Ok(board) = Board::of_variant(self.board.variant(), &diagram.fen()) {
            self.start = board.to_fen();
            self.first = board.clone();
            self.board = board;
            self.moves.clear();
        }
    }

    /// Takes over what both sides have in hand, which a game that is joined late does not know.
    pub(crate) fn hold(&mut self, hands: &[String; 2]) {
        if self.board.variant() != Variant::Crazyhouse || !self.moves.is_empty() {
            return;
        }
        let fen = self.board.to_fen();
        let Some((_, fen)) = fen.split_once(' ') else {
            return;
        };
        let (pieces, rest) = fen.split_once(' ').unwrap_or((fen, ""));
        let pieces = pieces.split('[').next().unwrap_or(pieces);
        let black = hands[1].to_lowercase();
        let fen = format!("{pieces}[{}{black}] {rest}", hands[0]);
        if let Ok(board) = Board::of_variant(Variant::Crazyhouse, &fen) {
            self.start = board.to_fen();
            self.first = board.clone();
            self.board = board;
        }
    }

    /// Ends the game.
    pub(crate) fn finish(&mut self, words: String, result: String) {
        if let Some(clock) = &mut self.clock {
            let now = Instant::now();
            clock.left = [Color::White, Color::Black].map(|side| clock.left(side, now));
            clock.running = None;
        }
        self.end = Some(End { words, result });
    }

    /// The position now.
    pub const fn board(&self) -> &Board {
        &self.board
    }

    pub const fn is_over(&self) -> bool {
        self.end.is_some()
    }

    pub fn is_my_turn(&self) -> bool {
        !self.is_over() && self.me == Some(self.board.side_to_move)
    }

    /// A move of the app as the server wants it. Nothing for one that is not legal.
    pub fn for_server(&self, uci: &str) -> Option<String> {
        let mut board = self.board.clone();
        let mv = find(&mut board, uci)?;
        Some(match mv.flag {
            MoveFlag::KingCastle => "o-o".to_owned(),
            MoveFlag::QueenCastle => "o-o-o".to_owned(),
            _ => match (mv.dropped(), mv.promotion) {
                (Some(_), _) => mv.to_uci(),
                (_, Some(piece)) => format!("{}{}={}", mv.from, mv.to, piece.to_char()),
                _ => format!("{}{}", mv.from, mv.to),
            },
        })
    }
}

fn find(board: &mut Board, uci: &str) -> Option<Move> {
    let moves = board.generate_legal_moves();
    moves.iter().copied().find(|mv| mv.to_uci() == uci)
}

/// The number of the next move, as in a FEN.
fn number(board: &Board) -> u32 {
    let fen = board.to_fen();
    let number = fen.rsplit(' ').next().and_then(|last| last.parse().ok());
    number.unwrap_or(1)
}

/// Whether the pieces stand as in the diagram. Pieces in hand are not in it.
fn shows(board: &Board, diagram: &Diagram) -> bool {
    if (board.side_to_move == Color::White) != diagram.white_moves {
        return false;
    }
    let fen = board.to_fen();
    let fields = fen.split(' ').find(|field| field.contains('/'));
    let pieces = fields.and_then(|field| field.split('[').next());
    // A piece that was a pawn is marked in Crazyhouse.
    pieces.is_some_and(|pieces| {
        let pieces = pieces.chars().filter(|&letter| letter != '~');
        pieces.eq(diagram.placement.chars())
    })
}

/// The move that leads to the diagram.
fn step(board: &mut Board, diagram: &Diagram) -> Option<Move> {
    let moves = board.generate_legal_moves();
    moves.iter().copied().find(|&mv| {
        let mut next = board.clone();
        next.make_move(mv);
        shows(&next, diagram)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::line::Line;
    use crate::server::diagram as line;

    pub fn diagram(board: &Board, relation: i32) -> Diagram {
        match Line::read(&line(board, 7, relation)) {
            Line::Diagram(diagram) => *diagram,
            other => panic!("{other:?}"),
        }
    }

    fn info(kind: &str) -> Info {
        Info {
            game: 7,
            kind: kind.to_owned(),
            rated: true,
            ratings: [Some(1800), None],
        }
    }

    #[test]
    fn random_games_of_every_kind_are_followed_move_by_move() {
        let mut state = 5_u64;
        for kind in ["blitz", "crazyhouse", "suicide", "atomic", "wild/fr"] {
            for number in 0..12 {
                let mut board = if kind == "wild/fr" {
                    Board::from_fen(&types::chess960_start(number * 80)).unwrap()
                } else {
                    Board::start(variant(kind))
                };
                let mut game = Game::begin(&diagram(&board, 1), Some(&info(kind))).unwrap();
                assert_eq!(game.start, board.to_fen());
                let mut played = Vec::new();
                for _ in 0..80 {
                    let moves = board.generate_legal_moves();
                    if moves.is_empty() {
                        break;
                    }
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    let mv = moves[(state >> 33) as usize % moves.len()];
                    assert!(game.for_server(&mv.to_uci()).is_some());
                    board.make_move(mv);
                    played.push(mv.to_uci());
                    game.follow(&diagram(&board, 0));
                }
                assert_eq!(game.moves, played, "{kind}");
                assert_eq!(game.board().to_fen(), board.to_fen());
            }
        }
    }

    #[test]
    fn a_game_that_is_joined_late_learns_what_is_in_hand() {
        let board = Board::start(Variant::Crazyhouse);
        let mut game = Game::begin(&diagram(&board, 0), Some(&info("crazyhouse"))).unwrap();
        game.hold(&["PN".to_owned(), "Q".to_owned()]);
        assert_eq!(game.board().in_hand(Color::White, types::Piece::Knight), 1);
        assert_eq!(game.board().in_hand(Color::Black, types::Piece::Queen), 1);
        assert!(game.start.starts_with("crazyhouse "), "{}", game.start);
    }

    fn playing(moves: &[&str]) -> Game {
        let mut board = Board::start(Variant::Standard);
        let mut game = Game::begin(&diagram(&board, 1), Some(&info("blitz"))).unwrap();
        for uci in moves {
            let mv = find(&mut board, uci).unwrap();
            board.make_move(mv);
            game.follow(&diagram(&board, -1));
        }
        game
    }

    #[test]
    fn moves_can_be_taken_back_and_missed() {
        let mut game = playing(&["e2e4", "e7e5", "g1f3"]);
        assert_eq!(game.me, Some(Color::White));
        let earlier = playing(&["e2e4"]);
        game.follow(&diagram(earlier.board(), -1));
        assert_eq!(game.moves, ["e2e4"]);
        // Two moves at once cannot be told apart, so the game begins anew from there.
        let later = playing(&["e2e4", "e7e5", "g1f3"]);
        game.follow(&diagram(later.board(), -1));
        assert!(game.moves.is_empty());
        assert_eq!(game.board().to_fen(), later.board().to_fen());
    }

    #[test]
    fn moves_are_written_as_the_server_reads_them() {
        let mut game = playing(&[]);
        let mut write = |fen: &str, uci: &str| {
            game.board = Board::of_variant(Variant::Standard, fen).unwrap();
            game.for_server(uci)
        };
        let castling = "r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1";
        assert_eq!(write(castling, "e1g1").unwrap(), "o-o");
        assert_eq!(write(castling, "e1c1").unwrap(), "o-o-o");
        assert_eq!(write(castling, "a1a8").unwrap(), "a1a8");
        assert_eq!(write(castling, "a1b3"), None);
        let pawn = "4k3/P7/8/8/8/8/8/4K3 w - - 0 1";
        assert_eq!(write(pawn, "a7a8n").unwrap(), "a7a8=N");
    }

    #[test]
    fn a_clock_runs_for_one_side_until_the_game_ends() {
        let mut game = playing(&["e2e4"]);
        let clock = game.clock.unwrap();
        let later = clock.seen + Duration::from_secs(10);
        assert_eq!(clock.left(Color::Black, later), Duration::from_secs(270));
        assert_eq!(clock.left(Color::White, later), Duration::from_secs(290));
        game.finish("Bob resigns".to_owned(), "1-0".to_owned());
        assert!(game.is_over() && !game.is_my_turn());
        assert_eq!(game.clock.unwrap().running, None);
    }
}
