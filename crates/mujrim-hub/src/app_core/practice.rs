//! Which puzzles are given, and how an answer counts. The Learn screen and the command line share it.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use mujrim_study::courses::{self, Course, CourseLine};
use mujrim_study::opening::{PrepSide, START_FEN};
use mujrim_study::progress::{Event, Mode, Progress};
use mujrim_study::puzzles::{self, PuzzleId, Record, Theme, Wanted};
use mujrim_study::training::{Puzzle, ReviewSchedule};
use mujrim_study::training_store::{TrainingItem, TrainingStore};

use super::logic;

/// The theme of a line that somebody chose to learn.
const OWN_LINE: &str = "repertoire";
/// The theme of a mistake in an own game.
const OWN_GAME: &str = "from your games";

/// How well a puzzle went. The number decides when it returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grade {
    /// A wrong move, or the answer was asked for.
    Missed = 1,
    WithHint = 3,
    Solved = 5,
}

/// The puzzles that come back, by where they are from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    All,
    Missed,
    Mistakes,
    Lines,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::All, Self::Missed, Self::Mistakes, Self::Lines];

    /// The narrowest kind of a puzzle.
    pub fn of(puzzle: &Puzzle) -> Self {
        let theme = |name: &str| puzzle.themes.iter().any(|theme| theme == name);
        if theme(OWN_GAME) {
            Self::Mistakes
        } else if theme(OWN_LINE) {
            Self::Lines
        } else {
            Self::Missed
        }
    }

    pub fn has(self, puzzle: &Puzzle) -> bool {
        self == Self::All || self == Self::of(puzzle)
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::All => "All",
            Self::Missed => "Puzzles I missed",
            Self::Mistakes => "Mistakes from my games",
            Self::Lines => "Lines I am learning",
        })
    }
}

/// How hard new puzzles are for the one who solves them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    Easier,
    #[default]
    Fitting,
    Harder,
}

impl Level {
    pub const ALL: [Self; 3] = [Self::Easier, Self::Fitting, Self::Harder];

    fn ratings(self, own: u16) -> RangeInclusive<u16> {
        let (from, to) = match self {
            Self::Easier => (-450, -150),
            Self::Fitting => (-150, 100),
            Self::Harder => (100, 400),
        };
        // There are puzzles on every level up to these ratings.
        let own = own.clamp(900, 2500);
        own.saturating_add_signed(from)..=own.saturating_add_signed(to)
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Easier => "Easier",
            Self::Fitting => "My level",
            Self::Harder => "Harder",
        })
    }
}

/// How well a line of a course is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Known {
    #[default]
    New,
    /// The last try was wrong.
    Missed,
    Learned,
    /// Learned, and to be repeated today.
    Returns,
}

impl Known {
    pub const fn is_learned(self) -> bool {
        matches!(self, Self::Learned | Self::Returns)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Missed => "Not yet",
            Self::Learned => "Learned",
            Self::Returns => "Repeat today",
        }
    }
}

pub fn known(store: &TrainingStore, id: &str, today: u64) -> Known {
    match store.get(id) {
        None => Known::New,
        Some(item) if item.is_new() => Known::New,
        Some(item) if item.schedule.repetitions == 0 => Known::Missed,
        Some(item) if item.schedule.is_due(today) => Known::Returns,
        Some(_) => Known::Learned,
    }
}

/// Which new puzzles somebody wants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub theme: Option<Theme>,
    /// Its place in [`puzzles::Puzzles::openings`].
    pub opening: Option<u16>,
    pub level: Level,
}

impl Choice {
    pub fn opening_name(self) -> Option<&'static str> {
        let openings = puzzles::bundled().openings();
        openings.get(usize::from(self.opening?)).copied()
    }

    /// One that was not tried. If none is left on the level, one of any rating.
    pub fn pick(self, tried: &Tried, own: u16, seed: u64) -> Option<Record> {
        [self.level.ratings(own), 0..=u16::MAX]
            .into_iter()
            .find_map(|rating| {
                let wanted = Wanted {
                    theme: self.theme,
                    opening: self.opening,
                    rating,
                };
                puzzles::bundled().pick(&wanted, seed, |id| tried.has(id))
            })
    }
}

/// What was tried before, in puzzles that are to come and in the collection.
pub struct Tried<'a> {
    pub progress: &'a Progress,
    pub store: &'a TrainingStore,
}

