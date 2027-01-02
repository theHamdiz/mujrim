//! What the games of a player say: where they score, where they do not, and which lines give an
//! opponent the most trouble.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use types::{Board, Color, Piece};

use crate::annotation::win_probability;
use crate::names;
use crate::opening::START_FEN;
use crate::packed::{PackedMove, place_key};
use crate::pgn::{self, ParsedGame};
use crate::played;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    Bullet,
    Blitz,
    Rapid,
    Classical,
    Correspondence,
}

impl Speed {
    pub const ALL: [Self; 5] = [
        Self::Bullet,
        Self::Blitz,
        Self::Rapid,
        Self::Classical,
        Self::Correspondence,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Bullet => "Bullet",
            Self::Blitz => "Blitz",
            Self::Rapid => "Rapid",
            Self::Classical => "Classical",
            Self::Correspondence => "Correspondence",
        }
    }

    /// From the tag of a PGN, as in "180+2" or "1/86400". A game is as fast as 40 moves of it.
    pub fn of_tag(tag: &str) -> Option<Self> {
        if tag.contains('/') {
            return Some(Self::Correspondence);
        }
        let (base, step) = tag.split_once('+').unwrap_or((tag, "0"));
        Some(Self::of_clock(base.parse().ok()?, step.parse().ok()?))
    }

    /// From the seconds for the game and those that each move adds.
    pub fn of_clock(base: f64, step: f64) -> Self {
        match base + 40.0 * step {
            s if s < 180.0 => Self::Bullet,
            s if s < 480.0 => Self::Blitz,
            s if s < 1500.0 => Self::Rapid,
            _ => Self::Classical,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub wins: u32,
    pub draws: u32,
    pub losses: u32,
}

impl Record {
    pub const fn games(self) -> u32 {
        self.wins + self.draws + self.losses
    }

    /// The share of the points, from 0 to 1.
    pub fn score(self) -> Option<f64> {
        let games = self.games();
        (games > 0).then(|| self.points() / f64::from(games))
    }

    fn points(self) -> f64 {
        f64::from(self.wins) + f64::from(self.draws) / 2.0
    }

    /// The score, pulled towards `usual` while there are few games.
    fn expected(self, usual: f64) -> f64 {
        const DOUBT: f64 = 10.0;
        (self.points() + usual * DOUBT) / (f64::from(self.games()) + DOUBT)
    }

    const fn seen_from_the_other_side(self) -> Self {
        Self {
            wins: self.losses,
            draws: self.draws,
            losses: self.wins,
        }
    }

    pub(crate) const fn join(&mut self, other: Self) {
        self.wins += other.wins;
        self.draws += other.draws;
        self.losses += other.losses;
    }

    pub(crate) const fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Won => self.wins += 1,
            Outcome::Drawn => self.draws += 1,
            Outcome::Lost => self.losses += 1,
        }
    }

    fn of<'a>(games: impl Iterator<Item = &'a PlayerGame>) -> Self {
        let mut record = Self::default();
        games.for_each(|game| record.add(game.outcome));
        record
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Won,
    Drawn,
    Lost,
}

/// A part of a game.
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

    fn of(board: &Board, ply: usize) -> Self {
        const OPENING_PLIES: usize = 20;
        let heavy = [Piece::Knight, Piece::Bishop, Piece::Rook, Piece::Queen]
            .iter()
            .flat_map(|piece| [Color::White, Color::Black].map(|color| (*piece, color)))
            .map(|(piece, color)| board.piece_bb(piece, color).count_ones())
            .sum::<u32>();
        if heavy <= 6 {
            Self::Endgame
        } else if ply < OPENING_PLIES {
            Self::Opening
        } else {
            Self::Middlegame
        }
    }
}

/// How much of the winning chance a player gave away in a part of the games.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Care {
    pub moves: u32,
    /// Moves that gave away at least a tenth of the winning chance.
    pub mistakes: u32,
}

