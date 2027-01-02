//! Courses on the Learn board: going through one as a student, and writing one as its author.

use std::collections::BTreeMap;
use std::time::Duration;

use floem::prelude::*;
use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::coursebook::{
    Answer, Attempt, Chapter, Coursebook, Hint, Outcome, Place, Progress, Step, Task, USUAL_TRIES,
};
use mujrim_study::lichess_study::{drawings_to_shapes, shapes_to_drawings};
use mujrim_study::move_tree::MoveTree;
use mujrim_study::opening::START_FEN;
use mujrim_study::study_doc::Study;

use crate::app_core::course_shelf::{self, Computer, Greeting, Opened, Received, Shelf};
use crate::app_core::logic;
use crate::app_core::palette::Tone;
use crate::app_core::settings::{Screen, StudyTab};

use super::state::{AppHandles, AppState};
use super::{actions, learn, practice};

/// How long an author rests before the course is written to the disk.
const PAUSE: Duration = Duration::from_millis(700);

/// What came of the last move or answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    pub tone: Tone,
}

/// The pages of the workshop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Desk {
    #[default]
    Step,
    Contents,
    About,
    Give,
}

impl Desk {
    pub const ALL: [Self; 4] = [Self::Step, Self::Contents, Self::About, Self::Give];
}

impl std::fmt::Display for Desk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Step => "Step",
            Self::Contents => "Contents",
            Self::About => "About",
            Self::Give => "Give",
        })
    }
}

#[derive(Clone, Copy)]
pub struct BookState {
    pub shelf: RwSignal<Shelf>,
    pub open: RwSignal<Option<Opened>>,
    pub at: RwSignal<Place>,
    /// The task a student is at.
    pub attempt: RwSignal<Option<Attempt>>,
    /// Whether a wrong move stands on the board.
    pub wrong: RwSignal<bool>,
    pub said: RwSignal<Option<Said>>,
    /// Tasks that return today and wait for their turn.
    pub queue: RwSignal<Vec<u32>>,
    /// Whether the open course is being written, not learned.
    pub building: RwSignal<bool>,
    pub desk: RwSignal<Desk>,
    /// Whether something was written that is not on the disk.
    dirty: RwSignal<bool>,
    /// What the page has to say about files and keys.
    pub message: RwSignal<String>,
    pub computer: RwSignal<Option<Computer>>,
    /// The recovery code, while it is shown.
    pub code: RwSignal<Option<String>>,
    pub students: RwSignal<BTreeMap<String, String>>,
    /// Whether the next file is for everyone with Mujrim, not for one student.
    pub for_everyone: RwSignal<bool>,
}

impl BookState {
    pub fn new(for_everyone: bool) -> Self {
        Self {
            shelf: RwSignal::new(Shelf::default()),
            open: RwSignal::new(None),
            at: RwSignal::new(Place::default()),
            attempt: RwSignal::new(None),
            wrong: RwSignal::new(false),
            said: RwSignal::new(None),
            queue: RwSignal::new(Vec::new()),
            building: RwSignal::new(false),
            desk: RwSignal::new(Desk::default()),
            dirty: RwSignal::new(false),
            message: RwSignal::new(String::new()),
            computer: RwSignal::new(None),
            code: RwSignal::new(None),
            students: RwSignal::new(BTreeMap::new()),
            for_everyone: RwSignal::new(for_everyone),
        }
    }

    /// Something of the open course.
    pub fn of<T>(self, read: impl FnOnce(&Coursebook) -> T) -> Option<T> {
        self.open
            .with(|open| open.as_ref().map(|open| read(&open.course)))
    }

    /// Something of the step that is shown.
    pub fn step<T>(self, read: impl FnOnce(&Step) -> T) -> Option<T> {
        let at = self.at.get();
        self.of(|course| course.step(at).map(read)).flatten()
    }

    fn step_now<T>(self, read: impl FnOnce(&Step) -> T) -> Option<T> {
        Effect::untrack(|| self.step(read))
    }

    fn say(self, text: impl Into<String>, tone: Tone) {
        let text = text.into();
        self.said.set(Some(Said { text, tone }));
    }
}

fn on_page(state: AppState) -> bool {
    state.board.screen == Screen::Learn
        && state.settings.with(|settings| settings.study_page()) == StudyTab::Courses
}

pub fn is_open(state: AppState) -> bool {
    state.book.open.with_untracked(Option::is_some)
}

/// Whether the board shows a step of a course.
pub fn is_shown(state: AppState) -> bool {
    on_page(state) && state.book.open.with(Option::is_some)
}

/// Whether a student is at a task, so that nothing may give the answer away.
pub fn is_task_open(state: AppState) -> bool {
    let waits = |attempt: &Option<Attempt>| attempt.as_ref().is_some_and(|it| it.done.is_none());
    on_page(state) && state.book.attempt.with(waits)
}

/// Whether the next move on the board answers the task. Beside a question moves are only tried.
pub fn judges_moves(state: AppState) -> bool {
    let asks = |step: &Step| matches!(step.task, Task::Ask { .. });
    is_task_open(state) && state.book.step_now(asks) == Some(false)
}

/// Reads the shelf again, and the key of this computer.
pub fn refresh(state: AppState, handles: &AppHandles) {
    let read = || {
        let shelf = course_shelf::shelf(logic::today_day());
        (shelf, course_shelf::students(), Computer::this())
    };
    handles.later(read, move |(shelf, students, computer)| {
        let here = state.book;
        here.shelf.set(shelf);
        here.students.set(students);
        match computer {
            Ok(computer) => here.computer.set(Some(computer)),
            Err(error) => here.message.set(error),
        }
    });
}

