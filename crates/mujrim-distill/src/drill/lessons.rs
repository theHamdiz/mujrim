//! What the practice games teach: where the network is wrong, and positions to learn from.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use ateed::network::{Evaluator, Weights};
use position::{Color, Kind, Move, Position, Squares};
use serde::{Deserialize, Serialize};

use super::game::Line;
use super::journal::Journal;
use super::practice::{Practice, Verdict, for_side};
use crate::binpack::Sample;
use crate::model::expectation;
use crate::random::Random;
use crate::record::Record;

/// Positions with an error of this size are always used. Of those the network knows already, this
/// share stays among them, so that it forgets nothing and the lessons still look like chess.
const WRONG: f32 = 0.08;
const KNOWN_SHARE: f32 = 0.35;
/// Positions of a kind before anything is said about it.
const LEAST: u64 = 100;

/// Kinds of positions that people speak about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Topic {
    PawnEndings,
    RookEndings,
    MinorEndings,
    OppositeBishops,
    QueenEndings,
    OtherEndings,
    WithoutQueens,
    FullBoard,
    KingsUnderFire,
    QueenAgainstPieces,
    RookAgainstPieces,
    FarPawns,
}

impl Topic {
    const ALL: [Self; 12] = [
        Self::PawnEndings,
        Self::RookEndings,
        Self::MinorEndings,
        Self::OppositeBishops,
        Self::QueenEndings,
        Self::OtherEndings,
        Self::WithoutQueens,
        Self::FullBoard,
        Self::KingsUnderFire,
        Self::QueenAgainstPieces,
        Self::RookAgainstPieces,
        Self::FarPawns,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::PawnEndings => "Pawn endings",
            Self::RookEndings => "Rook endings",
            Self::MinorEndings => "Endings with knights and bishops",
            Self::OppositeBishops => "Bishops of opposite colours",
            Self::QueenEndings => "Queen endings",
            Self::OtherEndings => "Other endings",
            Self::WithoutQueens => "Middlegames without queens",
            Self::FullBoard => "Full boards",
            Self::KingsUnderFire => "Kings under attack",
            Self::QueenAgainstPieces => "A queen against other pieces",
            Self::RookAgainstPieces => "A rook against knight or bishop",
            Self::FarPawns => "Pawns close to promotion",
        }
    }

    fn fits(self, position: &Position) -> bool {
        let count = |color, kind| position.pieces(color, kind).count_ones();
        let has = |kind| position.kind(kind) != 0;
        let minors = |color| count(color, Kind::Knight) + count(color, Kind::Bishop);
        let heavy = has(Kind::Queen) || has(Kind::Rook);
        let light = has(Kind::Knight) || has(Kind::Bishop);
        let pieces = (position.occupied() & !position.kind(Kind::Pawn)).count_ones() - 2;
        let [white, black] = Color::ALL;
        match self {
            Self::PawnEndings => pieces == 0,
            Self::RookEndings => has(Kind::Rook) && !has(Kind::Queen) && !light && pieces <= 4,
            Self::MinorEndings => light && !heavy,
            Self::OppositeBishops => {
                let bishops = Color::ALL.map(|color| position.pieces(color, Kind::Bishop));
                let shade = |bishops: u64| bishops & LIGHT_SQUARES != 0;
                !has(Kind::Knight)
                    && pieces <= 6
                    && bishops.iter().all(|bishops| bishops.count_ones() == 1)
                    && shade(bishops[0]) != shade(bishops[1])
            }
            Self::QueenEndings => has(Kind::Queen) && !has(Kind::Rook) && !light,
            Self::OtherEndings => pieces > 0 && pieces <= 4 && heavy && light,
            Self::WithoutQueens => !has(Kind::Queen) && pieces > 4,
            Self::FullBoard => position.occupied().count_ones() >= 26,
            Self::KingsUnderFire => Color::ALL.iter().any(|&color| {
                let king = position.king(color);
                let attacked = Squares(position::king(king)).filter(|&square| {
                    position.attackers(square, position.occupied()) & position.color(!color) != 0
                });
                has(Kind::Queen) && attacked.count() >= 4
            }),
            Self::QueenAgainstPieces => {
                count(white, Kind::Queen) != count(black, Kind::Queen) && pieces > 1
            }
            Self::RookAgainstPieces => {
                let rooks = count(white, Kind::Rook) as i32 - count(black, Kind::Rook) as i32;
                let minors = minors(white) as i32 - minors(black) as i32;
                rooks * minors < 0
            }
            Self::FarPawns => {
                let white = position.pieces(white, Kind::Pawn) & 0x00ff_ff00_0000_0000;
                let black = position.pieces(black, Kind::Pawn) & 0x0000_0000_00ff_ff00;
                white | black != 0
            }
        }
    }
}

