//! Opening courses: reading a line with its notes, then playing it from memory.

use std::collections::HashMap;

use floem::prelude::*;
use mujrim_study::courses::{self, Course, CourseLine};
use mujrim_study::lessons::Lesson;
use mujrim_study::opening::PrepSide;
use mujrim_study::puzzles;

use crate::app_core::logic;
use crate::app_core::practice::{Choice, Known, known};
use crate::app_core::settings::{RepertoireTab, Screen};

use super::practice::{self, Source};
use super::state::{AppHandles, AppState};
use super::{actions, openings};

#[derive(Clone, Copy)]
pub struct CourseState {
    pub open: RwSignal<Option<&'static Course>>,
    /// The lines that were tried, by their id.
    pub known: RwSignal<HashMap<String, Known>>,
}

impl CourseState {
    pub fn new() -> Self {
        Self {
            open: RwSignal::new(None),
            known: RwSignal::new(HashMap::new()),
        }
    }

    pub fn of(self, id: &str) -> Known {
        self.known
            .with(|known| known.get(id).copied().unwrap_or_default())
    }

    /// How many lines of the course are known by heart.
    pub fn learned(self, course: &Course) -> usize {
        let ids = course.lines.iter().map(|line| course.line_id(line));
        ids.filter(|id| self.of(id).is_learned()).count()
    }
}

/// Reads again which lines are known.
pub fn refresh(state: AppState, handles: &AppHandles) {
    let today = logic::today_day();
    let training = handles.training.borrow();
    let Some(store) = training.as_ref() else {
        return;
    };
    let tried = courses::all().iter().flat_map(|course| {
        course.lines.iter().filter_map(|line| {
            let id = course.line_id(line);
            let known = known(store, &id, today);
            (known != Known::New).then_some((id, known))
        })
    });
    state.courses.known.set(tried.collect());
}

/// Puts the first moves of the opening on the board, seen from the side that learns.
pub fn open(state: AppState, handles: &AppHandles, course: &'static Course) {
    let state = state.on(Screen::Repertoire);
    openings::set_tab(state, RepertoireTab::Openings);
    practice::leave(state);
    state.openings.open.set(None);
    state.courses.open.set(Some(course));
    let stem = course.stem().to_vec();
    let all = stem.len();
    let start = mujrim_study::opening::START_FEN.to_owned();
    match state.board.show_line(start, stem, all) {
        Ok(()) => {
            state.board.face(course.side == PrepSide::White);
            actions::view_ply(state, handles, all);
        }
        Err(error) => state.board.status.set(error),
    }
}

pub fn leave(state: AppState) {
    state.courses.open.set(None);
}

/// The line as a lesson, which starts where it leaves the lines before it.
pub fn lesson(course: &Course, line: &CourseLine) -> Lesson {
    Lesson {
        id: course.line_id(line),
        name: line.name.to_owned(),
        eco: course.title.to_owned(),
        about: course.about.to_owned(),
        moves: line.moves.clone(),
        key_ply: course.departure(line),
    }
}

pub fn open_line(state: AppState, handles: &AppHandles, course: &'static Course, id: &str) {
    practice::leave(state.on(Screen::Repertoire));
    state.courses.open.set(Some(course));
    openings::start_lesson(state, handles, id);
    state
        .on(Screen::Repertoire)
        .board
        .face(course.side == PrepSide::White);
}

/// The first line after `id` that is not known by heart, or any other such line.
pub fn next_to_learn(state: AppState, course: &'static Course, id: Option<&str>) -> Option<String> {
    let ids = course
        .lines
        .iter()
        .map(|line| course.line_id(line))
        .collect::<Vec<_>>();
    let after = ids
        .iter()
        .position(|one| Some(one.as_str()) == id)
        .map_or(0, |at| at + 1);
    let (before, rest) = ids.split_at(after);
    rest.iter()
        .chain(before)
        .find(|id| {
            let known = state
                .courses
                .known
                .with_untracked(|known| known.get(*id).copied().unwrap_or_default());
            !known.is_learned()
        })
        .cloned()
}

/// Opens the next line that is to be learned, or the course when there is none.
pub fn go_on(state: AppState, handles: &AppHandles, id: &str) {
    let Some((course, _)) = courses::find_line(id) else {
        return;
    };
    match next_to_learn(state, course, Some(id)) {
        Some(next) if next != id => open_line(state, handles, course, &next),
        _ => open(state, handles, course),
    }
}

