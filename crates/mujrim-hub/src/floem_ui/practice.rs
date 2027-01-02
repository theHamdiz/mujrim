//! Puzzles that come back until they are known, and lines to learn by heart.

use std::time::Duration;

use floem::prelude::*;
use mujrim_study::opening::{PrepSide, SavedLine};
use mujrim_study::progress::{Event, Mode};
use mujrim_study::puzzles::Record;
use mujrim_study::training::{Puzzle, ReviewSchedule};
use mujrim_study::training_store::TrainingItem;

use crate::app_core::background;
use crate::app_core::logic;
use crate::app_core::motion;
use crate::app_core::practice::{
    Choice, Grade, Known, Rush, Tried, hint_at, known, line_puzzle, matching, other_line, rest_of,
    san_of_last, settle,
};
use crate::app_core::rounds::{self, Set};
use crate::app_core::settings::{AfterMiss, Screen, StudyTab};
use crate::app_core::tournament_live::now_unix_ms;

use super::actions;
use super::courses;
use super::learn;
use super::openings;
use super::state::{AppHandles, AppState};

pub use crate::app_core::practice::{Kind, Standing, waiting, waiting_text, white_solves};

/// How long a wrong move stands on the board before it is taken back.
pub const REFUSED_FOR: Duration = Duration::from_millis(650);

/// How long a finished puzzle of a rush stays on the board.
const RUSH_PAUSE: Duration = Duration::from_millis(350);

/// Where somebody is with a puzzle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Solving,
    /// The move that was not the solution, until it is taken back.
    Wrong(String),
    /// A move of another line of the course stands on the board, until it is taken back.
    OtherLine,
    Solved,
    /// The answer was asked for.
    Shown,
}

/// Where the next puzzle is from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// One that was not tried, as chosen.
    #[default]
    New,
    /// One that returns.
    Again,
    Rush,
    /// A line of an opening course.
    Course,
    /// An own line, or an opening that somebody reads.
    Line,
    /// The next one of the set that is repeated.
    Set,
}

impl Source {
    /// The screen whose board it is solved on.
    const fn screen(self) -> Screen {
        match self {
            Self::Course | Self::Line => Screen::Repertoire,
            Self::New | Self::Again | Self::Rush | Self::Set => Screen::Learn,
        }
    }
}

#[derive(Clone, Copy)]
pub struct PracticeState {
    /// Which of the returning puzzles are given.
    pub kind: RwSignal<Kind>,
    /// Which new puzzles are given.
    pub choice: RwSignal<Choice>,
    pub source: RwSignal<Source>,
    pub standing: RwSignal<Standing>,
    /// The rush that is going on, or the last one until its result is put away.
    pub rush: RwSignal<Option<Rush>>,
    /// The puzzles that are solved round after round.
    pub set: RwSignal<Option<Set>>,
    /// When the puzzle on the board was given.
    given_ms: RwSignal<u64>,
    pub phase: RwSignal<Phase>,
    pub hint: RwSignal<String>,
    /// What became of the puzzle, and when it returns.
    pub verdict: RwSignal<String>,
    /// Whether this attempt counts already. Trying again does not change that.
    graded: RwSignal<bool>,
    /// Whether a hint was given.
    helped: RwSignal<bool>,
    /// The wrong moves of this attempt.
    misses: RwSignal<i32>,
    /// Whether the hint says that a move was wrong.
    pub scolds: RwSignal<bool>,
}

impl PracticeState {
    pub fn new(choice: Choice) -> Self {
        Self {
            kind: RwSignal::new(Kind::All),
            choice: RwSignal::new(choice),
            source: RwSignal::new(Source::New),
            standing: RwSignal::new(Standing::default()),
            rush: RwSignal::new(None),
            set: RwSignal::new(None),
            given_ms: RwSignal::new(0),
            phase: RwSignal::new(Phase::Solving),
            hint: RwSignal::new(String::new()),
            verdict: RwSignal::new(String::new()),
            graded: RwSignal::new(false),
            helped: RwSignal::new(false),
            misses: RwSignal::new(0),
            scolds: RwSignal::new(false),
        }
    }

    /// Whether puzzles are solved against the clock or until the third mistake right now.
    pub fn rushing(self) -> bool {
        self.rush
            .with(|rush| rush.as_ref().is_some_and(|rush| !rush.over))
    }

    fn rushing_untracked(self) -> bool {
        self.rush
            .with_untracked(|rush| rush.as_ref().is_some_and(|rush| !rush.over))
    }
}

/// Reads again how somebody stands.
pub fn refresh_standing(state: AppState, handles: &AppHandles) {
    if let Some(progress) = handles.progress.borrow().as_ref() {
        let standing = Standing::of(progress, logic::today_day());
        state.practice.standing.set(standing);
    }
}

/// Goes on with puzzles of this kind.
pub fn begin(state: AppState, handles: &AppHandles, source: Source) {
    leave(state);
    state.practice.source.set(source);
    next(state, handles);
}

