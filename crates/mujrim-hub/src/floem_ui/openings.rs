//! The pages of Repertoire: moving between them, openings to read and the moves of the library.

use floem::prelude::*;
use mujrim_study::lessons::Lesson;
use mujrim_study::opening::{PrepSide, START_FEN};

use crate::app_core::background;
use crate::app_core::logic;
use crate::app_core::openings::{self, Offered, Shown};
use crate::app_core::settings::{RepertoireTab, Screen};

use super::state::{AppHandles, AppState};
use super::{actions, courses, player_lists, practice};

pub use crate::app_core::openings::KnownMove;

/// How far the openings of the library have been read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibraryRead {
    #[default]
    Not,
    Reading,
    Done {
        games: usize,
        /// How many games the library had.
        of: usize,
    },
}

impl LibraryRead {
    pub fn text(self) -> String {
        match self {
            Self::Not => String::new(),
            Self::Reading => "Reading your games…".to_owned(),
            Self::Done { of: 0, .. } => {
                "Your library has no games yet. Games you finish or import are counted here."
                    .to_owned()
            }
            Self::Done { games, of } if games == of => {
                format!("From {}.", logic::counted(games, "game"))
            }
            Self::Done { games, of } => format!("From {games} of {}.", logic::counted(of, "game")),
        }
    }
}

/// What is chosen and open under Openings.
#[derive(Clone, Copy)]
pub struct OpeningsState {
    pub shown: RwSignal<Shown>,
    /// Who offers the gambits that are listed.
    pub offered: RwSignal<Offered>,
    pub query: RwSignal<String>,
    /// The opening, or the line of a course, that is being read.
    pub open: RwSignal<Option<Lesson>>,
    /// The move of it that was last on the board.
    ply: RwSignal<usize>,
}

impl OpeningsState {
    pub fn new(shown: Shown, offered: Offered) -> Self {
        Self {
            shown: RwSignal::new(shown),
            offered: RwSignal::new(offered),
            query: RwSignal::new(String::new()),
            open: RwSignal::new(None),
            ply: RwSignal::new(0),
        }
    }
}

/// Shows another page of Repertoire. All pages share the board, and a line that is played from
/// memory ends here.
pub fn enter(state: AppState, handles: &AppHandles, tab: RepertoireTab) {
    let state = state.on(Screen::Repertoire);
    let same = state
        .settings
        .with_untracked(|settings| settings.repertoire_tab == tab);
    let solving = state.board.active_puzzle.with_untracked(Option::is_some);
    if !same {
        set_tab(state, tab);
    }
    if solving {
        practice::leave(state);
    }
    if !same || solving {
        state.board.explain_marks.set(Vec::new());
        if tab == RepertoireTab::Openings && state.openings.open.with_untracked(Option::is_some) {
            return_to_line(state, handles);
        } else {
            // The position stays. The marks of the page before it go.
            actions::view_ply(state, handles, state.board.shown_ply());
        }
    }
    refresh(state, handles);
}

pub fn set_tab(state: AppState, tab: RepertoireTab) {
    actions::update_settings(state, |settings| settings.repertoire_tab = tab);
}

/// Ends a line that is played from memory and shows the page it was opened from.
pub fn back(state: AppState, handles: &AppHandles) {
    let tab = state
        .settings
        .with_untracked(|settings| settings.repertoire_tab);
    enter(state, handles, tab);
}

/// Reads again what the shown page lists.
pub fn refresh(state: AppState, handles: &AppHandles) {
    courses::refresh(state, handles);
    match state
        .settings
        .with_untracked(|settings| settings.repertoire_tab)
    {
        RepertoireTab::Openings => {}
        RepertoireTab::Explorer => read_library(state, handles),
        RepertoireTab::Lines => {
            actions::refresh_training_due(state, handles);
            actions::refresh_saved_lines(state, handles);
            player_lists::refresh(state, handles);
        }
    }
}

/// A line of a course, or the opening with this name.
pub fn lesson_of(id: &str) -> Option<Lesson> {
    match mujrim_study::courses::find_line(id) {
        Some((course, line)) => Some(courses::lesson(course, line)),
        None => Lesson::of(id),
    }
}