pub fn open(state: AppState, handles: &AppHandles, key: &str, building: bool) {
    let state = state.on(Screen::Learn);
    save(state, handles);
    let key = key.to_owned();
    let shown = handles.clone();
    handles.later(
        move || course_shelf::open(&key),
        move |opened| match opened {
            Ok(opened) => begin(state, &shown, opened, building),
            Err(error) => state.book.message.set(error),
        },
    );
}

fn begin(state: AppState, handles: &AppHandles, opened: Opened, building: bool) {
    let here = state.book;
    let building = building && opened.made_by.is_none();
    let at = if building {
        Place::default()
    } else {
        opened.progress.resume(&opened.course).unwrap_or_default()
    };
    here.queue.set(Vec::new());
    here.message.set(String::new());
    here.building.set(building);
    here.desk.set(Desk::default());
    here.open.set(Some(opened));
    learn::set_tab(state, StudyTab::Courses);
    go_to(state, handles, at);
}

/// Back to the shelf.
pub fn close(state: AppState, handles: &AppHandles) {
    save(state, handles);
    let here = state.book;
    here.open.set(None);
    here.attempt.set(None);
    here.said.set(None);
    here.building.set(false);
    here.queue.set(Vec::new());
    actions::view_ply(state, handles, state.board.shown_ply());
    refresh(state, handles);
}

/// Opens a step to write on it.
pub fn work_on(state: AppState, handles: &AppHandles, place: Place) {
    go_to(state, handles, place);
    let empty = state.book.step_now(|_| ()).is_none();
    // A chapter without steps stays in sight, to be named.
    state
        .book
        .desk
        .set(if empty { Desk::Contents } else { Desk::Step });
}

pub fn go_to(state: AppState, handles: &AppHandles, place: Place) {
    let here = state.book;
    here.at.set(place);
    let id = here.step_now(|step| step.id);
    if let Some(id) = id.filter(|_| !here.building.get_untracked()) {
        note(state, handles, |progress| progress.at = Some(id));
    }
    show(state, handles);
}

/// Puts the step on the board as it begins.
pub fn show(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Learn);
    let here = state.book;
    here.said.set(None);
    here.wrong.set(false);
    let learns = !here.building.get_untracked();
    // A line is read before it is asked for.
    let attempt = here
        .step_now(|step| match step.task {
            Task::Read | Task::Line { .. } => None,
            Task::Find { .. } | Task::Ask { .. } => Attempt::at(step),
        })
        .flatten();
    here.attempt.set(attempt.filter(|_| learns));
    put_up(state, handles);
}

fn put_up(state: AppState, handles: &AppHandles) {
    let here = state.book;
    let hidden = here.attempt.with_untracked(Option::is_some);
    let Some((fen, tree, black)) = here.step_now(|step| {
        let tree = step.task.moves().filter(|_| !hidden).cloned();
        (step.fen.clone(), tree, step.black_below)
    }) else {
        return;
    };
    let (moves, signs) = tree
        .map(|tree| (tree.mainline(), tree.mainline_signs()))
        .unwrap_or_default();
    match state.board.show_line(fen, moves, 0) {
        Ok(()) => {
            state.board.take_signs(signs);
            state.board.face(!black);
            actions::view_ply(state, handles, 0);
        }
        Err(error) => state.board.status.set(error),
    }
}

/// Has the student play the line of the step from memory.
pub fn from_memory(state: AppState, handles: &AppHandles) {
    let here = state.book;
    here.said.set(None);
    here.wrong.set(false);
    here.attempt.set(here.step_now(Attempt::at).flatten());
    put_up(state, handles);
    let black = here.step_now(|step| step.black_below).unwrap_or(false);
    let first = state
        .board
        .initial_fen
        .with_untracked(|fen| fen.contains(" b "));
    if black != first {
        open_line(state, handles);
    }
}

/// Plays the first move of a line whose other side is learned.
fn open_line(state: AppState, handles: &AppHandles) {
    let first = state
        .book
        .attempt
        .try_update(|attempt| attempt.as_mut().and_then(Attempt::skip))
        .flatten();
    if let Some(first) = first {
        practice::answer(state, handles, &first);
    }
}

/// The same task from its start.
pub fn again(state: AppState, handles: &AppHandles) {
    let memory = state
        .book
        .step_now(|step| matches!(step.task, Task::Line { .. }))
        .unwrap_or(false);
    if memory {
        from_memory(state, handles);
    } else {
        show(state, handles);
    }
}

/// Marks the wrong move, and takes it back once it was seen.
fn refuse(state: AppState, handles: &AppHandles, then: impl FnOnce(&AppHandles) + 'static) {
    let here = state.book;
    here.wrong.set(true);
    actions::refuse_last_move(state, handles);
    let now = move || (here.at.get_untracked(), here.attempt.get_untracked());
    let wrong = now();
    let handles = handles.clone();
    Timer::after(practice::REFUSED_FOR, move || {
        // Whoever has gone on meanwhile is left alone.
        if here.wrong.get_untracked() && now() == wrong && Effect::untrack(|| on_page(state)) {
            take_back(state, &handles);
            then(&handles);
        }
    });
}

/// Takes the wrong move off the board.
fn take_back(state: AppState, handles: &AppHandles) {
    let here = state.book;
    if !here.wrong.get_untracked() {
        return;
    }
    here.wrong.set(false);
    actions::take_back_last(state, handles);
}

/// Judges a move of the student, or adds one of the author.
pub fn played(state: AppState, handles: &AppHandles) {
    if !Effect::untrack(|| on_page(state)) || !is_open(state) {
        return;
    }
    let here = state.book;
    if here.building.get_untracked() {
        return add_move(state, handles);
    }
    let waits = Effect::untrack(|| is_task_open(state));
    if !waits || here.wrong.get_untracked() {
        return;
    }
    let Some(uci) = state
        .board
        .move_log
        .with_untracked(|moves| moves.last().cloned())
    else {
        return;
    };
    let is_question = here.step_now(|step| matches!(step.task, Task::Ask { .. }));
    if is_question == Some(true) {
        // Moves beside a question are only tried.
        return;
    }
    state.board.explain_marks.set(Vec::new());
    let outcome = here
        .attempt
        .try_update(|attempt| attempt.as_mut().map(|attempt| attempt.play(&uci)))
        .flatten();
    if let Some(outcome) = outcome {
        take(state, handles, outcome);
    }
}

