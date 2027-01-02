//! What a finished review says about a game: how each side played, in which part of the game, and
//! a few plain words about each move.

use mujrim_study::annotation::{MoveAnnotation, win_probability};
use mujrim_study::exchange::gains;
use mujrim_study::explain::{self, Step};
use mujrim_study::outcome::{Course, outcome};
use mujrim_study::pgn::resolve_uci;
use mujrim_study::principles::Principle;
use types::{Board, Piece};

use super::review::{Evaluation, JudgedMove, accuracy};
use super::score::{MATE, forecast};

/// How often each side played moves of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tally {
    pub annotation: MoveAnnotation,
    pub white: usize,
    pub black: usize,
}

/// The kinds of moves in the game, the finest first.
pub fn tally(verdicts: &[JudgedMove]) -> Vec<Tally> {
    MoveAnnotation::ALL
        .iter()
        .map(|&annotation| {
            let count = |white| {
                let own = |verdict: &&JudgedMove| {
                    verdict.by_white == white && verdict.annotation == annotation
                };
                verdicts.iter().filter(own).count()
            };
            Tally {
                annotation,
                white: count(true),
                black: count(false),
            }
        })
        .filter(|tally| tally.white + tally.black > 0)
        .collect()
}

/// The next move of this kind by one side after half move `ply`, from the start again after the
/// last one. Half moves are counted from 1.
pub fn next_of(
    verdicts: &[JudgedMove],
    annotation: MoveAnnotation,
    white: bool,
    ply: usize,
) -> Option<usize> {
    let places = verdicts
        .iter()
        .enumerate()
        .filter(|(_, verdict)| verdict.by_white == white && verdict.annotation == annotation)
        .map(|(index, _)| index + 1);
    places
        .clone()
        .find(|place| *place > ply)
        .or_else(|| places.min())
}

/// How often each side broke a principle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lesson {
    pub principle: Principle,
    pub white: usize,
    pub black: usize,
}

/// The principles that were broken in the game, the most frequent first.
pub fn lessons(verdicts: &[JudgedMove]) -> Vec<Lesson> {
    let mut lessons: Vec<Lesson> = Principle::ALL
        .into_iter()
        .map(|principle| {
            let count = |white| {
                let own =
                    |verdict: &&JudgedMove| verdict.by_white == white && breaks(verdict, principle);
                verdicts.iter().filter(own).count()
            };
            Lesson {
                principle,
                white: count(true),
                black: count(false),
            }
        })
        .filter(|lesson| lesson.white + lesson.black > 0)
        .collect();
    lessons.sort_by_key(|lesson| std::cmp::Reverse(lesson.white + lesson.black));
    lessons
}

fn breaks(verdict: &JudgedMove, principle: Principle) -> bool {
    let broken = verdict.broken.as_ref();
    broken.is_some_and(|broken| broken.principle == principle)
}

/// The next move after half move `ply` that broke a principle, from the start again after the
/// last one.
pub fn next_breach(verdicts: &[JudgedMove], principle: Principle, ply: usize) -> Option<usize> {
    let mut places = verdicts
        .iter()
        .enumerate()
        .filter(|(_, verdict)| breaks(verdict, principle))
        .map(|(index, _)| index + 1);
    let first = places.next()?;
    std::iter::once(first)
        .chain(places)
        .find(|place| *place > ply)
        .or(Some(first))
}

/// What the move at `index` does, in plain words.
pub fn deed(verdicts: &[JudgedMove], index: usize) -> Option<String> {
    let verdict = verdicts.get(index)?;
    let board = Board::from_fen(&verdict.fen).ok()?;
    if board.game().is_some() {
        return None;
    }
    let previous = index.checked_sub(1).and_then(|index| {
        let earlier = &verdicts[index];
        let board = Board::from_fen(&earlier.fen).ok()?;
        let played = resolve_uci(&board, &earlier.uci)?;
        Some((played, played.is_capture()))
    });
    let played = resolve_uci(&board, &verdict.uci)?;
    Some(Step::new(&board, played, previous).sentence().text)
}

/// What a move leads to in the end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LeadsTo {
    pub played: String,
    /// The same for the better move, when there was one.
    pub better: String,
}