pub fn start_lesson(state: AppState, handles: &AppHandles, id: &str) {
    let state = state.on(Screen::Repertoire);
    let Some(lesson) = lesson_of(id) else {
        state
            .board
            .status
            .set(format!("No opening is called “{id}”."));
        return;
    };
    set_tab(state, RepertoireTab::Openings);
    state.board.active_puzzle.set(None);
    let ply = lesson.key_ply;
    state.openings.open.set(Some(lesson));
    show_lesson(state, handles, ply);
    state.board.face(true);
    state.screen.set(Screen::Repertoire);
}

/// Puts the opening on the board.
fn show_lesson(state: AppState, handles: &AppHandles, ply: usize) {
    let Some(lesson) = state.openings.open.get_untracked() else {
        return;
    };
    let ply = ply.min(lesson.moves.len());
    match state
        .board
        .show_line(START_FEN.to_owned(), lesson.moves, ply)
    {
        Ok(()) => actions::view_ply(state, handles, ply),
        Err(error) => state.board.status.set(error),
    }
}

/// Draws the next moves of the opening on the board, as long as it is followed.
pub fn show_arrows(state: AppState) {
    let reading = state.board.screen == Screen::Repertoire
        && state.board.active_puzzle.with_untracked(Option::is_none)
        && state
            .settings
            .with_untracked(|settings| settings.repertoire_tab == RepertoireTab::Openings);
    let Some(lesson) = state.openings.open.get_untracked().filter(|_| reading) else {
        return;
    };
    let ply = state.board.shown_ply();
    let on_line = state
        .board
        .move_log
        .with_untracked(|moves| lesson.moves.starts_with(&moves[..ply.min(moves.len())]));
    if !on_line {
        return;
    }
    state.openings.ply.set(ply);
    let mut arrows = lesson.arrows_from(ply).unwrap_or_default();
    // A course goes move by move.
    if mujrim_study::courses::find_line(&lesson.id).is_some() {
        arrows.truncate(1);
    }
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            game.overlay_arrows = arrows;
        }
    });
}

/// Whether the moves on the board are not those of the lesson.
pub fn left_the_line(state: AppState) -> bool {
    let ply = state.board.review_ply.get();
    state.openings.open.with(|lesson| {
        let Some(lesson) = lesson else {
            return false;
        };
        state.board.move_log.with(|moves| {
            let ply = ply.unwrap_or(moves.len()).min(moves.len());
            !lesson.moves.starts_with(&moves[..ply])
        })
    })
}

/// Goes back to the place where the line was left.
pub fn return_to_line(state: AppState, handles: &AppHandles) {
    show_lesson(state, handles, state.openings.ply.get_untracked());
}

/// Back to the list of openings.
pub fn leave_lesson(state: AppState, handles: &AppHandles) {
    state.openings.open.set(None);
    actions::view_ply(state, handles, state.board.shown_ply());
}

/// The side at the bottom of the board.
pub fn near_side(state: AppState) -> PrepSide {
    let flipped = state
        .board
        .game
        .with_untracked(|game| game.as_ref().is_some_and(|game| game.flipped));
    if flipped {
        PrepSide::Black
    } else {
        PrepSide::White
    }
}

/// The moves up to the position that is shown.
fn shown_moves(state: AppState) -> Vec<String> {
    let mut moves = state.board.move_log.get_untracked();
    moves.truncate(state.board.shown_ply());
    moves
}

/// Learns the line up to the position on the board by heart.
pub fn practise_line(state: AppState, handles: &AppHandles) {
    let moves = shown_moves(state);
    let fen = state.board.initial_fen.get_untracked();
    if let Err(error) = practice::drill(state, handles, &fen, &moves, near_side(state)) {
        state.board.status.set(error);
    }
}

/// Shows what is played in the position on the board.
pub fn explore(state: AppState, handles: &AppHandles) {
    enter(state, handles, RepertoireTab::Explorer);
}

/// Opens the lesson about the opening on the board.
pub fn study_opening(state: AppState, handles: &AppHandles) {
    if let Some((name, _)) = Effect::untrack(|| name_here(state)) {
        let white = near_side(state) == PrepSide::White;
        start_lesson(state, handles, name);
        state.board.face(white);
    }
}