/// An answer to a question.
pub fn choose(state: AppState, handles: &AppHandles, index: usize) {
    let outcome = state
        .book
        .attempt
        .try_update(|attempt| attempt.as_mut().map(|attempt| attempt.choose(index)))
        .flatten();
    if let Some(outcome) = outcome {
        take(state, handles, outcome);
    }
}

fn take(state: AppState, handles: &AppHandles, outcome: Outcome) {
    let here = state.book;
    let said = here
        .attempt
        .with_untracked(|attempt| attempt.as_ref().map(|it| it.said.clone()))
        .unwrap_or_default();
    let with = |words: &str| match said.as_str() {
        "" => words.to_owned(),
        said => format!("{words} {said}"),
    };
    match outcome {
        Outcome::Right { reply } => {
            practice::answer(state, handles, &reply);
            here.say(with("Right. Go on."), Tone::Running);
        }
        Outcome::Solved { reply } => {
            if let Some(reply) = reply {
                practice::answer(state, handles, &reply);
            }
            here.say(with("That is it."), Tone::Done);
            finish(state, handles);
        }
        Outcome::Wrong { left } => {
            let left = match left {
                Some(1) => "One more try.".to_owned(),
                Some(left) => format!("{left} more tries."),
                None => "Try again.".to_owned(),
            };
            here.say(format!("{} {left}", with("Not this one.")), Tone::Paused);
            if here.step_now(|step| step.task.moves().is_some()) == Some(true) {
                refuse(state, handles, |_| {});
            }
        }
        Outcome::Failed => {
            here.say(with("Not this one."), Tone::Failed);
            if here.step_now(|step| step.task.moves().is_some()) == Some(true) {
                refuse(state, handles, move |handles| reveal(state, handles));
            } else {
                reveal(state, handles);
            }
            finish(state, handles);
        }
    }
}

/// Gives up the task and shows the answer.
pub fn show_answer(state: AppState, handles: &AppHandles) {
    let here = state.book;
    take_back(state, handles);
    here.attempt.update(|attempt| {
        if let Some(attempt) = attempt.as_mut() {
            attempt.done = Some(false);
        }
    });
    here.say("This is the answer.", Tone::Failed);
    reveal(state, handles);
    finish(state, handles);
}

/// Puts the rest of the right line on the board, one move shown and the others to step through.
fn reveal(state: AppState, handles: &AppHandles) {
    let here = state.book;
    let rest = here
        .attempt
        .with_untracked(|attempt| attempt.as_ref().map(Attempt::answer))
        .unwrap_or_default();
    if rest.is_empty() {
        return;
    }
    let fen = state.board.initial_fen.get_untracked();
    let mut moves = state.board.move_log.get_untracked();
    if here.step_now(|step| step.task.moves().is_some()) == Some(true) {
        let right = here
            .attempt
            .with_untracked(|attempt| attempt.as_ref().map_or(0, Attempt::played));
        moves.truncate(right);
    }
    let shown = moves.len() + 1;
    moves.extend(rest);
    here.wrong.set(false);
    match state.board.show_line(fen, moves, shown) {
        Ok(()) => actions::view_ply(state, handles, shown),
        Err(error) => state.board.status.set(error),
    }
}

fn finish(state: AppState, handles: &AppHandles) {
    let here = state.book;
    let (Some(id), Some(attempt)) = (here.step_now(|step| step.id), here.attempt.get_untracked())
    else {
        return;
    };
    let today = logic::today_day();
    note(state, handles, |progress| {
        progress.tried(id, &attempt, today)
    });
}

pub fn hint(state: AppState) {
    let here = state.book;
    let hint = here
        .attempt
        .try_update(|attempt| attempt.as_mut().and_then(Attempt::hint))
        .flatten();
    match hint {
        Some(Hint::Words(text)) => here.say(text, Tone::Running),
        Some(Hint::From(square)) => {
            here.say(format!("The piece on {square} moves."), Tone::Running);
            let square = square.parse().ok();
            state.board.explain_marks.set(square.into_iter().collect());
        }
        None => {}
    }
}

/// Changes what is known of the student, and writes it down.
fn note(state: AppState, handles: &AppHandles, change: impl FnOnce(&mut Progress)) {
    let here = state.book;
    let kept = here
        .open
        .try_update(|open| {
            let open = open.as_mut()?;
            change(&mut open.progress);
            Some((open.key.clone(), open.progress.clone()))
        })
        .flatten();
    let Some((key, progress)) = kept else { return };
    handles.later(
        move || course_shelf::save_progress(&key, &progress),
        move |saved| {
            if let Err(error) = saved {
                here.message.set(error);
            }
        },
    );
}

/// On to the next step. What was only to be read counts as done.
pub fn next(state: AppState, handles: &AppHandles) {
    let here = state.book;
    let (id, reading) = here
        .step_now(|step| (step.id, Attempt::at(step).is_none()))
        .unwrap_or_default();
    if reading {
        note(state, handles, |progress| progress.read(id));
    }
    let queued = here.queue.try_update(|queue| {
        (!queue.is_empty()).then(|| {
            queue.remove(0);
            queue.first().copied()
        })
    });
    if let Some(queued) = queued.flatten() {
        let place = queued.and_then(|id| here.of_now(|course| course.place_of(id)).flatten());
        match place {
            Some(place) => go_to(state, handles, place),
            None => {
                close(state, handles);
                here.message.set("That was all for today.".to_owned());
            }
        }
        return;
    }
    let at = here.at.get_untracked();
    match here.of_now(|course| course.after(at)).flatten() {
        Some(place) => go_to(state, handles, place),
        None => {
            close(state, handles);
            here.message
                .set("You are through with this course.".to_owned());
        }
    }
}