/// Opens the next puzzle of the kind that is being solved.
pub fn next(state: AppState, handles: &AppHandles) {
    let source = state.practice.source.get_untracked();
    let state = state.open(source.screen());
    actions::refresh_training_due(state, handles);
    match source {
        Source::New => next_new(state, handles),
        Source::Again => next_again(state, handles, state.practice.kind.get_untracked()),
        Source::Line => next_again(state, handles, Kind::Lines),
        Source::Rush => next_in_rush(state, handles),
        Source::Set => next_in_set(state),
        Source::Course => {
            let id = state
                .board
                .active_puzzle
                .with_untracked(|item| item.as_ref().map(|item| item.puzzle.id.clone()));
            if let Some(id) = id {
                courses::go_on(state, handles, &id);
            }
        }
    }
}

/// One that fits the choice, to be used elsewhere.
pub fn sample(state: AppState, handles: &AppHandles) -> Option<Puzzle> {
    let choice = state.practice.choice.get_untracked();
    pick(handles, |tried, own| {
        choice.pick(tried, own, rand::random())
    })
    .map(|record| record.puzzle())
}

/// Takes a puzzle out of the bundled ones, given what was tried before.
fn pick<T>(handles: &AppHandles, pick: impl FnOnce(&Tried, u16) -> Option<T>) -> Option<T> {
    let (progress, store) = (handles.progress.borrow(), handles.training.borrow());
    let (progress, store) = (progress.as_ref()?, store.as_ref()?);
    pick(&Tried { progress, store }, progress.rating())
}

fn next_new(state: AppState, handles: &AppHandles) {
    let choice = state.practice.choice.get_untracked();
    let found = pick(handles, |tried, own| {
        choice.pick(tried, own, rand::random())
    });
    match found {
        Some(record) => open_new(state, &record),
        None => {
            leave(state);
            let text = "You have tried every puzzle of this kind. Choose another theme or opening.";
            state.practice.verdict.set(text.to_owned());
        }
    }
}

fn open_new(state: AppState, record: &Record) {
    open(state, untried(record.puzzle()));
}

pub fn untried(puzzle: Puzzle) -> TrainingItem {
    TrainingItem {
        puzzle,
        schedule: ReviewSchedule::default(),
    }
}

/// The first puzzle that returns, or the one after the puzzle on the board.
fn next_again(state: AppState, handles: &AppHandles, kind: Kind) {
    let now = state
        .board
        .active_puzzle
        .with_untracked(|item| item.as_ref().map(|item| item.puzzle.id.clone()));
    let next = state.training_due.with_untracked(|due| {
        let ids = due
            .iter()
            .filter(|item| kind.has(&item.puzzle))
            .map(|item| &item.puzzle.id)
            .collect::<Vec<_>>();
        let after = ids
            .iter()
            .position(|id| Some(*id) == now.as_ref())
            .map_or(0, |at| at + 1);
        ids.get(after)
            .or_else(|| ids.first())
            .map(|id| (*id).clone())
    });
    match next {
        Some(id) => start_again(state, handles, &id, state.practice.source.get_untracked()),
        None if state.board.screen == Screen::Repertoire => {
            openings::back(state, handles);
            let text = "That was the last line for today.";
            state.board.status.set(text.to_owned());
        }
        None => {
            leave(state);
            let text = if kind == Kind::All {
                "That was the last one for today."
            } else {
                "That was the last one of this kind for today."
            };
            state.practice.verdict.set(text.to_owned());
        }
    }
}

pub fn start_rush(state: AppState, handles: &AppHandles, mode: Mode) {
    let best = handles
        .progress
        .borrow()
        .as_ref()
        .and_then(|progress| progress.best(mode));
    let now = now_unix_ms();
    state.clock_now_ms.set(now);
    state.practice.rush.set(Some(Rush::start(mode, best, now)));
    begin(state, handles, Source::Rush);
}

fn next_in_rush(state: AppState, handles: &AppHandles) {
    let found = state
        .practice
        .rush
        .try_update(|rush| {
            let rush = rush.as_mut()?;
            pick(handles, |tried, _| rush.next(tried, rand::random()))
        })
        .flatten();
    match found {
        Some(record) => open_new(state, &record),
        None => end_rush(state, handles),
    }
}

/// Ends the rush when its time is up.
pub fn watch_rush(state: AppState, handles: &AppHandles) {
    let late = state.practice.rush.with_untracked(|rush| {
        rush.as_ref().is_some_and(|rush| {
            !rush.over && rush.left_ms(state.clock_now_ms.get_untracked()) == Some(0)
        })
    });
    if late {
        end_rush(state, handles);
    }
}

/// Stops the rush and keeps its result.
pub fn end_rush(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Learn);
    let ended = state
        .practice
        .rush
        .try_update(|rush| {
            let rush = rush.as_mut()?;
            rush.over = true;
            Some(Event::Rush {
                day: logic::today_day(),
                mode: rush.mode,
                solved: rush.solved,
            })
        })
        .flatten();
    if let Some(event) = ended {
        if let Some(progress) = handles.progress.borrow_mut().as_mut() {
            progress.add(&event);
        }
        write_down(handles, event);
    }
    leave(state);
    refresh_standing(state, handles);
}