impl Tried<'_> {
    pub fn has(&self, id: &PuzzleId) -> bool {
        self.progress.has_tried(id)
            || std::str::from_utf8(id).is_ok_and(|id| self.store.get(id).is_some())
    }
}

/// Puzzles against the clock, or until the third mistake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rush {
    pub mode: Mode,
    pub solved: u32,
    pub missed: u32,
    /// The best one before it.
    pub best_before: Option<u32>,
    ends_ms: Option<u64>,
    given: Vec<PuzzleId>,
    pub over: bool,
}

impl Rush {
    pub const LIVES: u32 = 3;

    pub fn start(mode: Mode, best_before: Option<u32>, now_ms: u64) -> Self {
        let minutes = match mode {
            Mode::ThreeMinutes => Some(3),
            Mode::FiveMinutes => Some(5),
            Mode::Survival | Mode::Practice => None,
        };
        Self {
            mode,
            solved: 0,
            missed: 0,
            best_before,
            ends_ms: minutes.map(|minutes| now_ms + minutes * 60_000),
            given: Vec::new(),
            over: false,
        }
    }

    /// The next puzzle, a little harder than the one before. New ones go first.
    pub fn next(&mut self, tried: &Tried, seed: u64) -> Option<Record> {
        let rating = (500 + 45 * self.given.len()).min(2800) as u16;
        let steps = [(0, 80), (200, 300), (u16::MAX, u16::MAX)]
            .map(|(below, above)| rating.saturating_sub(below)..=rating.saturating_add(above));
        let pick = |fresh: bool| {
            steps.iter().find_map(|rating| {
                let wanted = Wanted {
                    theme: None,
                    opening: None,
                    rating: rating.clone(),
                };
                puzzles::bundled().pick(&wanted, seed, |id| {
                    self.given.contains(id) || fresh && tried.has(id)
                })
            })
        };
        let record = pick(true).or_else(|| pick(false))?;
        self.given.push(record.id);
        Some(record)
    }

    pub fn answer(&mut self, solved: bool) {
        if self.over {
            return;
        }
        if solved {
            self.solved += 1;
        } else {
            self.missed += 1;
        }
        self.over = self.missed >= Self::LIVES;
    }

    pub fn left_ms(&self, now_ms: u64) -> Option<u64> {
        self.ends_ms.map(|end| end.saturating_sub(now_ms))
    }

    pub fn is_record(&self) -> bool {
        self.solved > self.best_before.unwrap_or(0)
    }

    /// "17 solved in 3 minutes."
    pub fn result(&self) -> String {
        let solved = self.solved;
        match self.mode {
            Mode::ThreeMinutes => format!("{solved} solved in 3 minutes"),
            Mode::FiveMinutes => format!("{solved} solved in 5 minutes"),
            Mode::Survival | Mode::Practice => format!("{solved} solved"),
        }
    }
}

pub const fn rush_name(mode: Mode) -> &'static str {
    match mode {
        Mode::ThreeMinutes => "3 minutes",
        Mode::FiveMinutes => "5 minutes",
        Mode::Survival => "Survival",
        Mode::Practice => "Practice",
    }
}

/// Where somebody stands, for the page of the puzzles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    /// None until there are enough tries to tell.
    pub rating: Option<u16>,
    pub solved_today: u32,
    pub streak: u32,
    pub weak: Vec<Theme>,
    /// For each of [`Mode::RUSHES`].
    pub best: [Option<u32>; 3],
}

impl Standing {
    pub fn of(progress: &Progress, today: u64) -> Self {
        let mut weak = progress.weak_themes();
        weak.truncate(3);
        Self {
            rating: progress.is_rated().then(|| progress.rating()),
            solved_today: progress.solved_on(today),
            streak: progress.streak(today),
            weak,
            best: Mode::RUSHES.map(|mode| progress.best(mode)),
        }
    }

    /// "4 solved today, 3 days in a row."
    pub fn text(&self) -> String {
        match (self.solved_today, self.streak) {
            (0, 0) => "Solve one to begin.".to_owned(),
            (0, 1) => "You were here yesterday. None solved today yet.".to_owned(),
            (0, days) => format!("{days} days in a row. None solved today yet."),
            (solved, 0 | 1) => format!("{solved} solved today."),
            (solved, days) => format!("{solved} solved today, {days} days in a row."),
        }
    }
}

