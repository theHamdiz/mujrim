//! The whole state of a game on Lichess, in the notation of the app.

use std::time::{Duration, Instant};

use serde::Deserialize;
use types::{Board, Color, Move, Square};

use crate::names;
use crate::{Error, Pace, Player, Room, Ruleset, Speed, Status, Turn};

/// A line of the stream of a game.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum GameLine {
    GameFull(Box<Full>),
    GameState(State),
    ChatLine(ChatLine),
    OpponentGone(Away),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Full {
    id: String,
    #[serde(default, rename = "variant", deserialize_with = "names::ruleset")]
    ruleset: Option<Ruleset>,
    #[serde(default)]
    clock: Option<FullClock>,
    #[serde(default)]
    days_per_turn: Option<u32>,
    #[serde(default, deserialize_with = "names::known")]
    speed: Option<Speed>,
    #[serde(default)]
    rated: bool,
    #[serde(default)]
    white: Player,
    #[serde(default)]
    black: Player,
    #[serde(default)]
    initial_fen: Option<String>,
    state: State,
}

/// In milliseconds.
#[derive(Debug, Deserialize)]
struct FullClock {
    initial: u64,
    increment: u64,
}

#[derive(Debug, Deserialize)]
pub struct State {
    moves: String,
    #[serde(default)]
    wtime: u64,
    #[serde(default)]
    btime: u64,
    #[serde(default)]
    winc: u64,
    #[serde(default)]
    binc: u64,
    #[serde(default, deserialize_with = "names::known")]
    status: Option<Status>,
    #[serde(default, deserialize_with = "names::color")]
    winner: Option<Color>,
    #[serde(default)]
    wdraw: bool,
    #[serde(default)]
    bdraw: bool,
    #[serde(default)]
    wtakeback: bool,
    #[serde(default)]
    btakeback: bool,
    #[serde(default)]
    expiration: Option<Expiration>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expiration {
    idle_millis: u64,
    millis_to_move: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Away {
    gone: bool,
    #[serde(default)]
    claim_win_in_seconds: Option<u64>,
}

/// A message in a game.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ChatLine {
    pub room: Room,
    /// Messages of Lichess itself come from `lichess`.
    pub username: String,
    pub text: String,
}

/// Both clocks at the moment they arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub white: Duration,
    pub black: Duration,
    pub white_increment: Duration,
    pub black_increment: Duration,
    pub seen: Instant,
    /// Whose clock runs. None does before both sides have moved.
    pub running: Option<Color>,
}

impl Clock {
    /// What is left for a side at a moment.
    pub fn left(&self, color: Color, at: Instant) -> Duration {
        let left = match color {
            Color::White => self.white,
            Color::Black => self.black,
        };
        if self.running == Some(color) {
            left.saturating_sub(at.saturating_duration_since(self.seen))
        } else {
            left
        }
    }

    /// The same clocks as they stand at a later moment.
    pub fn at(&self, at: Instant) -> Self {
        Self {
            white: self.left(Color::White, at),
            black: self.left(Color::Black, at),
            seen: at,
            ..*self
        }
    }
}

/// The opponent has left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gone {
    /// From when on the win can be claimed.
    pub claim_at: Option<Instant>,
}

#[derive(Clone)]
pub struct Game {
    pub id: String,
    pub ruleset: Ruleset,
    pub rated: bool,
    pub speed: Option<Speed>,
    pub pace: Pace,
    pub white: Player,
    pub black: Player,
    /// The side of this account.
    pub me: Option<Color>,
    /// The position at the start, with the name of a variant in front.
    pub start: String,
    /// The moves from there as [`Board`] writes them.
    pub moves: Vec<String>,
    /// There is none in correspondence games.
    pub clock: Option<Clock>,
    pub status: Status,
    pub winner: Option<Color>,
    /// Who offers a draw.
    pub draw_offer: Option<Color>,
    /// Who wants to take a move back.
    pub takeback_offer: Option<Color>,
    /// When the game ends by itself because nobody makes the first move.
    pub ends_unplayed: Option<Instant>,
    pub gone: Option<Gone>,
    first: Board,
    board: Board,
    /// The moves as Lichess wrote them.
    heard: Vec<String>,
}

impl std::fmt::Debug for Game {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Game")
            .field("id", &self.id)
            .field("start", &self.start)
            .field("moves", &self.moves)
            .field("status", &self.status)
            .field("winner", &self.winner)
            .finish_non_exhaustive()
    }
}

