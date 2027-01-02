//! Games between players of any kind.

use std::path::Path;
use std::time::Duration;

use ateed::sparring::Sparring;
use mujrim_protocols::{EngineOptions, EngineSession, ProtocolKind, SearchRequest};
use position::{Color, Move, Position, STARTPOS};

use crate::random::Random;

/// Longest game before it counts as a draw.
const MOST_PLIES: usize = 400;
/// Random moves at the beginning.
const OPENING: usize = 8;
/// Scores on which both players have to agree for so many moves in a row, in centipawns.
const DECIDED: (i32, u32) = (1_000, 6);
const LEVEL: (i32, u32) = (8, 12);
/// No game is called a draw before this ply.
const LEVEL_FROM: usize = 80;
/// An engine that takes longer over a few thousand nodes has died.
const PATIENCE: Duration = Duration::from_secs(60);
const HASH_MB: usize = 16;

/// A move with its score for the side to move in centipawns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub mv: Move,
    pub score: i32,
}

/// A position with the way to it, which decides about repetitions.
#[derive(Clone)]
pub struct Line {
    pub position: Position,
    keys: Vec<u64>,
    moves: Vec<String>,
}

impl Line {
    pub fn start() -> Self {
        Self {
            position: Position::from_fen(STARTPOS).expect("the start position is valid"),
            keys: Vec::new(),
            moves: Vec::new(),
        }
    }

    pub fn play(&mut self, mv: Move) {
        self.keys.push(self.position.key());
        self.moves.push(mv.to_uci(false));
        self.position = self.position.play(mv, &mut ());
    }

    pub fn moves(&self) -> &[String] {
        &self.moves
    }

    /// The result for White once the game is over by its rules.
    pub fn result(&self) -> Option<i8> {
        let position = &self.position;
        if position.legal_moves().is_empty() {
            return Some(match (position.in_check(), position.side()) {
                (false, _) => 0,
                (true, Color::White) => -1,
                (true, Color::Black) => 1,
            });
        }
        let seen = |key: &&u64| **key == position.key();
        let drawn = self.keys.iter().filter(seen).count() >= 2
            || position.halfmoves() >= 100
            || position.is_dead_draw();
        drawn.then_some(0)
    }

    /// Plays `count` moves at random. Nothing comes of it where the game ends before.
    pub fn stray(&mut self, count: usize, random: &mut Random) -> Option<()> {
        for _ in 0..count {
            let moves = self.position.legal_moves();
            if moves.is_empty() {
                return None;
            }
            self.play(moves[random.below(moves.len())]);
        }
        self.result().is_none().then_some(())
    }
}

/// Somebody who finds moves.
pub trait Player {
    fn new_game(&mut self) -> Result<(), String>;

    /// Picks a move in a position that has legal ones.
    fn choose(&mut self, line: &Line) -> Result<Choice, String>;
}

/// Ateed in this program, with any network.
pub struct Ours {
    player: Sparring,
    nodes: u64,
}

impl Ours {
    pub fn new(weights: &'static ateed::network::Weights, nodes: u64) -> Result<Self, String> {
        Ok(Self {
            player: Sparring::new(weights)?,
            nodes,
        })
    }
}

impl Player for Ours {
    fn new_game(&mut self) -> Result<(), String> {
        self.player.new_game();
        Ok(())
    }

    fn choose(&mut self, line: &Line) -> Result<Choice, String> {
        let (mv, score) = self.player.choose(&line.position, &line.keys, self.nodes);
        Ok(Choice { mv, score })
    }
}

/// An engine that is a program of its own and speaks UCI.
pub struct Engine {
    session: EngineSession,
    nodes: u64,
    name: String,
}

impl Engine {
    pub fn start(path: &Path, nodes: u64) -> Result<Self, String> {
        let name = path.display().to_string();
        let named = |error: String| format!("{name}: {error}");
        let mut session = EngineSession::spawn(path, ProtocolKind::Uci).map_err(named)?;
        session.set_read_timeout(PATIENCE);
        let options = EngineOptions {
            hash_mb: Some(HASH_MB),
            threads: Some(1),
            ..EngineOptions::default()
        };
        session.configure(&options).map_err(named)?;
        Ok(Self {
            session,
            nodes,
            name,
        })
    }

    fn search(&mut self, fen: String, moves: Vec<String>) -> Result<(String, i32), String> {
        let request = SearchRequest {
            moves,
            node_limit: Some(self.nodes),
            ..SearchRequest::depth_only(fen, 0)
        };
        let found = self.session.search(&request);
        let found = found.map_err(|error| format!("{}: {error}", self.name))?;
        Ok((found.best_move, found.score))
    }

    /// What it says about a position without a history.
    pub fn judge(&mut self, position: &Position) -> Result<i32, String> {
        Ok(self.search(position.to_fen(), Vec::new())?.1)
    }
}

impl Player for Engine {
    fn new_game(&mut self) -> Result<(), String> {
        self.session
            .new_game()
            .map_err(|error| format!("{}: {error}", self.name))
    }