fn folder() -> PathBuf {
    logic::study_database_path().parent().map_or_else(
        || PathBuf::from("training"),
        |parent| parent.join("training"),
    )
}

/// The puzzles that come back: missed ones, mistakes of own games and own lines.
pub fn collection() -> Result<TrainingStore, String> {
    let mut store = TrainingStore::open(folder())?;
    // Earlier versions put a part of the bundled puzzles here before they were tried.
    store.drop_untried(|puzzle| Kind::of(puzzle) != Kind::Missed)?;
    Ok(store)
}

/// How the puzzles went so far.
pub fn progress() -> Result<Progress, String> {
    Progress::open(folder().join("tries.tsv"))
}

/// What follows from an answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settled {
    /// When the puzzle returns and what became of the rating.
    pub text: String,
    /// To be written at the end of the log.
    pub event: Option<Event>,
}

/// Whether a try counts: the first one of a puzzle, or one on a day when it returns.
pub fn counts(store: &TrainingStore, progress: &Progress, id: &str, today: u64) -> bool {
    match store.get(id) {
        Some(item) => item.schedule.is_due(today),
        None => !PuzzleId::try_from(id.as_bytes()).is_ok_and(|id| progress.has_tried(&id)),
    }
}

/// Enters an answer. A puzzle that was not solved alone comes back.
pub fn settle(
    store: &mut TrainingStore,
    progress: &mut Progress,
    puzzle: &Puzzle,
    grade: Grade,
    mode: Mode,
    today: u64,
) -> Result<Settled, String> {
    let mut words = Vec::new();
    let solved = grade == Grade::Solved;
    let mut event = None;
    if let Some(record) = puzzles::bundled().find(&puzzle.id)
        && !progress.has_tried(&record.id)
    {
        let before = progress.rating();
        let tried = Event::Tried {
            day: today,
            puzzle: record.id,
            rating: record.rating,
            themes: record.themes,
            solved,
            mode,
        };
        progress.add(&tried);
        event = Some(tried);
        if mode == Mode::Practice && progress.is_rated() {
            let now = progress.rating();
            let change = i32::from(now) - i32::from(before);
            words.push(format!("Your rating: {now} ({change:+})."));
        }
    }
    // Lines are learned for good only by coming back.
    if !solved || store.get(&puzzle.id).is_some() || Kind::of(puzzle) == Kind::Lines {
        store.add(puzzle.clone())?;
        words.push(return_text(store.review(&puzzle.id, grade as u8, today)?));
    }
    Ok(Settled {
        text: words.join(" "),
        event,
    })
}

/// "It comes back tomorrow."
pub fn return_text(schedule: ReviewSchedule) -> String {
    match schedule.interval_days {
        0 | 1 => "It comes back tomorrow.".to_owned(),
        days => format!("It comes back in {days} days."),
    }
}

/// How many puzzles return today and how many wait for a first try.
pub fn waiting(due: &[TrainingItem], kind: Kind) -> (usize, usize) {
    let chosen = due.iter().filter(|item| kind.has(&item.puzzle));
    chosen.fold((0, 0), |(again, new), item| {
        if item.is_new() {
            (again, new + 1)
        } else {
            (again + 1, new)
        }
    })
}

pub fn waiting_text((again, new): (usize, usize)) -> String {
    match (again, new) {
        (0, 0) => "Nothing has to be repeated today.".to_owned(),
        (0, new) => format!("{new} new to try."),
        (again, 0) => format!("{again} to repeat today."),
        (again, new) => format!("{again} to repeat today, {new} new to try."),
    }
}

pub fn white_solves(puzzle: &Puzzle) -> bool {
    types::Board::from_fen(&puzzle.fen).is_ok_and(|board| board.side_to_move == types::Color::White)
}

/// How many of the moves are those of the solution.
pub fn matching(played: &[String], solution: &[String]) -> usize {
    played
        .iter()
        .zip(solution)
        .take_while(|(played, right)| played == right)
        .count()
}

/// The last move of the line, as it is written in a game.
pub fn san_of_last(fen: &str, line: &[String]) -> String {
    let before = line.len().saturating_sub(1);
    match (logic::board_at_ply(fen, line, before), line.last()) {
        (Ok(board), Some(uci)) => mujrim_study::pgn::uci_to_san(&board, uci),
        _ => String::new(),
    }
}