impl BookState {
    fn of_now<T>(self, read: impl FnOnce(&Coursebook) -> T) -> Option<T> {
        Effect::untrack(|| self.of(read))
    }
}

/// The next step, without counting this one as read.
pub fn forward(state: AppState, handles: &AppHandles) {
    let here = state.book;
    let at = here.at.get_untracked();
    if let Some(place) = here.of_now(|course| course.after(at)).flatten() {
        go_to(state, handles, place);
    }
}

pub fn back(state: AppState, handles: &AppHandles) {
    let here = state.book;
    let at = here.at.get_untracked();
    if let Some(place) = here.of_now(|course| course.before(at)).flatten() {
        go_to(state, handles, place);
    }
}

/// Goes through the tasks that return today.
pub fn repeat(state: AppState, handles: &AppHandles) {
    let here = state.book;
    let today = logic::today_day();
    let due = here
        .open
        .with_untracked(|open| open.as_ref().map(|it| it.progress.due(&it.course, today)))
        .unwrap_or_default();
    let first = due.first().copied();
    here.queue.set(due);
    let place = first.and_then(|id| here.of_now(|course| course.place_of(id)).flatten());
    if let Some(place) = place {
        go_to(state, handles, place);
    }
}

/// Shows what belongs to the position after `ply` moves: its arrows, and where it is in the line.
/// `false` when no course is open on this board.
pub fn stepped(state: AppState, ply: usize) -> bool {
    if !Effect::untrack(|| on_page(state)) || !is_open(state) {
        return false;
    }
    let here = state.book;
    let hides = Effect::untrack(|| is_task_open(state));
    let (path, shapes) = state.board.move_log.with_untracked(|moves| {
        let moves = &moves[..ply.min(moves.len())];
        here.step_now(|step| {
            if moves.is_empty() {
                return (Vec::new(), step.shapes.clone());
            }
            let Some(tree) = step.task.moves().filter(|_| !hides) else {
                return (Vec::new(), Vec::new());
            };
            let path = actions::tree_path(&tree.children, moves);
            let on_line = path.len() == moves.len();
            let node = tree.node_at(&path).filter(|_| on_line);
            let shapes = node.map(|node| node.shapes.clone()).unwrap_or_default();
            (path, shapes)
        })
        .unwrap_or_default()
    });
    state.board.study_path.set(path);
    let (arrows, marks) = shapes_to_drawings(&shapes);
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            game.arrows = arrows;
            game.marks = marks;
        }
    });
    true
}

/// Shows a move of the line, or one of its variations.
pub fn jump(state: AppState, handles: &AppHandles, path: Vec<usize>) {
    let Some(tree) = state
        .book
        .step_now(|step| step.task.moves().cloned())
        .flatten()
    else {
        return;
    };
    let end = path.len();
    // The line goes on behind the move, to be stepped through.
    let mut line = path;
    let children = |line: &[usize]| match tree.node_at(line) {
        Some(node) => !node.children.is_empty(),
        None => line.is_empty() && !tree.children.is_empty(),
    };
    while children(&line) {
        line.push(0);
    }
    match actions::show_branch(state, &tree, &line) {
        Ok(()) => actions::view_ply(state, handles, end),
        Err(error) => state.board.status.set(error),
    }
}

/// What the author says to the move on the board.
pub fn comment(state: AppState) -> String {
    let path = state.board.study_path.get();
    let said = state.book.step(|step| {
        let node = step.task.moves()?.node_at(&path)?;
        Some(node.comment.clone())
    });
    said.flatten().unwrap_or_default()
}

// Writing a course.

/// Begins a course of one's own.
pub fn create(state: AppState, handles: &AppHandles, title: &str) {
    let title = match title.trim() {
        "" => "My course",
        title => title,
    };
    let name = state
        .settings
        .with_untracked(|settings| settings.player_name.clone());
    add(
        state,
        handles,
        Coursebook::new(title, name, course_shelf::seed()),
    );
}

/// Makes a course of a study.
pub fn create_from(state: AppState, handles: &AppHandles, study: &Study) {
    let course = Coursebook::from_study(study, course_shelf::seed());
    add(state, handles, course);
}

fn add(state: AppState, handles: &AppHandles, mut course: Coursebook) {
    let state = state.on(Screen::Learn);
    save(state, handles);
    let shown = handles.clone();
    let keep = move || course_shelf::save(&mut course).and_then(|key| course_shelf::open(&key));
    handles.later(keep, move |opened| match opened {
        Ok(opened) => begin(state, &shown, opened, true),
        Err(error) => state.book.message.set(error),
    });
}

/// Changes the course that is being written. It is saved a moment later.
pub fn edit(state: AppState, handles: &AppHandles, change: impl FnOnce(&mut Coursebook)) {
    let here = state.book;
    here.open.update(|open| {
        if let Some(open) = open.as_mut().filter(|open| open.made_by.is_none()) {
            change(&mut open.course);
        }
    });
    if here.dirty.get_untracked() {
        return;
    }
    here.dirty.set(true);
    let handles = handles.clone();
    Timer::after(PAUSE, move || save(state, &handles));
}

/// Changes the step that is shown.
pub fn edit_step(state: AppState, handles: &AppHandles, change: impl FnOnce(&mut Step)) {
    let at = state.book.at.get_untracked();
    edit(state, handles, |course| {
        if let Some(step) = course.step_mut(at) {
            change(step);
        }
    });
}