/// Follows the lines of the engine after the move at `index` and after the better one.
pub fn leads_to(
    verdicts: &[JudgedMove],
    evaluations: &[Evaluation],
    index: usize,
) -> Option<LeadsTo> {
    /// For the move that was played, and for the better one.
    const MOST: (usize, usize) = (2, 1);
    let verdict = verdicts.get(index)?;
    let (was, is) = (evaluations.get(index)?, evaluations.get(index + 1)?);
    let before = Board::from_fen(&verdict.fen).ok()?;
    let earlier = index.checked_sub(1).and_then(|index| {
        let board = Board::from_fen(&verdicts[index].fen).ok()?;
        let played = resolve_uci(&board, &verdicts[index].uci)?;
        played.is_capture().then_some(board)
    });
    let told = |uci: &str, line: &[String], score: i32, most: usize| {
        let course = Course {
            before: &before,
            earlier: earlier.as_ref(),
            played: resolve_uci(&before, uci)?,
            next: forecast(line, score),
        };
        let told = outcome(&course, most);
        let words: Vec<&str> = told.remarks.iter().map(|it| it.text.as_str()).collect();
        Some((words.join(" "), told.net))
    };
    let (played, net) = told(&verdict.uci, &is.line, is.score, MOST.0)?;
    let better = was_missed(verdict)
        .then(|| told(&verdict.better_uci, was.line.get(1..)?, was.score, MOST.1))
        .flatten()
        .map(|(words, kept)| {
            let loses = net.is_some_and(|net| net < 0);
            if words.is_empty() && loses && kept == Some(0) {
                "Nothing is lost.".to_owned()
            } else {
                words
            }
        });
    Some(LeadsTo {
        played,
        better: better.unwrap_or_default(),
    })
}

/// Fewer moves than this say nothing about the rating of a player.
const ENOUGH_MOVES: usize = 10;

/// The rating that play like this usually has, in steps of 50. It is a rough guess from the
/// average loss of a move.
pub fn rating(verdicts: &[JudgedMove], white: bool) -> Option<i32> {
    let lost: Vec<f64> = verdicts
        .iter()
        .filter(|verdict| verdict.by_white == white && verdict.annotation != MoveAnnotation::Forced)
        .map(|verdict| {
            let own = |score: i32| f64::from(if white { score } else { -score }.clamp(-800, 800));
            (own(verdict.before) - own(verdict.after)).max(0.0)
        })
        .collect();
    if lost.len() < ENOUGH_MOVES {
        return None;
    }
    let average = lost.iter().sum::<f64>() / lost.len() as f64;
    let rating = 3_100.0 * (-0.01 * average).exp();
    Some((rating / 50.0).round() as i32 * 50)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Opening,
    Middlegame,
    Endgame,
}

impl Phase {
    pub const ALL: [Self; 3] = [Self::Opening, Self::Middlegame, Self::Endgame];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Opening => "Opening",
            Self::Middlegame => "Middlegame",
            Self::Endgame => "Endgame",
        }
    }

    /// The part of the game that the position `fen` belongs to.
    fn of(fen: &str) -> Self {
        let placed = fen.split_whitespace().next().unwrap_or_default();
        let count = |wanted: &str| placed.chars().filter(|c| wanted.contains(*c)).count();
        let pieces = count("nbrqNBRQ");
        let at_home = {
            let mut rows = placed.split('/');
            let count = |row: Option<&str>, own: &str| {
                row.unwrap_or_default()
                    .chars()
                    .filter(|c| own.contains(*c))
                    .count()
            };
            let black = count(rows.next(), "nb");
            black + count(rows.next_back(), "NB")
        };
        if pieces <= 6 {
            Self::Endgame
        } else if at_home >= 3 && pieces >= 11 {
            Self::Opening
        } else {
            Self::Middlegame
        }
    }
}

/// The accuracy of White and Black in one part of the game.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaseReport {
    pub phase: Phase,
    pub white: Option<f64>,
    pub black: Option<f64>,
}

/// The parts that the game had.
pub fn phases(verdicts: &[JudgedMove]) -> Vec<PhaseReport> {
    // A game does not go back: pieces that return home do not make a new opening.
    let mut now = 0;
    let mut parts: [Vec<JudgedMove>; 3] = Default::default();
    for verdict in verdicts {
        now = now.max(Phase::of(&verdict.fen) as usize);
        parts[now].push(verdict.clone());
    }
    Phase::ALL
        .into_iter()
        .zip(&parts)
        .filter(|(_, moves)| !moves.is_empty())
        .map(|(phase, moves)| PhaseReport {
            phase,
            white: accuracy(moves, true),
            black: accuracy(moves, false),
        })
        .collect()
}

/// How a winning chance is spoken of.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Standing {
    Lost,
    Worse,
    Level,
    Better,
    Winning,
}

impl Standing {
    fn of(score: i32) -> Self {
        match (win_probability(score) * 100.0) as i32 {
            ..=14 => Self::Lost,
            15..=34 => Self::Worse,
            35..=65 => Self::Level,
            66..=85 => Self::Better,
            _ => Self::Winning,
        }
    }

    const fn words(self) -> &'static str {
        match self {
            Self::Lost => "Now the game is lost.",
            Self::Worse => "Now the other side is better.",
            Self::Level => "Now the game is level.",
            Self::Better => "The lead is smaller now.",
            Self::Winning => "It still wins, but takes longer.",
        }
    }
}