impl Care {
    /// Mistakes in a hundred moves.
    pub fn rate(self) -> f64 {
        f64::from(self.mistakes) * 100.0 / f64::from(self.moves.max(1))
    }
}

/// The moves of a game in UCI, in one text that copies share: people have tens of thousands of
/// games.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moves(Arc<str>);

impl Moves {
    pub fn new(moves: &[String]) -> Self {
        Self(moves.join(" ").into())
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.split_ascii_whitespace()
    }

    pub fn plies(&self) -> usize {
        self.iter().count()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn to_vec(&self) -> Vec<String> {
        self.iter().map(str::to_owned).collect()
    }
}

/// A game as the player saw it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerGame {
    pub id: String,
    pub white: bool,
    pub outcome: Outcome,
    pub moves: Moves,
    /// As in "2026.12.31".
    pub date: String,
    pub speed: Option<Speed>,
    pub rating: Option<u32>,
    /// The clock decided the game.
    pub on_time: bool,
    /// By [`Phase`], for games that came with scores.
    pub care: Option<[Care; 3]>,
}

impl PlayerGame {
    /// None for games that ended nowhere, began elsewhere or were played by others.
    pub fn of(id: &str, game: &ParsedGame, player: &str) -> Option<Self> {
        let white = game.metadata.white.eq_ignore_ascii_case(player);
        if !white && !game.metadata.black.eq_ignore_ascii_case(player) {
            return None;
        }
        if game.initial_fen != START_FEN {
            return None;
        }
        let outcome = match (game.result.as_str(), white) {
            ("1-0", true) | ("0-1", false) => Outcome::Won,
            ("1-0", false) | ("0-1", true) => Outcome::Lost,
            ("1/2-1/2", _) => Outcome::Drawn,
            _ => return None,
        };
        let tag = |name| pgn::source_tag(&game.source, name).unwrap_or_default();
        let ending = tag("Termination").to_lowercase();
        Some(Self {
            id: id.to_owned(),
            white,
            outcome,
            date: game.metadata.date.clone(),
            speed: Speed::of_tag(tag("TimeControl")),
            rating: if white {
                game.metadata.white_elo
            } else {
                game.metadata.black_elo
            },
            on_time: ending.contains("on time") || ending.contains("time forfeit"),
            care: care(&game.moves, &pgn::source_scores(&game.source), white),
            moves: Moves::new(&game.moves),
        })
    }
}

/// `scores` are those after each move, for White in centipawns.
fn care(moves: &[String], scores: &[i32], white: bool) -> Option<[Care; 3]> {
    // The last move of a game that ended on the board has no score.
    if scores.is_empty() || scores.len() + 1 < moves.len() {
        return None;
    }
    let mut board = Board::from_fen(START_FEN).ok()?;
    let mut care = [Care::default(); 3];
    let own = |score: i32| win_probability(if white { score } else { -score });
    let mut before = 0;
    for (ply, (uci, after)) in moves.iter().zip(scores).enumerate() {
        if (ply % 2 == 0) == white {
            let part = &mut care[Phase::of(&board, ply) as usize];
            part.moves += 1;
            part.mistakes += u32::from(own(before) - own(*after) >= 0.1);
        }
        before = *after;
        board.make_move(pgn::resolve_uci(&board, uci)?);
    }
    Some(care)
}

/// The games of a player with one opening and one colour.
#[derive(Clone, Debug, PartialEq)]
pub struct OpeningRecord {
    pub name: &'static str,
    pub white: bool,
    pub record: Record,
    /// The moves that lead to the opening, in UCI notation.
    pub moves: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpeedRecord {
    pub speed: Speed,
    pub record: Record,
    /// The ratings of the games, the oldest first.
    pub ratings: Vec<u32>,
}

/// Something that stands out, good or bad.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub good: bool,
    pub text: String,
    /// The opening it is about, in UCI notation.
    pub moves: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub all: Record,
    pub white: Record,
    pub black: Record,
    /// The most played first.
    pub openings: Vec<OpeningRecord>,
    pub speeds: Vec<SpeedRecord>,
    /// Up to 25 moves, up to 40, and longer.
    pub by_length: [Record; 3],
    /// Losses on time.
    pub lost_on_time: u32,
    /// By [`Phase`], from `scored` games.
    pub care: [Care; 3],
    pub scored: u32,
    pub findings: Vec<Finding>,
}