/// Writes the course to the disk if something has changed.
pub fn save(state: AppState, handles: &AppHandles) {
    let here = state.book;
    if !here.dirty.get_untracked() {
        return;
    }
    here.dirty.set(false);
    let Some(mut course) = here.of_now(Coursebook::clone) else {
        return;
    };
    handles.later(
        move || course_shelf::save(&mut course).err(),
        move |error| {
            if let Some(error) = error {
                here.message
                    .set(format!("The course is not saved: {error}"));
            }
        },
    );
}

/// The kinds of steps an author can add.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Line,
    Exercise,
    Question,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Text, Self::Line, Self::Exercise, Self::Question];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Line => "Line",
            Self::Exercise => "Exercise",
            Self::Question => "Question",
        }
    }

    fn task(self, moves: MoveTree) -> Task {
        match self {
            Self::Text => Task::Read,
            Self::Line => Task::Line {
                moves,
                from_memory: false,
                tries: USUAL_TRIES,
            },
            Self::Exercise => Task::Find {
                moves,
                tries: USUAL_TRIES,
                hints: Vec::new(),
            },
            Self::Question => Task::Ask {
                answers: vec![
                    Answer {
                        right: true,
                        ..Answer::default()
                    },
                    Answer::default(),
                ],
                tries: 1,
            },
        }
    }
}

/// Adds a step after the one that is shown. It begins where that one does.
pub fn add_step(state: AppState, handles: &AppHandles, kind: Kind) {
    let fen = state.book.step_now(|step| step.fen.clone());
    let moves = MoveTree {
        start_fen: fen.unwrap_or_else(|| START_FEN.to_owned()),
        children: Vec::new(),
    };
    let fen = moves.start_fen.clone();
    let black = state.book.step_now(|step| step.black_below);
    let task = kind.task(moves);
    insert(state, handles, move |id| Step {
        fen,
        black_below: black.unwrap_or(false),
        ..Step::new(id, kind.label(), task)
    });
}

fn insert(state: AppState, handles: &AppHandles, step: impl FnOnce(u32) -> Step) {
    let at = state.book.at.get_untracked();
    let mut to = at;
    edit(state, handles, |course| {
        let id = course.free_id();
        if course.chapters.is_empty() {
            course.chapters.push(Chapter::default());
        }
        to.chapter = at.chapter.min(course.chapters.len() - 1);
        let steps = &mut course.chapters[to.chapter].steps;
        to.step = (at.step + 1).min(steps.len());
        steps.insert(to.step, step(id));
    });
    go_to(state, handles, to);
}

/// Adds the line on the Analysis board, with the position it begins in.
pub fn add_from_analysis(state: AppState, handles: &AppHandles) {
    let board = state.on(Screen::Analysis).board;
    let fen = board.initial_fen.get_untracked();
    let moves = board.move_log.get_untracked();
    let black = board
        .game
        .with_untracked(|game| game.as_ref().is_some_and(|game| game.flipped));
    match MoveTree::from_mainline(fen, &moves) {
        Ok(tree) => {
            let kind = if moves.is_empty() {
                Kind::Text
            } else {
                Kind::Line
            };
            let fen = tree.start_fen.clone();
            insert(state, handles, move |id| Step {
                fen,
                black_below: black,
                ..Step::new(id, "From the Analysis board", kind.task(tree))
            });
        }
        Err(error) => state.book.message.set(error),
    }
}

/// Adds one of the puzzles that the app has, by the choice on the puzzle page.
pub fn add_puzzle(state: AppState, handles: &AppHandles) {
    let Some(puzzle) = practice::sample(state, handles) else {
        let text = "There is no puzzle of this kind left.";
        return state.book.message.set(text.to_owned());
    };
    match Step::from_puzzle(0, &puzzle) {
        Ok(step) => insert(state, handles, |id| Step { id, ..step }),
        Err(error) => state.book.message.set(error),
    }
}

pub fn remove_step(state: AppState, handles: &AppHandles) {
    let here = state.book;
    let at = here.at.get_untracked();
    edit(state, handles, |course| {
        if course.step(at).is_some() {
            course.chapters[at.chapter].steps.remove(at.step);
        }
    });
    let to = here.of_now(|course| {
        let there = course.step(at).map(|_| at);
        there.or_else(|| course.before(at)).unwrap_or(Place {
            chapter: at.chapter,
            step: 0,
        })
    });
    go_to(state, handles, to.unwrap_or_default());
}

pub fn shift_step(state: AppState, handles: &AppHandles, down: bool) {
    let here = state.book;
    let mut to = here.at.get_untracked();
    edit(state, handles, |course| to = course.shift(to, down));
    here.at.set(to);
}

pub fn add_chapter(state: AppState, handles: &AppHandles) {
    let mut to = Place::default();
    edit(state, handles, |course| {
        to.chapter = course.chapters.len();
        course.chapters.push(Chapter {
            title: format!("Chapter {}", to.chapter + 1),
            ..Chapter::default()
        });
    });
    go_to(state, handles, to);
}

pub fn remove_chapter(state: AppState, handles: &AppHandles) {
    let at = state.book.at.get_untracked();
    edit(state, handles, |course| {
        if at.chapter < course.chapters.len() {
            course.chapters.remove(at.chapter);
        }
    });
    let to = Place {
        chapter: at.chapter.saturating_sub(1),
        step: 0,
    };
    go_to(state, handles, to);
}