/// Shows that the puzzle is over and goes on to the next one a moment later.
fn go_on_in_rush(state: AppState, handles: &AppHandles, solved: bool) {
    let over = state
        .practice
        .rush
        .try_update(|rush| {
            rush.as_mut().is_none_or(|rush| {
                rush.answer(solved);
                rush.over
            })
        })
        .unwrap_or(true);
    let done = state
        .board
        .active_puzzle
        .with_untracked(|item| item.as_ref().map(|item| item.puzzle.id.clone()));
    let handles = handles.clone();
    Timer::after(RUSH_PAUSE, move || {
        let same = state
            .board
            .active_puzzle
            .with_untracked(|item| item.as_ref().map(|item| &item.puzzle.id) == done.as_ref());
        if !same || state.practice.source.get_untracked() != Source::Rush {
            return;
        }
        if over {
            end_rush(state, &handles);
        } else if state.practice.rushing_untracked() {
            next(state, &handles);
        }
    });
}

/// Reads the set that was left.
pub fn refresh_set(state: AppState, handles: &AppHandles) {
    if state.practice.set.with_untracked(Option::is_none) {
        handles.later(rounds::load, move |set| state.practice.set.set(set));
    }
}

/// Chooses new puzzles to repeat and begins with them.
pub fn new_set(state: AppState, handles: &AppHandles, size: usize) {
    let set = pick(handles, |tried, own| {
        Some(Set::choose(size, tried, own, rand::random()))
    });
    state.practice.set.set(set.filter(|set| set.size() > 0));
    begin(state, handles, Source::Set);
}

fn next_in_set(state: AppState) {
    let next = state
        .practice
        .set
        .with_untracked(|set| set.as_ref().and_then(Set::next));
    match next {
        Some(puzzle) => open(state, untried(puzzle)),
        None => leave(state),
    }
}

/// Enters an answer of the set. A solved puzzle makes room for the next one by itself.
fn grade_in_set(state: AppState, handles: &AppHandles, solved: bool) {
    let practice = state.practice;
    let took = now_unix_ms().saturating_sub(practice.given_ms.get_untracked());
    let Some((set, round)) = practice
        .set
        .try_update(|set| {
            let set = set.as_mut()?;
            let round = set.answer(solved, Duration::from_millis(took), logic::today_day());
            Some((set.clone(), round))
        })
        .flatten()
    else {
        return;
    };
    practice.verdict.set(match round {
        Some(_) => set.last().unwrap_or_default(),
        None => set.place(),
    });
    handles.later(
        move || rounds::save(&set),
        move |saved| {
            if let Err(error) = saved {
                practice
                    .verdict
                    .set(format!("The set could not be saved: {error}"));
            }
        },
    );
    if !solved {
        return;
    }
    let id = move || {
        state
            .board
            .active_puzzle
            .with_untracked(|item| item.as_ref().map(|item| item.puzzle.id.clone()))
    };
    let done = id();
    let handles = handles.clone();
    Timer::after(RUSH_PAUSE, move || {
        let same = id() == done
            && practice.source.get_untracked() == Source::Set
            && practice.phase.get_untracked() == Phase::Solved;
        if !same {
            return;
        }
        if round.is_some() {
            let said = practice.verdict.get_untracked();
            leave(state);
            practice.verdict.set(said);
        } else {
            next(state, &handles);
        }
    });
}

fn write_down(handles: &AppHandles, event: Event) {
    let path = handles
        .progress
        .borrow()
        .as_ref()
        .map(|progress| progress.path().to_owned());
    if let Some(path) = path {
        background::later(move || {
            // The window goes on with what it has in memory, and the next line tries again.
            let _ = mujrim_study::progress::write(&path, &event);
        });
    }
}

/// Opens a puzzle of the collection.
pub fn start(state: AppState, handles: &AppHandles, id: &str) {
    start_again(state.on(Screen::Learn), handles, id, Source::Again);
}

fn start_again(state: AppState, handles: &AppHandles, id: &str, source: Source) {
    let item = handles
        .training
        .borrow()
        .as_ref()
        .and_then(|store| store.get(id).cloned());
    let Some(item) = item else {
        let text = "This puzzle is no longer in the collection. Choose another one.";
        state.practice.verdict.set(text.to_owned());
        return;
    };
    start_with(state, item, source);
}

pub fn start_with(state: AppState, item: TrainingItem, source: Source) {
    state.practice.source.set(source);
    open(state.on(source.screen()), item);
}

fn open(state: AppState, item: TrainingItem) {
    let screen = state.board.screen;
    // There is one puzzle at a time, on whichever of the boards.
    for other in [Screen::Learn, Screen::Repertoire] {
        if other != screen {
            state.on(other).board.active_puzzle.set(None);
        }
    }
    if state.practice.source.get_untracked() != Source::Rush && state.practice.rushing_untracked() {
        state.practice.rush.set(None);
    }
    state.board.active_puzzle.set(Some(item));
    state.practice.graded.set(false);
    state.practice.helped.set(false);
    state.practice.given_ms.set(now_unix_ms());
    state.practice.phase.set(Phase::Solving);
    again(state);
    if screen == Screen::Learn {
        learn::set_tab(state, StudyTab::Learn);
    }
    state.screen.set(screen);
}