/// Takes the line up to the position on the board to the own lines, where it can be saved.
pub fn keep_line(state: AppState, handles: &AppHandles) {
    let (moves, fen) = (shown_moves(state), state.board.initial_fen.get_untracked());
    let named = mujrim_study::names::of_game(&fen, &moves);
    let (side, ply) = (near_side(state), moves.len());
    if let Err(error) = state.board.show_line(fen, moves, ply) {
        return state.board.status.set(error);
    }
    state.board.face(side == PrepSide::White);
    state
        .line_name
        .set(named.map_or_else(String::new, |named| named.name.to_owned()));
    state.prep_notes.set(String::new());
    state.prep_side.set(side);
    state.line_open.set(None);
    enter(state, handles, RepertoireTab::Lines);
}

/// Counts the openings of the library, unless that is done already.
pub fn read_library(state: AppState, handles: &AppHandles) {
    if state.library_read.get_untracked() == LibraryRead::Reading {
        return;
    }
    let shown = handles.clone();
    handles.library(
        |library| Ok(library.len()),
        move |games| count_openings(state, &shown, games.unwrap_or(0)),
    );
}

fn count_openings(state: AppState, handles: &AppHandles, of: usize) {
    match state.library_read.get_untracked() {
        LibraryRead::Reading => return,
        LibraryRead::Done { of: before, .. } if before == of => return,
        _ => {}
    }
    state.library_read.set(LibraryRead::Reading);
    let path = logic::study_database_path();
    let explorer = handles.explorer.clone();
    let on_done = handles.ui_scope.create_sender(move |(read, games)| {
        *explorer.borrow_mut() = read;
        state.library_read.set(LibraryRead::Done { games, of });
    });
    std::thread::spawn(move || {
        on_done(background::in_any_case(
            || logic::index_openings(path),
            Default::default,
        ));
    });
}

/// The last name of the opening on the board, and its code.
pub fn name_here(state: AppState) -> Option<(&'static str, &'static str)> {
    let fen = state.board.initial_fen.get();
    let ply = state.board.review_ply.get();
    let named = state.board.move_log.with(|moves| {
        let ply = ply.unwrap_or(moves.len()).min(moves.len());
        mujrim_study::names::of_game(&fen, &moves[..ply])
    })?;
    Some((named.name, named.eco))
}