/// The moves that are left, as they are written in a game.
pub fn rest_of(puzzle: &Puzzle, from: usize) -> String {
    let Ok(mut board) = logic::board_at_ply(&puzzle.fen, &puzzle.solution, from) else {
        return String::new();
    };
    let mut words = Vec::new();
    for uci in &puzzle.solution[from..] {
        let san = mujrim_study::pgn::uci_to_san(&board, uci);
        if logic::apply_uci_move(&mut board, uci).is_err() {
            break;
        }
        words.push(san);
    }
    words.join(" ")
}

/// "Look at the knight on f3.", and its square, for the move after `at` moves of the solution.
pub fn hint_at(puzzle: &Puzzle, at: usize) -> Option<(String, types::Square)> {
    let uci = puzzle.solution.get(at)?;
    let mut board = logic::board_at_ply(&puzzle.fen, &puzzle.solution, at).ok()?;
    let from = logic::find_logged_move(&mut board, uci)?.from;
    let piece = board
        .piece_on(from)
        .map_or("piece", |(piece, _)| match piece {
            types::Piece::Pawn => "pawn",
            types::Piece::Knight => "knight",
            types::Piece::Bishop => "bishop",
            types::Piece::Rook => "rook",
            types::Piece::Queen => "queen",
            types::Piece::King => "king",
        });
    Some((format!("Look at the {piece} on {}.", &uci[..2]), from))
}

/// The puzzle to play one side of a line from memory. The other side's moves are given.
pub fn line_puzzle(fen: &str, moves: &[String], side: PrepSide) -> Result<Puzzle, String> {
    let start = types::Board::from_fen(fen)?;
    let own = match side {
        PrepSide::White => types::Color::White,
        PrepSide::Black => types::Color::Black,
    };
    // The line starts with a move of its own side.
    let first = usize::from(start.side_to_move != own);
    if moves.len() <= first {
        return Err(format!("This line has no move for {side} yet."));
    }
    let fen = logic::board_at_ply(fen, moves, first)?.to_fen();
    let solution = moves[first..].to_vec();
    let id = logic::fnv1a64(format!("{fen} {}", solution.join(" ")).as_bytes());
    Ok(Puzzle {
        id: format!("prep-{id:016x}"),
        fen,
        solution,
        themes: vec![OWN_LINE.to_owned()],
        rating: 1500,
    })
}

/// The puzzle to play a line of a course from memory.
pub fn course_puzzle(course: &Course, line: &CourseLine) -> Result<Puzzle, String> {
    let puzzle = line_puzzle(START_FEN, &line.moves, course.side)?;
    Ok(Puzzle {
        id: course.line_id(line),
        themes: vec![
            OWN_LINE.to_owned(),
            format!("{}: {}", course.title, line.name),
        ],
        ..puzzle
    })
}

/// The other line of the course that the last of these moves belongs to, if it leaves this one.
pub fn other_line(puzzle: &Puzzle, played: &[String]) -> Option<&'static CourseLine> {
    let (course, line) = courses::find_line(&puzzle.id)?;
    // A course may have become shorter since the puzzle was saved.
    let given = line.moves.len().checked_sub(puzzle.solution.len())?;
    let (last, before) = played.split_last()?;
    let all = [&line.moves[..given], before].concat();
    course.other_line(&all, last)
}