impl Game {
    /// Reads the first line of a stream. `me` is the id of the account.
    pub(crate) fn read(full: Full, me: &str) -> Result<Self, Error> {
        let ruleset = full.ruleset.ok_or_else(|| {
            Error::Refused("The app does not know the rules of this game.".to_owned())
        })?;
        let variant = ruleset.variant();
        let first = match full.initial_fen.as_deref() {
            None | Some("startpos") => Board::start(variant),
            Some(fen) => Board::of_variant(variant, fen).map_err(|_| Error::Unreadable)?,
        };
        let me = if full.white.is(me) {
            Some(Color::White)
        } else {
            full.black.is(me).then_some(Color::Black)
        };
        let pace = match (&full.clock, full.days_per_turn) {
            (Some(clock), _) => Pace::Clock {
                limit: u32::try_from(clock.initial / 1000).unwrap_or(u32::MAX),
                increment: u32::try_from(clock.increment / 1000).unwrap_or(u32::MAX),
            },
            (None, Some(days)) => Pace::Days { days },
            (None, None) => Pace::Unlimited,
        };
        let mut game = Self {
            id: full.id,
            ruleset,
            rated: full.rated,
            speed: full.speed,
            pace,
            white: full.white,
            black: full.black,
            me,
            start: first.to_fen(),
            moves: Vec::new(),
            clock: None,
            status: Status::Created,
            winner: None,
            draw_offer: None,
            takeback_offer: None,
            ends_unplayed: None,
            gone: None,
            board: first.clone(),
            first,
            heard: Vec::new(),
        };
        game.update(&full.state)?;
        Ok(game)
    }

    pub(crate) fn update(&mut self, state: &State) -> Result<(), Error> {
        let now = Instant::now();
        self.follow(&state.moves)?;
        // A word that is new to this program can only be another way to end.
        self.status = state.status.unwrap_or(Status::UnknownFinish);
        self.winner = state.winner;
        let who = |white, black| match (white, black) {
            (true, _) => Some(Color::White),
            (_, true) => Some(Color::Black),
            _ => None,
        };
        self.draw_offer = who(state.wdraw, state.bdraw);
        self.takeback_offer = who(state.wtakeback, state.btakeback);
        let time = Duration::from_millis;
        self.clock = matches!(self.pace, Pace::Clock { .. }).then(|| Clock {
            white: time(state.wtime),
            black: time(state.btime),
            white_increment: time(state.winc),
            black_increment: time(state.binc),
            seen: now,
            running: (self.moves.len() >= 2 && !self.is_over()).then(|| self.to_move()),
        });
        self.ends_unplayed = state
            .expiration
            .as_ref()
            .map(|end| now + time(end.millis_to_move.saturating_sub(end.idle_millis)));
        Ok(())
    }

    pub(crate) fn tell_gone(&mut self, away: &Away) {
        self.gone = away.gone.then(|| Gone {
            claim_at: away
                .claim_win_in_seconds
                .and_then(|seconds| Instant::now().checked_add(Duration::from_secs(seconds))),
        });
    }

    /// Plays what is new, or all of it again after a move was taken back.
    fn follow(&mut self, moves: &str) -> Result<(), Error> {
        let moves: Vec<&str> = moves.split_whitespace().collect();
        let goes_on = moves.len() >= self.heard.len()
            && self.heard.iter().zip(&moves).all(|(old, new)| old == new);
        if !goes_on {
            self.board = self.first.clone();
            self.moves.clear();
            self.heard.clear();
        }
        for &text in &moves[self.heard.len()..] {
            let mv = find(&mut self.board, text).ok_or(Error::Unreadable)?;
            self.moves.push(mv.to_uci());
            self.heard.push(text.to_owned());
            self.board.make_move(mv);
        }
        Ok(())
    }

    /// The position now.
    pub const fn board(&self) -> &Board {
        &self.board
    }

    pub fn to_move(&self) -> Color {
        self.board.side_to_move
    }

    pub const fn is_over(&self) -> bool {
        self.status.is_over()
    }

    pub fn is_my_turn(&self) -> bool {
        !self.is_over() && self.me == Some(self.to_move())
    }

    pub const fn player(&self, color: Color) -> &Player {
        match color {
            Color::White => &self.white,
            Color::Black => &self.black,
        }
    }

    pub fn opponent(&self) -> Option<&Player> {
        self.me.map(|me| self.player(me.opponent()))
    }