/// How many standard deviations the score of a record is away from the usual one.
fn distance(record: Record, usual: f64) -> f64 {
    let games = f64::from(record.games());
    record
        .score()
        .map_or(0.0, |score| (score - usual) * games.sqrt() / 0.5)
}

fn percent(share: f64) -> String {
    format!("{:.0} %", share * 100.0)
}

const fn colour(white: bool) -> &'static str {
    if white { "White" } else { "Black" }
}

pub fn report(games: &[PlayerGame]) -> Report {
    let of = |wanted: &dyn Fn(&&PlayerGame) -> bool| Record::of(games.iter().filter(wanted));
    let moves = |game: &PlayerGame| game.moves.plies().div_ceil(2);
    let mut report = Report {
        all: of(&|_| true),
        white: of(&|game| game.white),
        black: of(&|game| !game.white),
        openings: openings(games),
        speeds: speeds(games),
        by_length: [
            of(&|game| moves(game) <= 25),
            of(&|game| (26..=40).contains(&moves(game))),
            of(&|game| moves(game) > 40),
        ],
        lost_on_time: games
            .iter()
            .filter(|game| game.on_time && game.outcome == Outcome::Lost)
            .count() as u32,
        ..Report::default()
    };
    for care in games.iter().filter_map(|game| game.care) {
        report.scored += 1;
        for (sum, part) in report.care.iter_mut().zip(care) {
            sum.moves += part.moves;
            sum.mistakes += part.mistakes;
        }
    }
    report.findings = findings(&report);
    report
}