/// Begins the step in the position that was set up on the board.
pub fn use_position(state: AppState, handles: &AppHandles) {
    actions::finish_edit(state);
    if state.board.editing.get_untracked() {
        // It cannot come up in a game, and the line under the board says why.
        return;
    }
    let position = state.board.game.with_untracked(|game| {
        let game = game.as_ref()?;
        Some((game.board.to_fen(), game.flipped))
    });
    let Some((fen, flipped)) = position else {
        return;
    };
    let mut trouble = None;
    edit_step(state, handles, |step| {
        step.black_below = flipped;
        trouble = step.begin_at(&fen).err();
    });
    match trouble {
        Some(error) => state.board.status.set(error),
        None => show(state, handles),
    }
}

/// Adds the move that was just played to the line, or as a variation beside it.
fn add_move(state: AppState, handles: &AppHandles) {
    let moves = state.board.move_log.get_untracked();
    let Some((last, before)) = moves.split_last() else {
        return;
    };
    let begun = state.board.initial_fen.get_untracked();
    if state.book.step_now(|step| step.fen != begun) == Some(true) {
        let text = "Press “Begin the step here” first, then play the moves.";
        return state.board.status.set(text.to_owned());
    }
    let mut trouble = None;
    edit_step(state, handles, |step| {
        let Some(tree) = step.task.moves_mut() else {
            trouble = Some("A step with text shows one position. Add a line for moves.".to_owned());
            return;
        };
        let path = actions::tree_path(&tree.children, before);
        trouble = if path.len() == before.len() {
            tree.play_uci(&path, last).err()
        } else {
            Some("This move does not follow the line.".to_owned())
        };
    });
    if let Some(trouble) = trouble {
        show(state, handles);
        state.board.status.set(trouble);
        return;
    }
    stepped(state, moves.len());
}

/// Takes the move on the board out of the line, with all that follows it.
pub fn remove_move(state: AppState, handles: &AppHandles) {
    let path = state.board.study_path.get_untracked();
    let Some((index, parent)) = path.split_last() else {
        return;
    };
    edit_step(state, handles, |step| {
        let Some(tree) = step.task.moves_mut() else {
            return;
        };
        let siblings = match tree.node_at_mut(parent) {
            Some(node) => &mut node.children,
            None => &mut tree.children,
        };
        if *index < siblings.len() {
            siblings.remove(*index);
        }
    });
    jump(state, handles, parent.to_vec());
}

pub fn set_comment(state: AppState, handles: &AppHandles, text: String) {
    let path = state.board.study_path.get_untracked();
    edit_step(state, handles, |step| {
        if let Some(tree) = step.task.moves_mut() {
            // Without a move there is nothing to say it to.
            let _ = tree.set_comment(&path, text);
        }
    });
}

/// Gives the move on the board a sign, or takes it away.
pub fn set_sign(state: AppState, handles: &AppHandles, sign: Option<MoveAnnotation>) {
    let path = state.board.study_path.get_untracked();
    edit_step(state, handles, |step| {
        if let Some(node) = step.task.moves_mut().and_then(|it| it.node_at_mut(&path)) {
            node.glyphs = sign
                .map(|sign| sign.symbol().to_owned())
                .unwrap_or_default();
            node.nag = sign.and_then(MoveAnnotation::nag);
        }
    });
    jump(state, handles, path);
}

pub fn sign(state: AppState) -> Option<MoveAnnotation> {
    let path = state.board.study_path.get();
    let sign = state
        .book
        .step(|step| step.task.moves()?.node_at(&path)?.verdict());
    sign.flatten()
}

/// Keeps the arrows and marks that the author drew with the position on the board.
pub fn drawn(state: AppState, handles: &AppHandles) {
    if !Effect::untrack(|| on_page(state)) || !is_open(state) {
        return;
    }
    let here = state.book;
    if !here.building.get_untracked() {
        return;
    }
    let shapes = state.board.game.with_untracked(|game| {
        let game = game.as_ref()?;
        Some(drawings_to_shapes(&game.arrows, &game.marks))
    });
    let path = state.board.study_path.get_untracked();
    let at_start = state.board.shown_ply() == 0;
    let Some(shapes) = shapes else { return };
    edit_step(state, handles, |step| {
        if at_start {
            step.shapes = shapes;
        } else if let Some(node) = step.task.moves_mut().and_then(|it| it.node_at_mut(&path)) {
            node.shapes = shapes;
        }
    });
}

/// Takes a course from the shelf.
pub fn delete(state: AppState, handles: &AppHandles, key: String) {
    let shown = handles.clone();
    handles.later(
        move || course_shelf::delete(&key),
        move |deleted| {
            if let Err(error) = deleted {
                state.book.message.set(error);
            }
            refresh(state, &shown);
        },
    );
}

/// What became of a file that a student opened.
pub fn received(state: AppState, handles: &AppHandles, found: Result<Received, String>) {
    let here = state.book;
    here.message.set(match found {
        Ok(found) => {
            let (title, maker) = (&found.title, &found.maker);
            match &found.greeting {
                Greeting::Own => format!("“{title}” is your own course. It is back on the shelf."),
                Greeting::Known => format!("“{title}” by {} is on the shelf.", maker.name),
                Greeting::First => format!(
                    "“{title}” by {} is on the shelf. It is the first course from this author. \
                     Their fingerprint is {}: compare it with what the author tells you.",
                    maker.name, maker.fingerprint
                ),
                Greeting::SameName { other } => format!(
                    "Careful: “{title}” names {} as its author, but it was not made with the key \
                     of the {} you know. That one is {other}, this one is {}. Ask the author \
                     before you trust it.",
                    maker.name, maker.name, maker.fingerprint
                ),
            }
        }
        Err(error) => error,
    });
    refresh(state, handles);
}

/// Gives this computer the key it had before.
pub fn restore(state: AppState, handles: &AppHandles, code: String) {
    let here = state.book;
    let shown = handles.clone();
    handles.later(
        move || Computer::restore(&code),
        move |computer| {
            here.message.set(match computer {
                Ok(_) => {
                    here.code.set(None);
                    "This computer has its key back.".to_owned()
                }
                Err(error) => error,
            });
            refresh(state, &shown);
        },
    );
}