/// What a puzzle is about, in a word or two.
pub fn subject(puzzle: &Puzzle) -> String {
    let themes = puzzle
        .themes
        .iter()
        .map(String::as_str)
        .filter(|theme| *theme != OWN_LINE)
        .collect::<Vec<_>>()
        .join(", ");
    let mut letters = themes.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => "A line of yours".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(moves: &[&str]) -> Vec<String> {
        moves.iter().map(|uci| (*uci).to_owned()).collect()
    }

    #[test]
    fn black_learns_black_moves_from_the_black_side() {
        types::init();
        let moves = line(&["e2e4", "c7c5", "g1f3"]);
        let puzzle = line_puzzle(START_FEN, &moves, PrepSide::Black).expect("a line");
        assert_eq!(puzzle.solution, ["c7c5", "g1f3"]);
        assert!(!white_solves(&puzzle));
        assert!(puzzle.validate().is_ok());
        let error = line_puzzle(START_FEN, &moves[..1], PrepSide::Black).expect_err("too short");
        assert!(error.contains("Black"), "{error}");
    }

    #[test]
    fn a_line_that_became_shorter_is_no_trouble() {
        let (course, line) = courses::find_line("italian/The open centre").expect("a line");
        let puzzle = course_puzzle(course, line).expect("a puzzle");
        let mut longer = puzzle.clone();
        longer.solution.extend(line.moves.iter().cloned());
        let wrong = vec!["a2a3".to_owned()];
        assert!(other_line(&puzzle, &wrong).is_none());
        assert!(other_line(&longer, &wrong).is_none());
    }

    fn nothing_yet() -> (TrainingStore, Progress) {
        (
            collection().expect("a collection"),
            progress().expect("a log"),
        )
    }

    #[test]
    fn a_solved_puzzle_is_done_and_a_missed_one_comes_back() {
        let (mut store, mut progress) = nothing_yet();
        let pick = |store: &TrainingStore, progress: &Progress| {
            let tried = Tried { progress, store };
            let record = Choice::default().pick(&tried, progress.rating(), 7);
            record.expect("a puzzle").puzzle()
        };
        let first = pick(&store, &progress);
        assert!((1050..=1300).contains(&first.rating), "{}", first.rating);
        assert!(counts(&store, &progress, &first.id, 5));
        let solved = settle(
            &mut store,
            &mut progress,
            &first,
            Grade::Solved,
            Mode::Practice,
            5,
        )
        .expect("settled");
        assert!(solved.event.is_some());
        assert!(store.get(&first.id).is_none());
        assert!(!counts(&store, &progress, &first.id, 5));

        let second = pick(&store, &progress);
        assert_ne!(first.id, second.id);
        let missed = settle(
            &mut store,
            &mut progress,
            &second,
            Grade::Missed,
            Mode::Practice,
            5,
        )
        .expect("settled");
        assert!(
            missed.text.contains("comes back tomorrow"),
            "{}",
            missed.text
        );
        assert!(!counts(&store, &progress, &second.id, 5));
        assert!(counts(&store, &progress, &second.id, 6));
        let again = settle(
            &mut store,
            &mut progress,
            &second,
            Grade::Solved,
            Mode::Practice,
            6,
        )
        .expect("settled");
        assert_eq!(again.event, None, "the rating counts the first try only");
        assert_eq!(Standing::of(&progress, 5).solved_today, 1);
    }

    #[test]
    fn a_rare_wish_is_met_on_another_level() {
        let (store, progress) = nothing_yet();
        let tried = Tried {
            progress: &progress,
            store: &store,
        };
        let theme = Theme::named("mate in 1");
        let choice = Choice {
            theme,
            level: Level::Harder,
            ..Choice::default()
        };
        let found = choice.pick(&tried, 2900, 3).expect("a puzzle");
        assert_ne!(found.themes & theme.expect("a theme").bit(), 0);
    }

    #[test]
    fn a_rush_gets_harder_and_ends_with_the_third_mistake() {
        let (store, progress) = nothing_yet();
        let tried = Tried {
            progress: &progress,
            store: &store,
        };
        let mut rush = Rush::start(Mode::ThreeMinutes, Some(1), 1_000);
        let ratings = (0..30)
            .map(|seed| rush.next(&tried, seed).expect("a puzzle").rating)
            .collect::<Vec<_>>();
        assert!(ratings[0] < 600 && ratings[29] > 1700, "{ratings:?}");
        assert_eq!(rush.left_ms(61_000), Some(120_000));
        assert_eq!(rush.left_ms(999_000), Some(0));
        for solved in [true, false, true, false] {
            rush.answer(solved);
        }
        assert!(!rush.over);
        rush.answer(false);
        rush.answer(true);
        assert!(rush.over && rush.is_record());
        assert_eq!(rush.result(), "2 solved in 3 minutes");
        assert_eq!(Rush::start(Mode::Survival, None, 0).left_ms(5), None);
    }

    #[test]
    fn what_waits_is_said_in_words() {
        assert_eq!(waiting_text((0, 0)), "Nothing has to be repeated today.");
        assert_eq!(waiting_text((2, 0)), "2 to repeat today.");
        assert_eq!(waiting_text((0, 5)), "5 new to try.");
        assert_eq!(waiting_text((2, 5)), "2 to repeat today, 5 new to try.");
    }
}