    /// Whether the other side offers a draw.
    pub fn is_offered_draw(&self) -> bool {
        self.draw_offer.is_some() && self.draw_offer != self.me
    }

    /// Whether leaving now does not count as a loss.
    pub const fn can_abort(&self) -> bool {
        !self.is_over() && self.moves.len() < 2
    }

    /// A move of the app as Lichess wants it. Nothing for one that is not legal.
    pub fn for_lichess(&self, uci: &str) -> Option<String> {
        let mut board = self.board.clone();
        let mv = find(&mut board, uci)?;
        if mv.is_castling() && self.ruleset == Ruleset::Chess960 {
            // There it is always the king that takes its rook.
            return Some(format!("{}{}", mv.from, rook_of(&board, mv)?));
        }
        Some(mv.to_uci())
    }

    /// What whoever finds the next move has to know.
    pub fn turn(&self) -> Turn {
        Turn {
            start: self.start.clone(),
            moves: self.moves.clone(),
            side: self.to_move(),
            clock: self.clock.map(|clock| clock.at(Instant::now())),
            draw_offered: self.is_offered_draw(),
        }
    }
}

/// The legal move behind a text. Castling may be written as two steps of the king or as the king
/// that takes its rook.
fn find(board: &mut Board, text: &str) -> Option<Move> {
    let moves = board.generate_legal_moves();
    if let Some(mv) = moves.iter().find(|mv| mv.to_uci() == text) {
        return Some(*mv);
    }
    let wanted = Move::from_uci(text).filter(|mv| mv.promotion.is_none())?;
    moves.iter().copied().find(|&mv| {
        mv.is_castling()
            && mv.from == wanted.from
            && (wanted.to == landing(mv) || Some(wanted.to) == rook_of(board, mv))
    })
}

fn is_short(mv: Move) -> bool {
    mv.flag == types::chess_move::MoveFlag::KingCastle
}

fn landing(mv: Move) -> Square {
    Square::from_file_rank(if is_short(mv) { 6 } else { 2 }, mv.from.rank())
}