pub fn show_code(state: AppState, handles: &AppHandles) {
    let here = state.book;
    handles.later(course_shelf::recovery_code, move |code| match code {
        Ok(code) => here.code.set(Some(code)),
        Err(error) => here.message.set(error),
    });
}

#[cfg(test)]
mod tests {
    use floem::prelude::*;
    use floem::ui_events::keyboard::{Code, NamedKey};
    use mujrim_study::coursebook::{Place, Task};

    use super::super::harness::TestApp;
    use super::Kind;
    use crate::app_core::arrows::ArrowColor;
    use crate::app_core::course_shelf::{self, test_support};
    use crate::app_core::settings::{Screen, StudyTab};

    fn shelf() -> TestApp {
        let mut app = TestApp::open();
        app.click("Learn");
        app.click("Courses");
        assert_eq!(
            app.state.settings.with_untracked(|it| it.study_tab),
            StudyTab::Courses
        );
        app
    }

    fn go(app: &mut TestApp, step: usize) {
        let state = app.state.on(Screen::Learn);
        super::go_to(state, &app.handles, Place { chapter: 0, step });
        app.settle();
    }

    fn student() -> TestApp {
        let secret = locker::Secret::new().unwrap();
        let path = test_support::from_elsewhere("Centre", "Nora", &secret);
        let found = course_shelf::receive(&path).unwrap();
        let mut app = shelf();
        assert!(app.shows("made for Emil"), "{:?}", app.texts());
        app.click("Study");
        assert!(
            app.state
                .book
                .open
                .with_untracked(|it| it.as_ref().unwrap().key == found.key)
        );
        app
    }

    #[test]
    fn a_student_goes_through_a_course() {
        let mut app = student();
        assert!(app.shows("By Nora · made for Emil"));
        assert!(app.shows("Pieces need room."));
        app.click("Next");
        // The line is shown, then played from memory.
        assert!(app.shows("A quiet start."));
        app.click("Play it from memory");
        assert!(!app.shows("A quiet start."), "the line is hidden");
        app.play("d2d4");
        assert!(
            app.shows("Right. Go on. A quiet start."),
            "{:?}",
            app.texts()
        );
        app.play("c2c4");
        assert!(app.shows("That is it."));
        app.click("Next");
        // Another move is wrong, and the author says why.
        app.play("g1f3");
        assert!(app.shows("One more try."), "{:?}", app.texts());
        app.window
            .advance_clock(super::super::practice::REFUSED_FOR);
        app.settle();
        assert!(app.shows("One more try."), "it still says so");
        assert!(
            app.board(Screen::Learn)
                .move_log
                .with_untracked(Vec::is_empty)
        );
        app.click("Hint");
        assert!(app.shows("Take the centre."));
        app.play("e2e4");
        app.play("d1h5");
        assert!(app.shows("Too early."), "{:?}", app.texts());
        // That was the last try, so the answer takes its place.
        app.window
            .advance_clock(super::super::practice::REFUSED_FOR);
        app.settle();
        let moves = app.board(Screen::Learn).move_log.get_untracked();
        assert_eq!(moves, ["e2e4", "e7e5", "g1f3"]);
        app.click("Next");
        app.click("The centre");
        assert!(app.shows("It opens lines."));
        let progress = app
            .state
            .book
            .open
            .with_untracked(|open| open.as_ref().unwrap().progress.clone());
        let solved = [1, 2, 3, 4].map(|step| progress.steps[&step].solved);
        assert_eq!(solved, [true, true, false, true]);
        app.click("Next");
        assert!(app.shows("You are through with this course."));
        assert!(app.shows("3 of 4 steps done"), "{:?}", app.texts());
    }

    #[test]
    fn what_was_failed_comes_back_later() {
        let mut app = student();
        go(&mut app, 2);
        app.click("Show the answer");
        let (course, progress) = app.state.book.open.with_untracked(|open| {
            let open = open.as_ref().unwrap();
            (open.course.clone(), open.progress.clone())
        });
        let today = crate::app_core::logic::today_day();
        assert_eq!(progress.due(&course, today + 1), [3]);
    }

    #[test]
    fn no_engine_helps_while_a_task_waits() {
        let mut app = student();
        let state = app.state.on(Screen::Learn);
        go(&mut app, 2);
        assert!(super::is_task_open(state));
        app.click("Show the answer");
        assert!(!super::is_task_open(state));
    }

    #[test]
    fn a_task_is_answered_at_the_end_of_its_line_only() {
        let mut app = student();
        go(&mut app, 2);
        app.play("e2e4");
        let moves = |app: &TestApp| app.board(Screen::Learn).move_log.get_untracked();
        let before = moves(&app);
        assert!(!before.is_empty());
        app.press(NamedKey::ArrowUp, Code::ArrowUp);
        app.play("d2d4");
        assert_eq!(moves(&app), before);
    }

    #[test]
    fn an_author_writes_a_course_by_playing() {
        let mut app = shelf();
        app.click("Write a course");
        let state = app.state.on(Screen::Learn);
        let handles = app.handles.clone();
        assert!(state.book.building.get_untracked());
        super::add_step(state, &handles, Kind::Exercise);
        app.settle();
        app.play("e2e4");
        app.play("e7e5");
        super::set_comment(state, &handles, "The best reply.".to_owned());
        // Another move in the first position is a variation.
        app.press(NamedKey::Home, Code::Home);
        super::jump(state, &handles, Vec::new());
        app.settle();
        app.play("d2d4");
        let task = state.book.step_now(|step| step.task.clone()).unwrap();
        let Task::Find { moves, .. } = &task else {
            panic!("an exercise, not {task:?}");
        };
        assert_eq!(moves.children.len(), 2);
        assert_eq!(moves.children[0].children[0].comment, "The best reply.");
        super::save(state, &handles);
        app.settle();
        let kept = course_shelf::shelf(0).courses;
        let kept = course_shelf::open(&kept[0].key).unwrap();
        assert_eq!(kept.course.steps().next().unwrap().1.task, task);
        assert!(kept.course.gaps().is_empty());
    }