/// The moves known from this position, the most played ones first, then those of the book only.
pub fn known_moves(state: AppState, handles: &AppHandles) -> Vec<KnownMove> {
    state.library_read.track();
    let fen = logic::displayed_study_fen(
        &state.board.initial_fen.get(),
        &state.board.move_log.get(),
        state.board.review_ply.get(),
        None,
    );
    if !state.explore_own.get() {
        return openings::lichess_moves(&fen);
    }
    openings::known_moves(
        &handles.explorer.borrow(),
        handles.book.as_ref().as_ref(),
        &fen,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp, library};
    use mujrim_study::board_marks::ArrowRole;
    use mujrim_study::database::StudyDatabase;
    use std::time::Duration;

    fn add_games(database: &mut StudyDatabase, count: usize) {
        for number in 0..count {
            let moves = if number == 0 {
                ["e2e4", "c7c5"]
            } else {
                ["d2d4", "d7d5"]
            }
            .map(str::to_owned);
            let game = logic::current_game_record(
                &format!("Ada {number}"),
                "Bo",
                "",
                "",
                START_FEN,
                &moves,
                "1-0",
            );
            logic::save_game(database, &game).expect("a saved game");
        }
    }

    fn wait_for_library(app: &mut TestApp, games: usize) {
        for _ in 0..200 {
            app.settle();
            if app.state.library_read.get_untracked() == (LibraryRead::Done { games, of: games }) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{:?}", app.state.library_read.get_untracked());
    }

    #[test]
    fn the_explorer_counts_the_library_by_itself_and_again_when_it_grows() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| {
            add_games(&mut library(), 1);
        });
        app.click("Repertoire");
        app.click("Explorer");
        assert!(app.shows("Rated games on Lichess."));
        assert!(!openings::lichess_moves(START_FEN).is_empty());
        app.click("My games");
        wait_for_library(&mut app, 1);
        assert!(app.shows("From 1 game."));
        assert!(app.shows("1 game, White scores 100 %"));

        background::with_library(|known| add_games(known.expect("a library"), 3));
        app.click("My lines");
        app.click("Explorer");
        wait_for_library(&mut app, 3);
        assert!(
            app.shows("2 games, White scores 100 %"),
            "{:?}",
            app.texts()
        );
        app.click("2 games, White scores 100 %");
        let board = app.board(Screen::Repertoire);
        assert_eq!(board.move_log.get_untracked(), ["d2d4"]);
        assert!(app.shows("Queen's Pawn Game · A40"), "{:?}", app.texts());
        app.click("Lichess games");
        assert!(known_moves(app.state.on(Screen::Repertoire), &app.handles).len() > 3);
    }

    #[test]
    fn a_lesson_waits_while_another_page_uses_the_board() {
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("Openings");
        app.click("Gambits");
        app.click("King's Gambit");
        let board = app.board(Screen::Repertoire);
        let lesson = board.move_log.get_untracked();
        assert!(lesson.starts_with(&["e2e4".to_owned(), "e7e5".to_owned(), "f2f4".to_owned()]));
        let ply = board.shown_ply();

        // Learn has a board of its own.
        app.click("Learn");
        app.click("Start");
        assert!(board.active_puzzle.with_untracked(Option::is_none));
        app.click("Repertoire");
        app.click("Explorer");
        app.click("Openings");
        assert_eq!(board.move_log.get_untracked(), lesson);
        assert_eq!(board.shown_ply(), ply);
        app.play(if ply % 2 == 0 { "a2a3" } else { "a7a6" });
        assert!(app.shows("This is not part of the opening."));
        app.click("Back to the line");
        assert_eq!(board.move_log.get_untracked(), lesson);
        assert_eq!(board.shown_ply(), ply);
        app.click("All openings");
        assert!(app.state.openings.open.with_untracked(Option::is_none));
    }

    #[test]
    fn a_line_is_learned_for_the_side_at_the_bottom() {
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("Openings");
        app.click("Gambits");
        app.click("King's Gambit");
        app.click("Practise this line");
        let board = app.board(Screen::Repertoire);
        let item = board.active_puzzle.get_untracked().expect("a puzzle");
        assert_eq!(item.puzzle.solution[0], "e2e4");
        assert!(app.shows("White to move"));
        assert!(app.shows("Play your line from memory."));
        // The rest of the line would be the answer.
        let arrows = |app: &TestApp| {
            let game = app.board(Screen::Repertoire).game.get_untracked();
            let all = game.expect("a board").overlay_arrows;
            all.iter()
                .filter(|arrow| arrow.role != ArrowRole::LastMove)
                .count()
        };
        assert_eq!(arrows(&app), 0);
        app.play("e2e4");
        assert_eq!(arrows(&app), 0);
        app.play("f2f4");
        assert!(app.shows("That is it."));
        app.click("Back");
        assert!(app.shows("Add to my lines") && arrows(&app) > 0);
    }

    #[test]
    fn an_opening_becomes_an_own_line_that_can_be_changed() {
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("Gambits");
        app.click("King's Gambit");
        app.click("Add to my lines");
        assert!(app.shows("The line on the board"));
        let lines = |app: &mut TestApp| {
            background::with_library(|_| ());
            app.settle();
            app.state.saved_lines.get_untracked()
        };
        let state = app.state.on(Screen::Repertoire);
        actions::save_preparation(state, &app.handles);
        let first = lines(&mut app);
        assert_eq!(first[0].name, "King's Gambit");
        assert_eq!(first[0].moves, ["e2e4", "e7e5", "f2f4"]);
        assert!(app.shows("As White") && app.shows("2 moves · New"));

        // With other moves it is still the same line.
        actions::study_opening_move(app.state, "e5f4".to_owned());
        actions::save_preparation(state, &app.handles);
        let changed = lines(&mut app);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].moves.len(), 4);

        actions::new_preparation(state, &app.handles);
        actions::study_opening_move(app.state, "d2d4".to_owned());
        actions::save_preparation(state, &app.handles);
        assert_eq!(lines(&mut app).len(), 2);
    }

    #[test]
    fn lines_that_return_are_repeated_from_their_page() {
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("My lines");
        assert!(!app.offers("Repeat"));
        let moves = ["e2e4", "e7e5", "g1f3"].map(str::to_owned);
        let state = app.state.on(Screen::Repertoire);
        practice::drill(state, &app.handles, START_FEN, &moves, PrepSide::White).expect("a line");
        app.settle();
        app.click("Back");
        app.click("Repeat");
        assert!(app.shows("Play your line from memory."));
        app.click("Openings");
        assert!(!app.shows("Play your line from memory."));
    }
}