/// Where the rook of a castling move stands: the outermost one on its side.
fn rook_of(board: &Board, mv: Move) -> Option<Square> {
    let (rank, king) = (mv.from.rank(), mv.from.file());
    let rook = Some((types::Piece::Rook, board.side_to_move));
    let square = |file| Square::from_file_rank(file, rank);
    let stands = |file: &u8| board.piece_on(square(*file)) == rook;
    if is_short(mv) {
        (king + 1..8).rev().find(stands).map(square)
    } else {
        (0..king).find(stands).map(square)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn full(ruleset: &str, fen: &str, moves: &str) -> String {
        format!(
            r#"{{"type":"gameFull","id":"abcdefgh","variant":{{"key":"{ruleset}","name":"x"}},"clock":{{"initial":180000,"increment":2000}},"speed":"blitz","perf":{{"name":"Blitz"}},"rated":true,"createdAt":1,"white":{{"id":"ada","name":"Ada","title":"BOT","rating":2000}},"black":{{"id":"bob","name":"Bob","title":null,"rating":1500,"provisional":true}},"initialFen":"{fen}","state":{}}}"#,
            state(moves, "started")
        )
    }

    pub fn state(moves: &str, status: &str) -> String {
        format!(
            r#"{{"type":"gameState","moves":"{moves}","wtime":170000,"btime":160000,"winc":2000,"binc":2000,"status":"{status}"}}"#
        )
    }

    fn game(ruleset: &str, fen: &str, moves: &str) -> Game {
        let GameLine::GameFull(full) = serde_json::from_str(&full(ruleset, fen, moves)).unwrap()
        else {
            panic!("another line");
        };
        Game::read(*full, "ada").unwrap()
    }

    fn told(game: &mut Game, text: &str) {
        let GameLine::GameState(state) = serde_json::from_str(text).unwrap() else {
            panic!("another line");
        };
        game.update(&state).unwrap();
    }

    const ITALIAN: &str = "e2e4 e7e5 g1f3 g8f6 f1c4 f8c5";

    #[test]
    fn castling_is_understood_in_both_ways() {
        for castle in ["e1g1", "e1h1"] {
            let game = game("standard", "startpos", &format!("{ITALIAN} {castle}"));
            assert_eq!(game.moves.last().unwrap(), "e1g1");
            assert!(game.board().to_fen().contains("RNBQ1RK1 b"));
        }
        let game = game("standard", "startpos", ITALIAN);
        for castle in ["e1g1", "e1h1"] {
            assert_eq!(game.for_lichess(castle).as_deref(), Some("e1g1"));
        }
        assert_eq!(game.for_lichess("e1c1"), None);
        assert_eq!(game.for_lichess("nonsense"), None);
    }

    #[test]
    fn chess960_has_the_king_take_its_rook() {
        // The king on f1 and its rooks on b1 and g1.
        let fen = "1r3kr1/pppppppp/8/8/8/8/PPPPPPPP/1R3KR1 w KQkq - 0 1";
        let castled = game("chess960", fen, "f1g1");
        assert!(
            castled.board().to_fen().contains("/1R3RK1 b"),
            "{}",
            castled.board().to_fen()
        );
        assert_eq!(castled.moves, ["f1g1"]);
        let before = game("chess960", fen, "");
        assert_eq!(before.for_lichess("f1b1").as_deref(), Some("f1b1"));
        // What the app writes is understood by its own boards.
        let mut board = Board::from_fen(&before.start).unwrap();
        assert!(find(&mut board, "f1g1").is_some_and(Move::is_castling));

        // The position of chess, where the app writes two steps.
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let usual = game("chess960", fen, &format!("{ITALIAN} e1h1"));
        assert!(usual.board().to_fen().contains("RNBQ1RK1 b"));
        let before = game("chess960", fen, ITALIAN);
        assert_eq!(before.for_lichess("e1g1").as_deref(), Some("e1h1"));
    }

    #[test]
    fn variants_get_their_names_and_notation() {
        let house = game(
            "crazyhouse",
            "startpos",
            "e2e4 d7d5 e4d5 d8d5 b1c3 d5d6 P@d5",
        );
        assert!(house.start.starts_with("crazyhouse rnbqkbnr/"));
        assert_eq!(house.moves.last().unwrap(), "P@d5");
        let atomic = game("atomic", "startpos", "e2e3 e7e6 g1f3 g8f6 f1e2 f8e7 e1h1");
        assert_eq!(atomic.moves.last().unwrap(), "e1g1");
        let checks = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 3+3 0 1";
        let checks = game("threeCheck", checks, "e2e4");
        assert!(checks.start.starts_with("3check "));
        for &ruleset in Ruleset::ALL {
            let game = game(ruleset.name(), "startpos", "");
            let again = Board::from_fen(&game.start).unwrap();
            assert_eq!(again.variant(), ruleset.variant());
        }
    }

    #[test]
    fn a_game_is_followed_to_its_end() {
        let mut game = game("standard", "startpos", "e2e4");
        assert_eq!(game.me, Some(Color::White));
        assert!(!game.is_my_turn() && game.can_abort());
        assert_eq!(game.clock.unwrap().running, None);
        assert_eq!(game.opponent().unwrap().name, "Bob");

        told(&mut game, &state("e2e4 e7e5", "started"));
        assert!(game.is_my_turn() && !game.can_abort());
        let clock = game.clock.unwrap();
        assert_eq!(clock.running, Some(Color::White));
        let later = clock.at(clock.seen + Duration::from_secs(30));
        assert_eq!(later.white, Duration::from_secs(140));
        assert_eq!(later.black, Duration::from_secs(160));
        let long_after = clock.seen + Duration::from_secs(300);
        assert_eq!(clock.left(Color::White, long_after), Duration::ZERO);

        // A move was taken back and another one made.
        told(&mut game, &state("e2e4 c7c5", "started"));
        assert_eq!(game.moves, ["e2e4", "c7c5"]);

        let offer = state("e2e4 c7c5", "started").replace("\"winc\"", "\"bdraw\":true,\"winc\"");
        told(&mut game, &offer);
        assert!(game.is_offered_draw() && game.turn().draw_offered);

        told(&mut game, &state("e2e4 c7c5", "somethingNew"));
        assert!(game.is_over() && !game.is_my_turn());
        assert_eq!(game.status, Status::UnknownFinish);
        assert_eq!(game.clock.unwrap().running, None);
    }

    #[test]
    fn moves_that_do_not_fit_are_refused() {
        let mut game = game("standard", "startpos", "e2e4");
        let GameLine::GameState(wrong) =
            serde_json::from_str(&state("e2e4 e2e4", "started")).unwrap()
        else {
            panic!("another line");
        };
        assert_eq!(game.update(&wrong), Err(Error::Unreadable));
    }
}