    #[test]
    fn what_is_drawn_belongs_to_the_position() {
        let mut app = shelf();
        app.click("Write a course");
        let state = app.state.on(Screen::Learn);
        let handles = app.handles.clone();
        super::add_step(state, &handles, Kind::Line);
        app.settle();
        app.play("e2e4");
        let draw = |from: types::Square, to: types::Square| {
            state.board.game.update(|game| {
                let game = game.as_mut().unwrap();
                game.arrow_start = Some(from);
                game.finish_arrow(to, ArrowColor::Green);
            });
            super::drawn(state, &handles);
        };
        draw(types::Square::E4, types::Square::E5);
        super::jump(state, &handles, Vec::new());
        app.settle();
        let arrows = || {
            state
                .board
                .game
                .with_untracked(|it| it.as_ref().unwrap().arrows.len())
        };
        assert_eq!(arrows(), 0, "the first position has none");
        draw(types::Square::D2, types::Square::D4);
        super::jump(state, &handles, vec![0]);
        app.settle();
        let step = state.book.step_now(Clone::clone).unwrap();
        assert_eq!(step.shapes, ["cal:Gd2d4"]);
        assert_eq!(step.task.moves().unwrap().children[0].shapes, ["cal:Ge4e5"]);
    }

    #[test]
    fn a_field_writes_into_the_course() {
        let mut app = shelf();
        app.click("Write a course");
        app.state.book.desk.set(super::Desk::About);
        app.settle();
        let field = app.text_inputs()[0];
        app.click_at(field);
        app.press(NamedKey::End, Code::End);
        app.type_text("s");
        let title = app
            .state
            .book
            .open
            .with_untracked(|it| it.as_ref().unwrap().course.title.clone());
        assert_eq!(title, "My courses");
    }

    #[test]
    fn a_course_for_everyone_asks_for_no_student() {
        let mut app = shelf();
        app.click("Write a course");
        app.state.book.desk.set(super::Desk::Give);
        app.settle();
        assert!(app.shows("Key of the student"));
        app.click("Anyone with Mujrim");
        assert!(app.state.book.for_everyone.get_untracked());
        assert!(!app.shows("Key of the student"));
        assert!(app.texts().iter().any(|text| text.contains("open source")));
        app.click("One student");
        assert!(app.shows("Key of the student"));
    }

    #[test]
    fn a_step_can_begin_anywhere() {
        let mut app = shelf();
        app.click("Write a course");
        let state = app.state.on(Screen::Learn);
        let handles = app.handles.clone();
        super::add_step(state, &handles, Kind::Exercise);
        app.settle();
        let fen = "6k1/5ppp/8/8/8/8/5PPP/3R2K1 w - - 0 1";
        state.board.edit_fen.set(fen.to_owned());
        super::actions::apply_edit_fen(state, &handles);
        super::use_position(state, &handles);
        app.settle();
        app.play("d1d8");
        let step = state.book.step_now(Clone::clone).unwrap();
        assert_eq!(step.fen, fen);
        assert_eq!(step.task.moves().unwrap().mainline(), ["d1d8"]);
    }

    /// Every page of a course has to be read at every size, in the dark and in the light.
    #[test]
    fn every_page_of_a_course_can_be_read() {
        use super::Desk;
        use crate::app_core::palette::READABLE;
        use crate::app_core::settings::Appearance;
        for size in [
            (360.0, 640.0),
            super::super::harness::DEFAULT_SIZE,
            (2440.0, 1340.0),
        ] {
            for light in [false, true] {
                let mut app = TestApp::open_with(size, move |state, _| {
                    state.settings.update(|settings| {
                        settings.appearance = if light {
                            Appearance::Light
                        } else {
                            Appearance::Dark
                        };
                    });
                });
                let key = course_shelf::save(&mut test_support::small("Centre", "Nora")).unwrap();
                app.state.screen.set(Screen::Learn);
                let check = |app: &mut TestApp, what: String| {
                    app.settle();
                    assert_eq!(app.cut_text(), [""; 0], "{what} at {size:?}");
                    let mut faint = app.faint_text(READABLE.into());
                    // What is printed on a board has the colours of its squares.
                    faint.retain(|text| !text.text.contains("Canvas"));
                    assert_eq!(faint, [], "{what} at {size:?}");
                };
                for building in [false, true] {
                    super::open(app.state, &app.handles, &key, building);
                    for step in 0..4 {
                        go(&mut app, step);
                        check(&mut app, format!("step {step}, building: {building}"));
                    }
                }
                let everyone = app.state.book.for_everyone;
                everyone.set(!everyone.get_untracked());
                for desk in Desk::ALL {
                    app.state.book.desk.set(desk);
                    check(&mut app, desk.to_string());
                }
            }
        }
    }

    #[test]
    fn an_open_course_at_rest_does_nothing() {
        use std::time::Duration;
        let mut app = TestApp::open();
        let key = course_shelf::save(&mut test_support::small("Centre", "Nora")).unwrap();
        app.state.screen.set(Screen::Learn);
        for building in [false, true] {
            super::open(app.state, &app.handles, &key, building);
            app.settle();
            app.window.advance_clock(Duration::from_secs(3));
            app.window.counts();
            app.window.advance_clock(Duration::from_secs(2));
            assert_eq!(app.window.counts(), Default::default(), "{building}");
        }
    }
}