/// Puts the puzzle on the board from its start.
pub fn again(state: AppState) {
    let Some(item) = state.board.active_puzzle.get_untracked() else {
        return;
    };
    let practice = state.practice;
    practice.misses.set(0);
    practice.scolds.set(false);
    match state
        .board
        .show_line(item.puzzle.fen.clone(), Vec::new(), 0)
    {
        Ok(()) => {
            state.board.face(white_solves(&item.puzzle));
            state.board.status.set(String::new());
            practice.phase.set(Phase::Solving);
            practice.hint.set(String::new());
            practice.verdict.set(String::new());
        }
        Err(error) => {
            state.board.active_puzzle.set(None);
            practice
                .verdict
                .set(format!("This puzzle cannot be shown: {error}"));
        }
    }
}

/// Back to the list of puzzles.
pub fn leave(state: AppState) {
    state.board.active_puzzle.set(None);
    state.practice.phase.set(Phase::Solving);
    state.board.refused.set(None);
    state.practice.hint.set(String::new());
    state.practice.verdict.set(String::new());
}

/// Whether the page with the puzzle is open. The other pages of Learn use the same board.
fn has_board(state: AppState) -> bool {
    match state.board.screen {
        Screen::Learn => state.settings.with(|settings| settings.study_page()) == StudyTab::Learn,
        screen => screen == Screen::Repertoire,
    }
}

/// Whether there is a puzzle on the board that is still to be solved.
pub fn is_open(state: AppState) -> bool {
    has_board(state)
        && state.board.active_puzzle.with(Option::is_some)
        && (state.practice.rushing()
            || !matches!(state.practice.phase.get(), Phase::Solved | Phase::Shown))
}

/// Whether the board takes no moves because a wrong one is about to go back.
pub fn waits(state: AppState) -> bool {
    state.board.screen.is_for_practice()
        && (state.board.refused.with_untracked(Option::is_some)
            || state.board.active_puzzle.with_untracked(Option::is_some)
                && state.practice.phase.get_untracked() == Phase::OtherLine
                && Effect::untrack(|| has_board(state)))
}

/// What comes after a move that was taken back.
enum Then {
    /// These words, and the same puzzle.
    TryAgain(String),
    Answer,
    NextPuzzle,
}

/// What follows the wrong move that was just made.
fn after_miss(state: AppState, san: &str) -> Then {
    let practice = state.practice;
    practice.misses.update(|misses| *misses += 1);
    let (after, tries) = state
        .settings
        .with_untracked(|settings| (settings.after_miss, settings.puzzle_tries));
    // A line is to be known by heart, so it is not left at a mistake.
    let is_line = matches!(
        practice.source.get_untracked(),
        Source::Course | Source::Line
    );
    if after == AfterMiss::NextPuzzle && !is_line {
        return Then::NextPuzzle;
    }
    match tries - practice.misses.get_untracked() {
        ..=0 => Then::Answer,
        1 => Then::TryAgain(format!("{san} is not the move. One more try.")),
        left => Then::TryAgain(format!("{san} is not the move. {left} more tries.")),
    }
}

/// Takes the wrong move back once it was seen, and goes on.
fn take_back_soon(state: AppState, handles: &AppHandles, then: Then) {
    let practice = state.practice;
    let now = move || {
        let item = state.board.active_puzzle.get_untracked();
        (
            item.map(|item| item.puzzle.id),
            practice.misses.get_untracked(),
            practice.phase.get_untracked(),
        )
    };
    let wrong = now();
    let handles = handles.clone();
    Timer::after(REFUSED_FOR, move || {
        // Whoever has gone on meanwhile is left alone.
        if now() != wrong || !Effect::untrack(|| has_board(state)) {
            return;
        }
        actions::take_back_last(state, &handles);
        match then {
            Then::TryAgain(words) => {
                practice.scolds.set(practice.misses.get_untracked() > 0);
                practice.hint.set(words);
                practice.phase.set(Phase::Solving);
            }
            Then::Answer => show_answer(state, &handles),
            Then::NextPuzzle => {
                Timer::after(RUSH_PAUSE, move || {
                    if now() == wrong && Effect::untrack(|| has_board(state)) {
                        next(state, &handles);
                    }
                });
            }
        }
    });
}

/// Judges the move that was just played on the board.
pub fn played(state: AppState, handles: &AppHandles) {
    let practice = state.practice;
    let Some(item) = state.board.active_puzzle.get_untracked() else {
        return;
    };
    if practice.phase.get_untracked() != Phase::Solving || !Effect::untrack(|| has_board(state)) {
        return;
    }
    practice.hint.set(String::new());
    practice.scolds.set(false);
    state.board.explain_marks.set(Vec::new());
    let solution = &item.puzzle.solution;
    let line = state.board.move_log.get_untracked();
    let right = matching(&line, solution);
    let mated = state.board.game.with_untracked(|game| {
        game.as_ref()
            .is_some_and(|game| game.board.clone().is_checkmate())
    });
    if right < line.len() && !mated {
        let san = san_of_last(&item.puzzle.fen, &line);
        if let Some(other) = other_line(&item.puzzle, &line) {
            let text = format!(
                "{san} belongs to “{}”. This line goes on differently.",
                other.name
            );
            practice.phase.set(Phase::OtherLine);
            take_back_soon(state, handles, Then::TryAgain(text));
            return;
        }
        actions::refuse_last_move(state, handles);
        practice.phase.set(Phase::Wrong(san.clone()));
        grade(state, handles, &item, Grade::Missed);
        if practice.rushing_untracked() {
            go_on_in_rush(state, handles, false);
        } else {
            take_back_soon(state, handles, after_miss(state, &san));
        }
        return;
    }
    if !mated && let Some(reply) = solution.get(right) {
        answer(state, handles, reply);
    }
    if mated || state.board.move_log.with_untracked(Vec::len) >= solution.len() {
        practice.phase.set(Phase::Solved);
        let grade_of = if practice.helped.get_untracked() {
            Grade::WithHint
        } else {
            Grade::Solved
        };
        grade(state, handles, &item, grade_of);
        if practice.rushing_untracked() {
            go_on_in_rush(state, handles, true);
        }
    }
}