/// Plays a line of a course from memory.
pub fn drill(state: AppState, handles: &AppHandles, id: &str) {
    let Some((course, line)) = courses::find_line(id) else {
        return;
    };
    let item = handles
        .training
        .borrow()
        .as_ref()
        .and_then(|store| store.get(id).cloned());
    let puzzle = match item {
        Some(item) => Ok(item),
        None => crate::app_core::practice::course_puzzle(course, line).map(practice::untried),
    };
    match puzzle {
        Ok(item) => practice::start_with(state, item, Source::Course),
        Err(error) => state.on(Screen::Repertoire).board.status.set(error),
    }
}

/// What is said about the move on the board, with the move itself: "3. Bc4", "The Italian bishop."
pub fn note(state: AppState, line: &CourseLine) -> Option<(String, &'static str)> {
    let moves = state.board.move_log.get();
    let ply = state
        .board
        .review_ply
        .get()
        .unwrap_or(moves.len())
        .min(moves.len());
    let at = ply.checked_sub(1)?;
    if !line.moves.starts_with(&moves[..ply]) {
        return None;
    }
    let board = logic::board_at_ply(mujrim_study::opening::START_FEN, &moves, at).ok()?;
    let san = mujrim_study::pgn::uci_to_san(&board, &moves[at]);
    let dots = if at % 2 == 0 { "." } else { "…" };
    let name = format!("{}{dots} {san}", at / 2 + 1);
    Some((name, line.notes.get(at).copied().unwrap_or_default()))
}

/// The choice of puzzles from games with this opening, if there are any.
pub fn puzzles_of(course: &Course) -> Option<Choice> {
    let named = mujrim_study::names::of_game(mujrim_study::opening::START_FEN, course.stem())?;
    let place = puzzles::bundled()
        .openings()
        .iter()
        .position(|name| *name == named.family())?;
    Some(Choice {
        opening: Some(u16::try_from(place).ok()?),
        ..Choice::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floem_ui::harness::TestApp;

    fn course() -> (TestApp, AppState) {
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("Openings");
        app.click("The Italian Game");
        let state = app.state.on(Screen::Repertoire);
        (app, state)
    }

    #[test]
    fn a_line_is_read_with_its_notes_and_then_played_from_memory() {
        let (mut app, state) = course();
        assert!(app.shows("0 of 7 learned"));
        app.click("Learn the next line");
        assert_eq!(state.board.shown_ply(), 0);
        app.click("Next move");
        assert!(app.shows("1. e4"));
        assert!(app.shows("A pawn in the centre"));
        app.click("Play it from memory");
        let id = "italian/The quiet main line";
        let (_, line) = courses::find_line(id).expect("the line");
        for uci in line.moves.iter().step_by(2) {
            app.play(uci);
        }
        assert!(app.shows("That is it."));
        app.click("Next line");
        assert!(app.shows("The open centre"));
        assert!(state.board.shown_ply() > 0, "it starts where it is new");
        app.click("All lines");
        assert!(app.shows("1 of 7 learned"));
    }

    #[test]
    fn a_move_of_another_line_is_not_a_mistake() {
        let (mut app, state) = course();
        drill(state, &app.handles, "italian/The quiet main line");
        app.settle();
        for uci in ["e2e4", "g1f3", "f1c4", "c2c3", "d2d4"] {
            app.play(uci);
        }
        app.window.advance_clock(practice::REFUSED_FOR);
        app.settle();
        assert!(app.shows("d4 belongs to “The open centre”."));
        assert_eq!(
            state.practice.phase.get_untracked(),
            practice::Phase::Solving
        );
        assert_eq!(state.board.move_log.with_untracked(Vec::len), 8);
        app.play("d2d3");
        assert_eq!(
            state.practice.phase.get_untracked(),
            practice::Phase::Solving
        );
        app.play("a2a3");
        assert!(app.shows("a3 is not the move."));
        assert_eq!(
            state.courses.of("italian/The quiet main line"),
            Known::Missed
        );
    }

    #[test]
    fn black_learns_from_the_black_side() {
        let (mut app, state) = course();
        let black = courses::find("caro-kann").expect("a course");
        open(state, &app.handles, black);
        app.settle();
        assert_eq!(openings::near_side(state), PrepSide::Black);
        let id = black.line_id(&black.lines[0]);
        drill(state, &app.handles, &id);
        app.settle();
        assert!(app.shows("Black to move"));
        app.play("c7c6");
        assert_eq!(
            state.practice.phase.get_untracked(),
            practice::Phase::Solving
        );
    }

    #[test]
    fn most_courses_lead_to_puzzles_from_their_games() {
        let with = courses::all()
            .iter()
            .filter(|one| puzzles_of(one).is_some());
        assert!(with.count() > courses::all().len() / 2);
    }
}