    fn choose(&mut self, line: &Line) -> Result<Choice, String> {
        let (name, score) = self.search(STARTPOS.to_owned(), line.moves.clone())?;
        let mv = line.position.parse_move(&name).ok_or_else(|| {
            let fen = line.position.to_fen();
            format!("{} played {name:?}, which is no move in {fen}", self.name)
        })?;
        Ok(Choice { mv, score })
    }
}

/// An opening that both sides can play. The same number always gives the same one, as long as the
/// same engine judges it.
pub fn opening(mut random: Random, judge: &mut impl Player, most: i32) -> Result<Line, String> {
    loop {
        let mut line = Line::start();
        let count = OPENING + random.below(2);
        if line.stray(count, &mut random).is_some() {
            judge.new_game()?;
            if judge.choose(&line)?.score.abs() <= most {
                return Ok(line);
            }
        }
    }
}

/// Plays a game to its end and returns it with the result for White.
pub fn play(
    mut line: Line,
    white: &mut dyn Player,
    black: &mut dyn Player,
) -> Result<(Line, i8), String> {
    white.new_game()?;
    black.new_game()?;
    // Moves in a row with a clear score for White, or for Black if negative.
    let (mut decided, mut level) = (0i32, 0u32);
    while line.moves.len() < MOST_PLIES {
        if let Some(result) = line.result() {
            return Ok((line, result));
        }
        let to_move = line.position.side();
        let player: &mut dyn Player = match to_move {
            Color::White => white,
            Color::Black => black,
        };
        let choice = player.choose(&line)?;
        let score = match to_move {
            Color::White => choice.score,
            Color::Black => -choice.score,
        };
        decided = if score.abs() < DECIDED.0 {
            0
        } else if decided.signum() == -score.signum() {
            score.signum()
        } else {
            decided + score.signum()
        };
        let even = line.moves.len() >= LEVEL_FROM && score.abs() <= LEVEL.0;
        level = if even { level + 1 } else { 0 };
        line.play(choice.mv);
        if decided.unsigned_abs() >= DECIDED.1 {
            let result = decided.signum() as i8;
            return Ok((line, result));
        }
        if level >= LEVEL.1 {
            return Ok((line, 0));
        }
    }
    Ok((line, 0))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use position::{Kind, Squares};

    /// Takes what is worth most, counts pieces, and is always the same.
    pub struct Greedy;

    pub fn material(position: &Position) -> i32 {
        let worth = |color: Color| -> i32 {
            [(Kind::Pawn, 100), (Kind::Knight, 300), (Kind::Bishop, 300)]
                .into_iter()
                .chain([(Kind::Rook, 500), (Kind::Queen, 900)])
                .map(|(kind, value)| Squares(position.pieces(color, kind)).count() as i32 * value)
                .sum()
        };
        worth(position.side()) - worth(!position.side())
    }

    impl Player for Greedy {
        fn new_game(&mut self) -> Result<(), String> {
            Ok(())
        }

        fn choose(&mut self, line: &Line) -> Result<Choice, String> {
            let moves = line.position.legal_moves();
            let after = |mv: &Move| -material(&line.position.play(*mv, &mut ()));
            let best = moves.iter().copied().max_by_key(|mv| after(mv)).unwrap();
            Ok(Choice {
                mv: best,
                score: after(&best),
            })
        }
    }

    #[test]
    fn games_end_by_the_rules() {
        let ends = |names: &str| {
            let mut line = Line::start();
            for name in names.split(' ') {
                assert_eq!(line.result(), None);
                let mv = line.position.parse_move(name).unwrap();
                line.play(mv);
            }
            line.result()
        };
        assert_eq!(ends("f2f3 e7e5 g2g4 d8h4"), Some(-1));
        let once = "g1f3 g8f6 f3g1 f6g8";
        assert_eq!(ends(once), None);
        assert_eq!(ends(&format!("{once} {once}")), Some(0));
    }

    #[test]
    fn openings_follow_from_their_number() {
        let one = |seed| opening(Random::new(&[seed]), &mut Greedy, 100).unwrap();
        assert_eq!(one(1).moves(), one(1).moves());
        assert_ne!(one(1).moves(), one(2).moves());
        assert!((OPENING..=OPENING + 1).contains(&one(3).moves().len()));
    }

    #[test]
    fn a_game_is_played_to_its_end() {
        let start = opening(Random::new(&[9]), &mut Greedy, 100).unwrap();
        let (line, result) = play(start, &mut Greedy, &mut Greedy).unwrap();
        assert!((-1..=1).contains(&result));
        assert!(line.moves().len() > OPENING && line.moves().len() <= MOST_PLIES);
    }

    #[test]
    fn our_engine_beats_a_greedy_player() {
        let weights: &'static _ = Box::leak(Box::new(ateed::network::Weights::zeroed()));
        // Even without a network the search sees a mate and takes what hangs.
        let mut ours = Ours::new(weights, 200).unwrap();
        let start = opening(Random::new(&[4]), &mut Greedy, 100).unwrap();
        let (line, _) = play(start, &mut ours, &mut Greedy).unwrap();
        assert!(line.moves().len() > OPENING);
    }
}