/// Plays the opponent's move of the solution.
pub fn answer(state: AppState, handles: &AppHandles, uci: &str) {
    let Some(mut game) = state.board.game.get_untracked() else {
        return;
    };
    let Ok(mv) = logic::apply_uci_move(&mut game.board, uci) else {
        return;
    };
    let captured = mv.is_capture();
    let check = game.board.is_in_check(game.board.side_to_move);
    game.last_move_squares = crate::app_core::motion::touched(mv);
    game.deselect();
    let slide = motion::move_slide_after(&game.board, mv);
    state.board.append(uci.to_owned());
    state.board.game.set(Some(game));
    actions::show_slide(state, handles, slide);
    actions::play_move_sfx(state, handles, mv, captured, check);
}

fn grade(state: AppState, handles: &AppHandles, item: &TrainingItem, grade: Grade) {
    let practice = state.practice;
    if practice.graded.get_untracked() {
        return;
    }
    practice.graded.set(true);
    if practice.source.get_untracked() == Source::Set {
        grade_in_set(state, handles, grade == Grade::Solved);
        return;
    }
    let mode = practice.rush.with_untracked(|rush| {
        rush.as_ref()
            .filter(|rush| !rush.over)
            .map_or(Mode::Practice, |rush| rush.mode)
    });
    let settled = match (
        handles.training.borrow_mut().as_mut(),
        handles.progress.borrow_mut().as_mut(),
    ) {
        (Some(store), Some(progress)) => settle(
            store,
            progress,
            &item.puzzle,
            grade,
            mode,
            logic::today_day(),
        ),
        _ => Err("the collection could not be opened".to_owned()),
    };
    practice.verdict.set(match settled {
        Ok(settled) => {
            if let Some(event) = settled.event {
                write_down(handles, event);
            }
            settled.text
        }
        Err(error) => format!("Your result could not be saved: {error}."),
    });
    actions::refresh_training_due(state, handles);
    refresh_standing(state, handles);
    courses::refresh(state, handles);
}

/// Names the piece to move and marks it.
pub fn hint(state: AppState) {
    if waits(state) {
        return;
    }
    let Some(item) = state.board.active_puzzle.get_untracked() else {
        return;
    };
    let at = state.board.shown_ply();
    let Some((text, from)) = hint_at(&item.puzzle, at) else {
        return;
    };
    state.practice.hint.set(text);
    state.practice.scolds.set(false);
    state.practice.helped.set(true);
    state.board.explain_marks.set(vec![from]);
}

/// Plays the solution on the board, to be stepped through.
pub fn show_answer(state: AppState, handles: &AppHandles) {
    let Some(item) = state.board.active_puzzle.get_untracked() else {
        return;
    };
    let solution = item.puzzle.solution.clone();
    let right = state
        .board
        .move_log
        .with_untracked(|line| matching(line, &solution));
    let words = rest_of(&item.puzzle, right);
    let shown = (right + 1).min(solution.len());
    if let Err(error) = state
        .board
        .show_line(item.puzzle.fen.clone(), solution, shown)
    {
        state.practice.verdict.set(error);
        return;
    }
    state.board.face(white_solves(&item.puzzle));
    actions::view_ply(state, handles, shown);
    state.board.status.set(String::new());
    state.practice.phase.set(Phase::Shown);
    state.practice.scolds.set(false);
    state.practice.hint.set(words);
    grade(state, handles, &item, Grade::Missed);
}

/// How well an own line is known.
pub fn known_line(handles: &AppHandles, line: &SavedLine) -> Known {
    let training = handles.training.borrow();
    let puzzle = line_puzzle(&line.initial_fen, &line.moves, line.side);
    match (training.as_ref(), puzzle) {
        (Some(store), Ok(puzzle)) => known(store, &puzzle.id, logic::today_day()),
        _ => Known::New,
    }
}