const LIGHT_SQUARES: u64 = 0x55aa_55aa_55aa_55aa;

/// How the network does in one kind of position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub topic: String,
    pub positions: u64,
    /// Chance to win by which the network is wrong on average.
    pub wrong: f32,
    /// Points that a hundred moves in such positions cost.
    pub lost: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Findings {
    pub lessons: u64,
    pub exam: u64,
    /// Points made against each teacher, and games played.
    pub scores: Vec<(f32, u64)>,
    /// Over all positions.
    pub wrong: f32,
    pub lost: f32,
    /// The kinds of positions, the worst first.
    pub spots: Vec<Spot>,
}

#[derive(Clone, Copy, Default)]
struct Count {
    positions: u64,
    wrong: f64,
    moves: u64,
    lost: f64,
}

impl Count {
    fn wrong(self) -> f32 {
        (self.wrong / self.positions.max(1) as f64) as f32
    }

    fn lost(self) -> f32 {
        (100.0 * self.lost / self.moves.max(1) as f64) as f32
    }
}

struct Study<'w> {
    evaluator: Evaluator<'w>,
    scale: f32,
    all: Count,
    topics: [Count; Topic::ALL.len()],
    /// How far judge and network are from the results, squared.
    judge_error: f64,
    own_error: f64,
    seen: HashSet<(u64, [u8; 16], usize)>,
}

/// A value of the chance to win for a score of the judge.
fn truth(score: i32, scale: f32) -> f32 {
    expectation(score as f32 * scale)
}

impl Study<'_> {
    /// A record of a quiet position, and how wrong the network is there.
    fn look(&mut self, position: &Position, score: i32, result: i8) -> (Record, f32) {
        self.evaluator.reset(position);
        let own = expectation(self.evaluator.evaluate() as f32);
        let judged = truth(score, self.scale);
        let outcome = f32::from(result + 1) / 2.0;
        self.own_error += f64::from((own - outcome).powi(2));
        self.judge_error += f64::from((judged - outcome).powi(2));
        let record = Record::new(&Sample {
            position: *position,
            mv: Move::NONE,
            score: (score as f32 * self.scale).clamp(-31_000.0, 31_000.0) as i16,
            result,
            ply: 0,
            alone: true,
        });
        (record, (own - judged).abs())
    }

    fn count(&mut self, position: &Position, add: impl Fn(&mut Count)) {
        add(&mut self.all);
        for (topic, count) in Topic::ALL.into_iter().zip(&mut self.topics) {
            if topic.fits(position) {
                add(count);
            }
        }
    }
}