fn openings(games: &[PlayerGame]) -> Vec<OpeningRecord> {
    let mut found: BTreeMap<(&'static str, bool), OpeningRecord> = BTreeMap::new();
    for game in games {
        let Some(named) = names::of_game(START_FEN, &game.moves.to_vec()) else {
            continue;
        };
        let name = named.family();
        let entry = found
            .entry((name, game.white))
            .or_insert_with(|| OpeningRecord {
                name,
                white: game.white,
                record: Record::default(),
                moves: Vec::new(),
            });
        entry.record.add(game.outcome);
    }
    let mut openings = found.into_values().collect::<Vec<_>>();
    for opening in &mut openings {
        // The shortest way that has the name.
        opening.moves = names::all()
            .iter()
            .filter(|named| named.family() == opening.name)
            .min_by_key(|named| named.moves().count())
            .map(|named| named.moves().map(str::to_owned).collect())
            .unwrap_or_default();
    }
    openings.sort_by_key(|opening| std::cmp::Reverse(opening.record.games()));
    openings
}

fn speeds(games: &[PlayerGame]) -> Vec<SpeedRecord> {
    Speed::ALL
        .into_iter()
        .filter_map(|speed| {
            let mut played = games
                .iter()
                .filter(|game| game.speed == Some(speed))
                .collect::<Vec<_>>();
            played.sort_by(|a, b| a.date.cmp(&b.date));
            (!played.is_empty()).then(|| SpeedRecord {
                speed,
                record: Record::of(played.iter().copied()),
                ratings: played.iter().filter_map(|game| game.rating).collect(),
            })
        })
        .collect()
}

/// What is unlikely to be chance, the clearest first.
fn findings(report: &Report) -> Vec<Finding> {
    const CLEAR: f64 = 1.5;
    const ENOUGH: u32 = 6;
    let mut found: Vec<(f64, Finding)> = Vec::new();
    let mut add = |clear: f64, good: bool, text: String, moves: &[String]| {
        found.push((
            clear,
            Finding {
                good,
                text,
                moves: moves.to_vec(),
            },
        ));
    };
    for opening in &report.openings {
        let side = if opening.white {
            report.white
        } else {
            report.black
        };
        let (Some(score), Some(usual)) = (opening.record.score(), side.score()) else {
            continue;
        };
        let away = distance(opening.record, usual);
        if opening.record.games() >= ENOUGH && away.abs() >= CLEAR {
            let text = format!(
                "{} as {}: {} of the points in {} games, where {} is usual.",
                opening.name,
                colour(opening.white),
                percent(score),
                opening.record.games(),
                percent(usual),
            );
            add(away.abs(), away > 0.0, text, &opening.moves);
        }
    }
    if let (Some(white), Some(black)) = (report.white.score(), report.black.score()) {
        // White scores a little more for everybody.
        let gap = white - black - 0.04;
        let fewer = f64::from(report.white.games().min(report.black.games()));
        let away = gap.abs() * (fewer / 2.0).sqrt() / 0.5;
        if fewer >= 20.0 && away >= CLEAR {
            let (weak, score, other) = if gap > 0.0 {
                (false, black, white)
            } else {
                (true, white, black)
            };
            let text = format!(
                "{} is the weaker colour: {} of the points, against {} with the other one.",
                colour(weak),
                percent(score),
                percent(other),
            );
            add(away, false, text, &[]);
        }
    }
    let lost = report.all.losses;
    if lost >= 10 && f64::from(report.lost_on_time) >= 0.3 * f64::from(lost) {
        let share = f64::from(report.lost_on_time) / f64::from(lost);
        let text = format!("{} of the losses were on time.", percent(share));
        add(2.0 + share, false, text, &[]);
    }
    if let Some(usual) = report.all.score() {
        let lengths = [
            "Short games, up to 25 moves",
            "Games of 26 to 40 moves",
            "Games of more than 40 moves",
        ];
        for (name, record) in lengths.into_iter().zip(report.by_length) {
            let away = distance(record, usual);
            if let Some(score) = record.score()
                && record.games() >= 2 * ENOUGH
                && away.abs() >= CLEAR
            {
                let text = format!(
                    "{name}: {} of the points, where {} is usual.",
                    percent(score),
                    percent(usual)
                );
                add(away.abs(), away > 0.0, text, &[]);
            }
        }
    }
    let worst = Phase::ALL
        .into_iter()
        .zip(report.care)
        .filter(|(_, care)| care.moves >= 60)
        .max_by(|(_, a), (_, b)| a.rate().total_cmp(&b.rate()));
    if let Some((phase, care)) = worst.filter(|(_, care)| care.rate() >= 3.0) {
        let text = format!(
            "Most mistakes come in the {}: {:.1} in a hundred moves.",
            phase.label().to_lowercase(),
            care.rate()
        );
        add(CLEAR, false, text, &[]);
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().map(|(_, finding)| finding).collect()
}

/// What a player does first, or answers to a first move.
#[derive(Clone, Debug, PartialEq)]
pub struct Habit {
    /// The first move of the other side. None when the player has White.
    pub after: Option<String>,
    /// The moves in UCI notation with the results of the player, the most frequent first.
    pub moves: Vec<(String, Record)>,
}

impl Habit {
    pub fn games(&self) -> u32 {
        self.moves.iter().map(|(_, record)| record.games()).sum()
    }
}

pub fn habits(games: &[PlayerGame]) -> Vec<Habit> {
    let mut found: BTreeMap<Option<&str>, BTreeMap<&str, Record>> = BTreeMap::new();
    for game in games {
        let (after, own) = if game.white {
            (None, game.moves.iter().next())
        } else {
            (game.moves.iter().next(), game.moves.iter().nth(1))
        };
        if let Some(own) = own {
            let moves = found.entry(after).or_default();
            moves.entry(own).or_default().add(game.outcome);
        }
    }
    let mut habits = found
        .into_iter()
        .map(|(after, moves)| {
            let mut moves = moves
                .into_iter()
                .map(|(uci, record)| (uci.to_owned(), record))
                .collect::<Vec<_>>();
            moves.sort_by_key(|(_, record)| std::cmp::Reverse(record.games()));
            Habit {
                after: after.map(str::to_owned),
                moves,
            }
        })
        .collect::<Vec<_>>();
    habits.sort_by_key(|habit| (habit.after.is_some(), std::cmp::Reverse(habit.games())));
    habits
}

/// A line to play against somebody.
#[derive(Clone, Debug, PartialEq)]
pub struct Advice {
    /// From the first move, in UCI notation.
    pub moves: Vec<String>,
    pub name: Option<&'static str>,
    /// How those who played against them scored where the line ends or at the last place their
    /// games still reach.
    pub record: Record,
    /// How often they go this way when the other side does, from 0 to 1.
    pub likely: f64,
}

/// What a player did in one position and how it went for them.
type Seen = HashMap<u64, Vec<(PackedMove, Record)>>;

const LINE_PLIES: usize = 16;
/// A place that they reached fewer times says nothing.
const SEEN_OFTEN_ENOUGH: u32 = 3;

fn positions(games: &[PlayerGame], white: bool) -> Seen {
    let mut seen = Seen::new();
    for game in games.iter().filter(|game| game.white == white) {
        let Ok(mut board) = Board::from_fen(START_FEN) else {
            continue;
        };
        for uci in game.moves.iter().take(LINE_PLIES) {
            let Some(mv) = pgn::resolve_uci(&board, uci) else {
                break;
            };
            let packed = PackedMove::new(mv);
            let moves = seen.entry(place_key(&board)).or_default();
            match moves.iter_mut().find(|(known, _)| *known == packed) {
                Some((_, record)) => record.add(game.outcome),
                None => {
                    let mut record = Record::default();
                    record.add(game.outcome);
                    moves.push((packed, record));
                }
            }
            board.make_move(mv);
        }
    }
    seen
}

#[derive(Clone)]
struct Path {
    board: Board,
    moves: Vec<String>,
    record: Record,
    likely: f64,
}

impl Path {
    fn after(&self, mv: PackedMove, record: Record, likely: f64) -> Option<Self> {
        let mut next = self.clone();
        next.board.make_move(mv.find(&self.board)?);
        next.moves.push(mv.to_string());
        next.record = record.seen_from_the_other_side();
        next.likely *= likely;
        Some(next)
    }
}

/// Lines against somebody who has White or Black, the most promising first. They follow what the
/// player usually does, and choose the moves that worked best against them among those that are
/// played often enough to be sound.
pub fn lines_against(games: &[PlayerGame], they_have_white: bool) -> Vec<Advice> {
    const MOST: usize = 6;
    types::init();
    let seen = positions(games, they_have_white);
    let theirs = Record::of(games.iter().filter(|game| game.white == they_have_white));
    let usual = theirs.seen_from_the_other_side().score().unwrap_or(0.5);
    let Ok(board) = Board::from_fen(START_FEN) else {
        return Vec::new();
    };
    let mut open = vec![Path {
        board,
        moves: Vec::new(),
        record: Record::default(),
        likely: 1.0,
    }];
    let mut lines = Vec::new();
    while let Some(path) = open.pop() {
        let next = if path.moves.len() < LINE_PLIES {
            if (path.board.side_to_move == Color::White) == they_have_white {
                their_moves(&seen, &path)
            } else {
                our_moves(&seen, &path, usual)
            }
        } else {
            Vec::new()
        };
        if !next.is_empty() {
            open.extend(next);
        } else if path.moves.len() >= 4 {
            lines.push(path);
        }
    }
    let worth = |path: &Path| {
        let gain = path.record.expected(usual) - usual;
        gain * (f64::from(path.record.games())).sqrt()
    };
    // A line that did worse than the rest is nothing to go for.
    lines.retain(|path| worth(path) > 0.0);
    lines.sort_by(|a, b| worth(b).total_cmp(&worth(a)));
    lines.truncate(MOST);
    lines
        .into_iter()
        .map(|path| Advice {
            name: names::of_game(START_FEN, &path.moves).map(|named| named.name),
            record: path.record,
            likely: path.likely,
            moves: path.moves,
        })
        .collect()
}

/// What they usually do here. Early on, every frequent move gets a line.
fn their_moves(seen: &Seen, path: &Path) -> Vec<Path> {
    const FREQUENT: f64 = 0.2;
    let Some(moves) = seen.get(&place_key(&path.board)) else {
        return Vec::new();
    };
    let all = moves.iter().map(|(_, one)| one.games()).sum::<u32>();
    let share = |record: &Record| f64::from(record.games()) / f64::from(all);
    let mut moves = moves
        .iter()
        .filter(|(_, one)| one.games() >= SEEN_OFTEN_ENOUGH && share(one) >= FREQUENT)
        .collect::<Vec<_>>();
    moves.sort_by_key(|(_, one)| std::cmp::Reverse(one.games()));
    moves.truncate(if path.moves.len() < 6 { 3 } else { 1 });
    moves
        .into_iter()
        .filter_map(|(mv, record)| path.after(*mv, *record, share(record)))
        .collect()
}

/// What works best against them here. A move that Lichess has never seen is left out.
fn our_moves(seen: &Seen, path: &Path, usual: f64) -> Vec<Path> {
    const SOUND_SHARE: f64 = 0.02;
    let white = path.board.side_to_move == Color::White;
    let known = played::moves(&path.board).collect::<Vec<_>>();
    let all = known.iter().map(|one| one.games).sum::<u32>();
    let here = seen.get(&place_key(&path.board));
    let mut moves = known
        .iter()
        .filter(|one| f64::from(one.games) >= SOUND_SHARE * f64::from(all))
        .filter_map(|one| {
            let record = here?
                .iter()
                .find(|(mv, record)| *mv == one.mv && record.games() >= SEEN_OFTEN_ENOUGH)?
                .1;
            let score = f64::from(one.score()) / 100.0;
            let elsewhere = if white { score } else { 1.0 - score };
            // What everybody scores counts as much as what was scored against them.
            let worth = record.seen_from_the_other_side().expected(usual) + elsewhere;
            Some((worth, one.mv, record))
        })
        .collect::<Vec<_>>();
    moves.sort_by(|a, b| b.0.total_cmp(&a.0));
    moves.truncate(if path.moves.len() < 2 { 3 } else { 1 });
    moves
        .into_iter()
        .filter_map(|(_, mv, record)| path.after(mv, record, 1.0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(white: bool, outcome: Outcome, line: &str) -> PlayerGame {
        PlayerGame {
            id: String::new(),
            white,
            outcome,
            moves: Moves(line.into()),
            date: "2026.12.01".to_owned(),
            speed: Some(Speed::Blitz),
            rating: Some(1500),
            on_time: false,
            care: None,
        }
    }

    fn games(count: usize, white: bool, outcome: Outcome, line: &str) -> Vec<PlayerGame> {
        vec![game(white, outcome, line); count]
    }

    const SICILIAN: &str = "e2e4 c7c5 g1f3 d7d6 d2d4 c5d4 f3d4 g8f6";
    const ALAPIN: &str = "e2e4 c7c5 c2c3 d7d5 e4d5 d8d5 d2d4 g8f6";
    const FRENCH: &str = "e2e4 e7e6 d2d4 d7d5 e4e5 c7c5";

    #[test]
    fn a_pgn_is_read_from_the_side_of_the_player() {
        let pgn = "[White \"Bo\"]\n[Black \"Ada\"]\n[Date \"2026.12.31\"]\n[Result \"1-0\"]\n\
            [BlackElo \"1712\"]\n[TimeControl \"180+2\"]\n[Termination \"Time forfeit\"]\n\n\
            1. e4 { [%eval 0.2] } f6 { [%eval 0.9] } 2. d4 { [%eval 0.8] } g5 { [%eval #1] } 1-0";
        let parsed = &pgn::parse_games(pgn).unwrap()[0];
        let game = PlayerGame::of("x", parsed, "ada").unwrap();
        assert_eq!((game.white, game.outcome), (false, Outcome::Lost));
        assert_eq!((game.speed, game.rating), (Some(Speed::Blitz), Some(1712)));
        assert!(game.on_time);
        let opening = game.care.unwrap()[Phase::Opening as usize];
        assert_eq!((opening.moves, opening.mistakes), (2, 1));
        assert!(PlayerGame::of("x", parsed, "Eve").is_none());
    }

    #[test]
    fn speeds_follow_the_length_of_forty_moves() {
        let speeds = [
            "60", "120+1", "180+2", "600", "900+10", "1800", "1/86400", "-",
        ];
        let found = speeds.map(Speed::of_tag);
        use Speed::*;
        let wanted = [
            Some(Bullet),
            Some(Bullet),
            Some(Blitz),
            Some(Rapid),
            Some(Rapid),
            Some(Classical),
            Some(Correspondence),
            None,
        ];
        assert_eq!(found, wanted);
    }

    #[test]
    fn a_weak_opening_and_a_strong_one_stand_out() {
        let all = [
            games(12, false, Outcome::Lost, SICILIAN),
            games(12, false, Outcome::Won, FRENCH),
        ]
        .concat();
        let report = report(&all);
        assert_eq!(report.black.games(), 24);
        assert_eq!(report.openings.len(), 2);
        let find = |good| report.findings.iter().find(|one| one.good == good).unwrap();
        assert!(
            find(false)
                .text
                .starts_with("Sicilian Defense as Black: 0 %")
        );
        assert_eq!(find(false).moves, ["e2e4", "c7c5"]);
        assert!(
            find(true)
                .text
                .starts_with("French Defense as Black: 100 %")
        );
    }

    #[test]
    fn a_few_games_prove_nothing() {
        let few = games(3, true, Outcome::Lost, SICILIAN);
        assert!(report(&few).findings.is_empty());
        assert_eq!(report(&[]), Report::default());
    }

    #[test]
    fn habits_name_the_answers_to_each_first_move() {
        let all = [
            games(3, false, Outcome::Won, SICILIAN),
            games(1, false, Outcome::Won, FRENCH),
            games(1, true, Outcome::Drawn, "d2d4 d7d5"),
        ]
        .concat();
        let habits = habits(&all);
        assert_eq!(habits[0].after, None);
        assert_eq!(habits[1].after.as_deref(), Some("e2e4"));
        assert_eq!(habits[1].moves[0].0, "c7c5");
        assert_eq!((habits[1].games(), habits[1].moves[0].1.wins), (4, 3));
    }

    #[test]
    fn the_line_they_lose_to_is_advised_first() {
        let all = [
            games(8, false, Outcome::Won, SICILIAN),
            games(8, false, Outcome::Lost, ALAPIN),
        ]
        .concat();
        let lines = lines_against(&all, false);
        let best = &lines[0];
        assert!(ALAPIN.starts_with(&best.moves.join(" ")), "{best:?}");
        assert!(best.moves.len() >= 6, "{best:?}");
        assert_eq!((best.record.wins, best.record.losses), (8, 0));
        assert!((best.likely - 1.0).abs() < 1e-9);
        assert!(best.name.unwrap().contains("Alapin"));
        assert!(lines_against(&all, true).is_empty(), "they never had White");
    }
}