/// Adds a line to the ones to learn by heart, for the side that `side` plays, and starts it.
pub fn drill(
    state: AppState,
    handles: &AppHandles,
    fen: &str,
    moves: &[String],
    side: PrepSide,
) -> Result<(), String> {
    let puzzle = line_puzzle(fen, moves, side)?;
    let id = puzzle.id.clone();
    handles
        .training
        .borrow_mut()
        .as_mut()
        .ok_or_else(|| "The puzzle collection could not be opened.".to_owned())?
        .add(puzzle)?;
    actions::refresh_training_due(state, handles);
    start_again(state, handles, &id, Source::Line);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floem_ui::harness::TestApp;
    use mujrim_study::opening::START_FEN;

    fn line(moves: &[&str]) -> Vec<String> {
        moves.iter().map(|uci| (*uci).to_owned()).collect()
    }

    /// 1. e4 e5 2. Bc4 Nc6 3. Qh5 Nf6 4. Qxf7#, to be played by White.
    fn drilling() -> (TestApp, AppState) {
        let mut app = TestApp::open();
        app.click("Repertoire");
        let state = app.state.on(Screen::Repertoire);
        let moves = line(&["e2e4", "e7e5", "f1c4", "b8c6", "d1h5", "g8f6", "h5f7"]);
        drill(state, &app.handles, START_FEN, &moves, PrepSide::White).expect("a line");
        app.settle();
        (app, state)
    }

    fn stored(app: &TestApp, id: &str) -> TrainingItem {
        let training = app.handles.training.borrow();
        let store = training.as_ref().expect("a store");
        store.get(id).expect("the puzzle").clone()
    }

    #[test]
    fn a_puzzle_answers_itself_and_is_solved_at_its_end() {
        let (mut app, state) = drilling();
        assert!(app.shows("White to move"));
        app.play("e2e4");
        assert_eq!(
            state.board.move_log.get_untracked(),
            ["e2e4", "e7e5"],
            "the opponent answers"
        );
        app.play("f1c4");
        app.play("d1h5");
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solving);
        app.play("h5f7");
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solved);
        assert!(app.shows("It comes back tomorrow."));
        let id = state.board.active_puzzle.get_untracked().expect("a puzzle");
        assert_eq!(stored(&app, &id.puzzle.id).schedule.repetitions, 1);
        app.click("Next line");
        assert!(state.board.active_puzzle.with_untracked(Option::is_none));
        assert!(app.shows("That was the last line for today."));
    }

    #[test]
    fn a_set_is_solved_round_after_round() {
        let mut app = TestApp::open();
        app.click("Learn");
        let state = app.state.on(Screen::Learn);
        new_set(state, &app.handles, 2);
        app.settle();
        let solution = || {
            state
                .board
                .active_puzzle
                .get_untracked()
                .expect("one")
                .puzzle
        };
        let first = solution();
        assert!(app.shows("Round 1: 0 of 2."));
        for own in first.solution.iter().step_by(2) {
            app.play(own);
        }
        // The next one comes by itself.
        let second = solution();
        assert_ne!(first.id, second.id);
        assert!(!app.offers("Skip"));
        app.click("Show the answer");
        assert!(!app.offers("Skip"));
        app.click("Next puzzle");
        assert_eq!(solution().id, first.id);
        app.click("All puzzles");
        let kept = state.practice.set.get_untracked().expect("a set");
        assert_eq!((kept.rounds.len(), kept.rounds[0].solved), (1, 1));
        assert_eq!(rounds::load(), Some(kept));
        // A set with times goes only after a question.
        let over = app.find("New puzzles").expect("the page");
        app.scroll_to(over, "20 new");
        app.click("20 new");
        app.click("Keep it");
        assert_eq!(
            state
                .practice
                .set
                .with_untracked(|set| set.as_ref().map(Set::size)),
            Some(2)
        );
    }

    #[test]
    fn a_puzzle_can_end_with_a_new_piece() {
        for (start, own) in [
            ("7k/P7/8/8/8/8/8/K7 w - - 0 1", ["a7a8r", "a8a7"]),
            ("k7/7p/8/8/8/8/p6K/8 b - - 0 1", ["a2a1n", "a1b3"]),
        ] {
            let mut app = TestApp::open();
            app.click("Repertoire");
            let state = app.state.on(Screen::Repertoire);
            let side = if own[0].starts_with("a7") {
                PrepSide::White
            } else {
                PrepSide::Black
            };
            let reply = if side == PrepSide::White {
                "h8g7"
            } else {
                "h2g2"
            };
            let moves = line(&[own[0], reply, own[1]]);
            drill(state, &app.handles, start, &moves, side).expect("a line");
            app.settle();
            app.play(own[0]);
            assert_eq!(state.board.move_log.get_untracked(), [own[0], reply]);
            app.play(own[1]);
            assert_eq!(state.practice.phase.get_untracked(), Phase::Solved);
        }
    }

    #[test]
    fn a_puzzle_shows_no_threats_and_leaves_the_board_where_it_is() {
        let mut app = TestApp::open();
        app.click("Repertoire");
        let state = app.state.on(Screen::Repertoire);
        let moves = line(&["e2e4", "d7d5", "b1c3"]);
        drill(state, &app.handles, START_FEN, &moves, PrepSide::White).expect("a line");
        app.settle();
        // Colours of a square of a piece that can be taken, with and without the marks.
        let marks = |app: &mut TestApp, square: &str| {
            [true, false].map(|on| {
                let settings = state.settings;
                settings.update(|settings| settings.show_threats = on);
                app.settle();
                // Beside the piece and the coordinates.
                let at = app.square(square);
                let half = state.board.geom.get_untracked().square() / 2.0;
                app.color_at(at + floem::kurbo::Vec2::new(half * 0.9, 0.0))
            })
        };
        app.play("e2e4");
        let (board, corner) = (app.boards(), app.square("a1"));
        let [with, without] = marks(&mut app, "e4");
        assert_eq!(with, without, "a hint while the puzzle is open");
        app.play("b1c3");
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solved);
        let [with, without] = marks(&mut app, "d5");
        assert_ne!(with, without, "the marks are back after the puzzle");
        assert_eq!(app.square("a1"), corner, "the score bar moved the board");
        assert!(app.boards().iter().any(|size| board.contains(size)));
    }

    fn taken_back(app: &mut TestApp) {
        app.window.advance_clock(REFUSED_FOR);
        app.settle();
    }

    #[test]
    fn a_wrong_move_is_marked_and_goes_back() {
        let (mut app, state) = drilling();
        app.play("e2e4");
        app.play("g1f3");
        assert_eq!(state.board.refused.get_untracked(), "f3".parse().ok());
        assert_eq!(
            state.practice.phase.get_untracked(),
            Phase::Wrong("Nf3".to_owned())
        );
        assert!(app.shows("Nf3 is not the move."));
        // Until then the board takes no other move.
        app.click_at(app.square("f1"));
        let selected = || {
            let game = state.board.game.get_untracked();
            game.and_then(|game| game.selected_square)
        };
        assert_eq!(selected(), None);
        taken_back(&mut app);
        assert_eq!(state.board.move_log.get_untracked(), ["e2e4", "e7e5"]);
        assert_eq!(state.board.refused.get_untracked(), None);
        assert!(app.shows("Nf3 is not the move. 2 more tries."));
        for uci in ["f1c4", "d1h5", "h5f7"] {
            app.play(uci);
        }
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solved);
        let id = state.board.active_puzzle.get_untracked().expect("a puzzle");
        assert_eq!(
            stored(&app, &id.puzzle.id).schedule.repetitions,
            0,
            "the first try counts"
        );
    }

    #[test]
    fn the_answer_is_shown_when_the_tries_are_used_up() {
        for tries in [1, 2] {
            let (mut app, state) = drilling();
            actions::update_settings(app.state, |settings| settings.puzzle_tries = tries);
            app.play("e2e4");
            for left in (0..tries).rev() {
                assert_eq!(state.practice.phase.get_untracked(), Phase::Solving);
                app.play("g1f3");
                taken_back(&mut app);
                assert_eq!(app.shows("One more try."), left == 1);
            }
            assert_eq!(state.practice.phase.get_untracked(), Phase::Shown);
            assert!(app.shows("Bc4 Nc6 Qh5 Nf6 Qxf7#"), "{:?}", app.texts());
            app.click("Once more");
            app.play("g1f3");
            taken_back(&mut app);
            let again = tries > 1;
            assert_eq!(
                state.practice.phase.get_untracked() == Phase::Solving,
                again
            );
        }
    }

    #[test]
    fn a_wrong_move_can_lead_to_the_next_puzzle() {
        let mut app = TestApp::open();
        actions::update_settings(app.state, |settings| {
            settings.after_miss = AfterMiss::NextPuzzle;
        });
        app.click("Learn");
        let state = app.state.on(Screen::Learn);
        app.click("Start");
        plain_rush(&mut app, state);
        let first = state.board.active_puzzle.get_untracked().expect("a puzzle");
        answer_it(&mut app, state, false);
        taken_back(&mut app);
        let second = state.board.active_puzzle.get_untracked().expect("a puzzle");
        assert_ne!(first.puzzle.id, second.puzzle.id);
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solving);
        assert_eq!(stored(&app, &first.puzzle.id).schedule.repetitions, 0);
    }

    #[test]
    fn help_goes_from_a_hint_to_the_answer() {
        let (mut app, state) = drilling();
        assert!(!actions::shows_engine_help(state));
        app.click("Hint");
        assert!(app.shows("Look at the pawn on e2."));
        app.click("Show the answer");
        assert_eq!(state.practice.phase.get_untracked(), Phase::Shown);
        assert!(app.shows("e4 e5 Bc4 Nc6 Qh5 Nf6 Qxf7#"));
        assert_eq!(state.board.shown_ply(), 1);
        assert!(actions::shows_engine_help(state));
        app.click("Once more");
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solving);
        assert!(state.board.move_log.with_untracked(Vec::is_empty));
    }

    #[test]
    fn another_mate_is_as_good() {
        let mut app = TestApp::open();
        app.click("Learn");
        let state = app.state.on(Screen::Learn);
        let puzzle = Puzzle {
            id: "two-mates".to_owned(),
            fen: "7k/R7/1R6/2R5/8/8/8/K7 w - - 0 1".to_owned(),
            solution: line(&["b6b8"]),
            themes: vec!["mate in 1".to_owned()],
            rating: 600,
        };
        app.handles
            .training
            .borrow_mut()
            .as_mut()
            .expect("a store")
            .add(puzzle)
            .expect("a puzzle");
        start(state, &app.handles, "two-mates");
        app.settle();
        app.play("b6h6");
        // The rook on h6 can be neither taken nor blocked, yet g8 is free.
        assert_eq!(
            state.practice.phase.get_untracked(),
            Phase::Wrong("Rh6+".to_owned())
        );
        taken_back(&mut app);
        app.play("c5c8");
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solved);
    }

    /// Plays the whole solution of the puzzle on the board, or a wrong move.
    fn answer_it(app: &mut TestApp, state: AppState, right: bool) {
        let item = state.board.active_puzzle.get_untracked().expect("a puzzle");
        if !right {
            let board = types::Board::from_fen(&item.puzzle.fen).expect("a position");
            let legal = board.clone().generate_legal_moves();
            let wrong = legal.iter().map(|mv| mv.to_uci()).find(|uci| {
                let mut after = board.clone();
                let quiet = logic::apply_uci_move(&mut after, uci).is_ok();
                quiet && *uci != item.puzzle.solution[0] && uci.len() == 4 && !after.is_checkmate()
            });
            app.play(&wrong.expect("another move"));
            return;
        }
        for uci in item.puzzle.solution.iter().step_by(2) {
            app.play(&uci[..4]);
        }
    }

    /// Puzzles without a promotion, which would ask for a piece.
    fn plain_rush(app: &mut TestApp, state: AppState) {
        let promotes = |state: AppState| {
            state.board.active_puzzle.with_untracked(|item| {
                item.as_ref()
                    .is_some_and(|item| item.puzzle.solution.iter().any(|uci| uci.len() > 4))
            })
        };
        while promotes(state) {
            next(state, &app.handles);
            app.settle();
        }
    }

    #[test]
    fn new_puzzles_change_the_rating_and_only_missed_ones_return() {
        let mut app = TestApp::open();
        app.click("Learn");
        let state = app.state.on(Screen::Learn);
        assert!(app.shows("Solve one to begin."));
        app.click("Start");
        plain_rush(&mut app, state);
        answer_it(&mut app, state, true);
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solved);
        assert!(state.training_due.with_untracked(Vec::is_empty));
        let first = state.board.active_puzzle.get_untracked().expect("a puzzle");
        app.click("Next puzzle");
        plain_rush(&mut app, state);
        let second = state.board.active_puzzle.get_untracked().expect("a puzzle");
        assert_ne!(first.puzzle.id, second.puzzle.id);
        answer_it(&mut app, state, false);
        assert!(app.shows("It comes back tomorrow."));
        assert_eq!(stored(&app, &second.puzzle.id).schedule.repetitions, 0);
        app.click("All puzzles");
        assert!(app.shows("1 solved today."));
        drop(app);
        let app = TestApp::open();
        let standing = app.state.practice.standing.get_untracked();
        assert_eq!(standing.solved_today, 1, "it was written down");
    }

    #[test]
    fn a_rush_goes_on_by_itself_until_the_third_mistake() {
        let mut app = TestApp::open();
        app.click("Learn");
        let state = app.state.on(Screen::Learn);
        app.click("Survival");
        for right in [true, false, false, true, false] {
            plain_rush(&mut app, state);
            assert!(app.shows("Stop"));
            assert!(!app.offers("Hint"));
            answer_it(&mut app, state, right);
            app.settle();
        }
        assert!(app.shows("2 solved"));
        assert!(app.shows("Your best so far."));
        assert!(state.board.active_puzzle.with_untracked(Option::is_none));
        let best = state.practice.standing.get_untracked().best;
        assert_eq!(best, [None, None, Some(2)]);
    }

    #[test]
    fn a_rush_ends_with_its_time() {
        let mut app = TestApp::open();
        app.click("Learn");
        let state = app.state.on(Screen::Learn);
        app.click("3 minutes");
        assert!(state.practice.rushing());
        state
            .clock_now_ms
            .set(now_unix_ms() + Duration::from_secs(181).as_millis() as u64);
        watch_rush(state, &app.handles);
        app.settle();
        assert!(!state.practice.rushing());
        assert!(app.shows("0 solved in 3 minutes"));
        app.click("Hide");
        assert!(!app.shows("0 solved in 3 minutes"));
    }

    #[test]
    fn an_answer_is_given_at_the_end_of_the_line_only() {
        use floem::ui_events::keyboard::{Code, NamedKey};
        let (mut app, state) = drilling();
        app.play("e2e4");
        app.press(NamedKey::ArrowUp, Code::ArrowUp);
        app.play("d2d4");
        assert_eq!(state.board.move_log.get_untracked(), ["e2e4", "e7e5"]);
        assert_eq!(state.practice.phase.get_untracked(), Phase::Solving);
        assert!(app.shows("Go to the last move to play on."));
        app.press(NamedKey::ArrowDown, Code::ArrowDown);
        app.play("f1c4");
        assert_eq!(state.board.move_log.with_untracked(Vec::len), 4);
    }

    #[test]
    fn a_wrong_move_goes_back_on_no_other_page() {
        let mut app = TestApp::open();
        app.click("Learn");
        let state = app.state.on(Screen::Learn);
        app.click("Start");
        answer_it(&mut app, state, false);
        assert!(state.board.refused.with_untracked(Option::is_some));
        app.click("Studies");
        assert!(state.board.refused.with_untracked(Option::is_none));
        assert!(!waits(state));
        let moves = line(&["e2e4"]);
        let shown = state
            .board
            .show_line(START_FEN.to_owned(), moves.clone(), 1);
        shown.expect("a line");
        taken_back(&mut app);
        assert_eq!(state.board.move_log.get_untracked(), moves);
    }
}