/// Goes through all games and writes the two files of records.
pub fn choose(
    games: &Path,
    weights: &Weights,
    scale: f32,
    seed: u64,
    lessons: &Path,
    exam: &Path,
) -> Result<Findings, String> {
    let mut study = Study {
        evaluator: Evaluator::with(weights, &Line::start().position, 0),
        scale,
        all: Count::default(),
        topics: [Count::default(); Topic::ALL.len()],
        judge_error: 0.0,
        own_error: 0.0,
        seen: HashSet::new(),
    };
    let mut files = [Output::new(lessons)?, Output::new(exam)?];
    let mut scores: Vec<(f32, u64)> = Vec::new();
    let mut failure = None;
    Journal::open(games, |game: Practice| {
        if failure.is_none()
            && let Err(error) = study.read(&game, seed, &mut files, &mut scores)
        {
            failure = Some(error);
        }
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    if study.judge_error >= study.own_error {
        return Err(
            "The network foresees the results of these games better than the judge does, so \
             there is nothing to learn from it. Choose a stronger engine or give it more nodes."
                .to_owned(),
        );
    }
    let [lessons, exam] = files.map(Output::finish);
    let mut spots: Vec<Spot> = Topic::ALL
        .into_iter()
        .zip(study.topics)
        .filter(|(_, count)| count.positions >= LEAST)
        .map(|(topic, count)| Spot {
            topic: topic.label().to_owned(),
            positions: count.positions,
            wrong: count.wrong(),
            lost: count.lost(),
        })
        .collect();
    spots.sort_by(|one, other| other.lost.total_cmp(&one.lost));
    Ok(Findings {
        lessons: lessons?,
        exam: exam?,
        scores,
        wrong: study.all.wrong(),
        lost: study.all.lost(),
        spots,
    })
}

impl Study<'_> {
    fn read(
        &mut self,
        game: &Practice,
        seed: u64,
        files: &mut [Output; 2],
        scores: &mut Vec<(f32, u64)>,
    ) -> Result<(), String> {
        if scores.len() <= game.teacher {
            scores.resize(game.teacher + 1, (0.0, 0));
        }
        let ours = if game.ours_is_white {
            Color::White
        } else {
            Color::Black
        };
        scores[game.teacher].0 += f32::from(for_side(game.result, ours) + 1) / 2.0;
        scores[game.teacher].1 += 1;

        let for_exam = Practice::is_for_exam(game.number, seed);
        let mut random = Random::new(&[seed, game.number]);
        let mut before: Option<(Position, f32)> = None;
        let mut chosen = Vec::new();
        let mut keep = |study: &mut Self, position: &Position, score: i32| {
            let result = for_side(game.result, position.side());
            let (record, wrong) = study.look(position, score, result);
            study.count(position, |count| {
                count.positions += 1;
                count.wrong += f64::from(wrong);
            });
            // The exam is the plain distribution. Lessons lean towards what is wrong.
            let chance = (wrong / WRONG).clamp(KNOWN_SHARE, 1.0);
            if study.seen.insert(record.board()) && (for_exam || random.chance(chance)) {
                chosen.push(record);
            }
        };
        let mut detours = game.detours.iter().peekable();
        let mut broken = false;
        game.walk(|line, ply, Verdict(score, quiet)| {
            let position = &line.position;
            let value = truth(score, self.scale);
            if let Some((earlier, hoped)) = before.take()
                && earlier.side() == ours
            {
                let lost = f64::from((hoped - (1.0 - value)).max(0.0));
                self.count(&earlier, |count| {
                    count.moves += 1;
                    count.lost += lost;
                });
            }
            before = Some((*position, value));
            if quiet {
                keep(self, position, score);
            }
            while let Some(detour) = detours.next_if(|detour| detour.after == ply) {
                let mut beside = *position;
                for name in detour.moves.split_whitespace() {
                    match beside.parse_move(name) {
                        Some(mv) => beside = beside.play(mv, &mut ()),
                        None => broken = true,
                    }
                }
                keep(self, &beside, detour.score);
            }
        })?;
        if broken {
            return Err(format!("game {} makes no sense", game.number));
        }
        files[usize::from(for_exam)].add(&chosen)
    }
}

/// Records on their way to a file, which gets its name when all of them are in it.
struct Output {
    path: std::path::PathBuf,
    file: std::io::BufWriter<std::fs::File>,
    count: u64,
}

impl Output {
    fn partial(path: &Path) -> std::path::PathBuf {
        path.with_extension("partial")
    }

    fn named(path: &Path, error: &std::io::Error) -> String {
        format!("{}: {error}", path.display())
    }

    fn new(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::create(Self::partial(path))
            .map_err(|error| Self::named(path, &error))?;
        Ok(Self {
            path: path.to_owned(),
            file: std::io::BufWriter::new(file),
            count: 0,
        })
    }

    fn add(&mut self, records: &[Record]) -> Result<(), String> {
        for record in records {
            self.file
                .write_all(&record.to_bytes())
                .map_err(|error| Self::named(&self.path, &error))?;
        }
        self.count += records.len() as u64;
        Ok(())
    }

    fn finish(mut self) -> Result<u64, String> {
        let partial = Self::partial(&self.path);
        self.file
            .flush()
            .and_then(|()| crate::checkpoint::sync(&partial))
            .and_then(|()| std::fs::rename(&partial, &self.path))
            .map_err(|error| Self::named(&self.path, &error))?;
        Ok(self.count)
    }
}

#[cfg(test)]
mod tests {
    use super::super::practice::tests::greedy_games;
    use super::super::tests::{plan, temporary};
    use super::*;
    use crate::stream::records;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn every_kind_of_position_is_known() {
        for (fen, topic) in [
            ("8/5k2/8/3P4/8/8/5K2/8 w - - 0 1", Topic::PawnEndings),
            ("8/5k2/8/3P4/8/r7/5K2/R7 w - - 0 1", Topic::RookEndings),
            ("8/5k2/2n5/3P4/8/2B5/5K2/8 w - - 0 1", Topic::MinorEndings),
            (
                "8/5k2/2b5/3P4/8/2B5/5K2/8 w - - 0 1",
                Topic::OppositeBishops,
            ),
            ("8/5k2/2q5/3P4/8/2Q5/5K2/8 w - - 0 1", Topic::QueenEndings),
            ("8/5k2/2r5/3P4/8/2B5/5K2/8 w - - 0 1", Topic::OtherEndings),
            (
                "8/5k2/2r5/3P4/8/2B5/5K2/8 w - - 0 1",
                Topic::RookAgainstPieces,
            ),
            (
                "8/5k2/2r1r3/3P4/8/2Q5/5K2/8 w - - 0 1",
                Topic::QueenAgainstPieces,
            ),
            ("8/3P1k2/8/8/8/8/5K2/8 w - - 0 1", Topic::FarPawns),
            (position::STARTPOS, Topic::FullBoard),
            (
                "r1b1r1k1/ppp2ppp/2n2n2/8/8/2N2N2/PPP2PPP/R1B1R1K1 w - - 0 1",
                Topic::WithoutQueens,
            ),
            (
                "6k1/5p1p/5QpB/8/8/8/5PPP/q5K1 w - - 0 1",
                Topic::KingsUnderFire,
            ),
        ] {
            let position = Position::from_fen(fen).unwrap();
            assert!(topic.fits(&position), "{topic:?} {fen}");
        }
        let start = Position::from_fen(position::STARTPOS).unwrap();
        let fitting = Topic::ALL.into_iter().filter(|topic| topic.fits(&start));
        assert_eq!(fitting.collect::<Vec<_>>(), [Topic::FullBoard]);
        let names: HashSet<_> = Topic::ALL.map(Topic::label).into();
        assert_eq!(names.len(), Topic::ALL.len());
    }

    #[test]
    fn games_become_lessons_and_an_exam_that_share_nothing() {
        let folder = temporary("choose");
        let file = folder.join("games.jsonl");
        let plan = plan(60);
        greedy_games(&plan, &file, &AtomicBool::new(false)).unwrap();
        let paths = [folder.join("lessons.bin"), folder.join("exam.bin")];
        let weights = Weights::zeroed();
        let choose = || choose(&file, &weights, 1.0, plan.seed, &paths[0], &paths[1]);
        // Players that only count pieces lose games they thought were won.
        let error = choose().unwrap_err();
        assert!(error.contains("nothing to learn"), "{error}");

        let mut games: Vec<Practice> = Vec::new();
        Journal::open(&file, |game| games.push(game)).unwrap();
        std::fs::remove_file(&file).unwrap();
        let journal = Journal::open(&file, |_: Practice| ()).unwrap();
        for mut game in games {
            let middle = game.scores.len() / 2;
            let first_is_white =
                (game.moves.split(' ').count() + 1 - game.scores.len() + middle).is_multiple_of(2);
            let score = game.scores[middle].0;
            game.result = (if first_is_white { score } else { -score }).signum() as i8;
            journal.add(&game).unwrap();
        }
        let found = choose().unwrap();
        let [lessons, exam] = paths.each_ref().map(|path| records(path).unwrap());
        assert_eq!(found.lessons as usize, lessons.len());
        assert_eq!(found.exam as usize, exam.len());
        assert!(!lessons.is_empty() && !exam.is_empty(), "{found:?}");
        let boards =
            |records: &[Record]| -> HashSet<_> { records.iter().map(Record::board).collect() };
        assert!(boards(&lessons).is_disjoint(&boards(&exam)));
        assert_eq!(boards(&lessons).len(), lessons.len());
        assert_eq!(found.scores.iter().map(|(_, games)| games).sum::<u64>(), 60);
        // A network that says nothing is wrong everywhere.
        assert!(found.wrong > 0.0 && !found.spots.is_empty(), "{found:?}");
        assert!(
            found
                .spots
                .is_sorted_by(|one, other| one.lost >= other.lost)
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