fn mates_in(score: i32) -> Option<i32> {
    (MATE - score.abs() <= 1_000).then_some(MATE - score.abs())
}

/// "Qxd5 takes the knight." when the best answer to a move takes something.
fn answer_words(verdict: &JudgedMove) -> Option<String> {
    let mut board = Board::from_fen(&verdict.fen).ok()?;
    let played = super::logic::find_logged_move(&mut board, &verdict.uci)?;
    board.make_move(played);
    let answer = super::logic::find_logged_move(&mut board, &verdict.answer_uci)?;
    let (taken, _) = board.piece_on(answer.to)?;
    let san = mujrim_study::pgn::uci_to_san(&board, &verdict.answer_uci);
    (taken != Piece::King).then(|| format!("{san} takes the {}.", explain::name(taken)))
}

/// The capture that looks free after a move, and is not the good answer.
fn bait(verdict: &JudgedMove) -> Option<String> {
    let mut board = Board::from_fen(&verdict.fen).ok()?;
    let played = super::logic::find_logged_move(&mut board, &verdict.uci)?;
    board.make_move(played);
    let taking = gains(&board).first()?.by;
    Some(mujrim_study::pgn::uci_to_san(&board, &taking.to_uci()))
}

/// Whether another move was really better, and not just as good.
pub fn was_missed(verdict: &JudgedMove) -> bool {
    let fine = matches!(
        verdict.annotation,
        MoveAnnotation::Omega
            | MoveAnnotation::Sigma
            | MoveAnnotation::Alpha
            | MoveAnnotation::Best
            | MoveAnnotation::Forced
    );
    !fine && !verdict.better_uci.is_empty() && verdict.better_uci != verdict.uci
}

/// What a coach would say about a move.
pub fn words(verdict: &JudgedMove) -> String {
    let own = |score: i32| if verdict.by_white { score } else { -score };
    let (before, after) = (own(verdict.before), own(verdict.after));
    let better = &verdict.better;
    if after > 0 && mates_in(after) == Some(0) {
        return "Checkmate.".to_owned();
    }
    match verdict.annotation {
        MoveAnnotation::Best => match mates_in(after).filter(|_| after > 0) {
            Some(moves) => format!("The best move. It mates in {moves}."),
            None => "Nothing was better.".to_owned(),
        },
        MoveAnnotation::Excellent => format!("Almost as good as {better}."),
        MoveAnnotation::Good | MoveAnnotation::Ok => format!("Playable. {better} was better."),
        MoveAnnotation::Tricky => match bait(verdict) {
            Some(taking) => {
                format!("A trap: {taking} looks good and is not. {better} was sounder.")
            }
            None => format!("A trap: only one answer is good. {better} was sounder."),
        },
        MoveAnnotation::Inaccuracy | MoveAnnotation::Mistake | MoveAnnotation::Blunder => {
            let mut words = vec![format!("{better} was better.")];
            let allowed = mates_in(after).filter(|_| after < 0);
            let missed = mates_in(before).filter(|_| before > 0);
            if let Some(moves) = allowed {
                words.push(format!("This allows mate in {}.", moves.max(1)));
            } else {
                // A broken principle says it already, and better.
                if verdict.broken.is_none() {
                    words.extend(answer_words(verdict));
                }
                if let Some(moves) = missed {
                    words.push(format!("There was mate in {moves}."));
                }
                let (then, now) = (Standing::of(before), Standing::of(after));
                if now < then {
                    words.push(now.words().to_owned());
                }
            }
            words.join(" ")
        }
        other => verdict.praise.unwrap_or(other.meaning()).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::review::judge;

    fn found(score: i32, line: &[&str]) -> Evaluation {
        Evaluation {
            score,
            line: line.iter().map(ToString::to_string).collect(),
            second: None,
            waiting: None,
        }
    }

    fn judged(moves: &[&str], evaluations: &[Evaluation]) -> Vec<JudgedMove> {
        let moves: Vec<String> = moves.iter().map(ToString::to_string).collect();
        judge(&Board::new().to_fen(), &moves, evaluations)
    }

    /// 1. e4 e5 2. Qh5 Nc6 3. Qxe5+ Nxe5
    fn queen_lost() -> Vec<JudgedMove> {
        judged(
            &["e2e4", "e7e5", "d1h5", "b8c6", "h5e5", "c6e5"],
            &[
                found(30, &["e2e4"]),
                found(30, &["e7e5"]),
                found(30, &["g1f3"]),
                found(-20, &["b8c6"]),
                found(-10, &["f1c4"]),
                found(-900, &["c6e5"]),
                found(-900, &["d2d4"]),
            ],
        )
    }

    #[test]
    fn weak_moves_name_the_principle_they_broke() {
        let verdicts = queen_lost();
        let broken = verdicts[4].broken.as_ref().expect("a broken principle");
        assert_eq!(broken.principle, Principle::LeaveNothingHanging);
        assert!(broken.text.starts_with("Nxe5 takes the queen on e5"));
        let lessons = lessons(&verdicts);
        let hanging = Lesson {
            principle: Principle::LeaveNothingHanging,
            white: 1,
            black: 0,
        };
        assert!(lessons.contains(&hanging), "{lessons:?}");
        for shown in [0, 5] {
            assert_eq!(next_breach(&verdicts, hanging.principle, shown), Some(5));
        }
        assert_eq!(next_breach(&verdicts, Principle::UseTheKing, 0), None);
        assert_eq!(
            deed(&verdicts, 5).as_deref(),
            Some("Nxe5 answers the check and takes back on e5.")
        );
    }

    #[test]
    fn both_moves_are_followed_to_what_they_win() {
        let moves = ["e2e4", "e7e5", "d1h5", "b8c6", "h5e5"];
        let evaluations = [
            found(30, &["e2e4"]),
            found(30, &["e7e5"]),
            found(30, &["g1f3"]),
            found(-20, &["b8c6"]),
            found(-10, &["f1c4", "g7g6", "h5f3", "g8f6"]),
            found(-900, &["c6e5", "d2d4", "e5c6", "d4d5"]),
        ];
        let verdicts = judged(&moves, &evaluations);
        let told = leads_to(&verdicts, &evaluations, 4).expect("an outcome");
        assert_eq!(told.played, "It loses a queen for a pawn: Qxe5+ Nxe5.");
        assert_eq!(told.better, "Nothing is lost.");
        assert_eq!(leads_to(&verdicts, &evaluations[..5], 4), None);
    }

    #[test]
    fn every_move_is_counted_once() {
        let verdicts = queen_lost();
        let all = tally(&verdicts);
        let count: usize = all.iter().map(|tally| tally.white + tally.black).sum();
        assert_eq!(count, verdicts.len());
        let blunders = all
            .iter()
            .find(|tally| tally.annotation == MoveAnnotation::Blunder);
        assert_eq!(
            blunders.map(|tally| (tally.white, tally.black)),
            Some((1, 0))
        );
    }

    #[test]
    fn the_next_move_of_a_kind_goes_round() {
        let verdicts = queen_lost();
        let next = |white, ply| next_of(&verdicts, MoveAnnotation::Blunder, white, ply);
        assert_eq!(next(true, 0), Some(5));
        assert_eq!(next(true, 5), Some(5));
        assert_eq!(next(false, 0), None);
    }

    #[test]
    fn the_coach_names_the_better_move_and_what_is_lost() {
        let verdicts = queen_lost();
        assert_eq!(words(&verdicts[4]), "Bc4 was better. Now the game is lost.");
        assert_eq!(words(&verdicts[5]), "Nothing was better.");
        assert!(was_missed(&verdicts[4]) && !was_missed(&verdicts[5]));
    }

    #[test]
    fn mates_are_named() {
        let verdicts = judged(
            &["f2f3", "e7e5", "g2g4", "d8h4"],
            &[
                found(20, &["e2e4"]),
                found(0, &["e7e5"]),
                found(-20, &["g1h3"]),
                found(1 - MATE, &["d8h4"]),
                found(-MATE, &[]),
            ],
        );
        assert_eq!(
            words(&verdicts[2]),
            "Nh3 was better. This allows mate in 1."
        );
        assert!(
            words(&verdicts[3]).starts_with("Checkmate"),
            "{}",
            words(&verdicts[3])
        );
    }

    #[test]
    fn a_rating_needs_moves_and_falls_with_what_is_lost() {
        assert_eq!(rating(&queen_lost(), true), None);
        let game = |lost: i32| {
            let mut one = queen_lost()[0].clone();
            one.annotation = MoveAnnotation::Good;
            (one.before, one.after) = (0, -lost);
            vec![one; ENOUGH_MOVES]
        };
        assert_eq!(rating(&game(0), true), Some(3_100));
        assert!(rating(&game(30), true) > rating(&game(90), true));
        assert_eq!(rating(&game(0), false), None);
    }

    #[test]
    fn a_game_has_an_opening_a_middlegame_and_an_endgame() {
        let of = Phase::of;
        assert_eq!(of(&Board::new().to_fen()), Phase::Opening);
        let middle = "r2q1rk1/pp2bppp/2n1bn2/3p4/3P4/2N1BN2/PP2BPPP/R2Q1RK1 w - - 0 11";
        assert_eq!(of(middle), Phase::Middlegame);
        assert_eq!(
            of("8/5pk1/4r1p1/8/8/4R1P1/5PK1/8 w - - 0 40"),
            Phase::Endgame
        );
        let parts = phases(&queen_lost());
        assert_eq!(parts.len(), 1);
        assert!(parts[0].white < parts[0].black);
    }
}
