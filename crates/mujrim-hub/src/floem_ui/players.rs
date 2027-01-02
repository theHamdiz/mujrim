//! Opponents: fetching the games of somebody, studying them, and bringing what was found to the
//! other screens.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use floem::prelude::*;
use mujrim_study::opening::{PrepSide, START_FEN};
use mujrim_study::puzzles::Theme;
use mujrim_study::scouting::{PlayerGame, Speed};
use updater::games::Site;

use crate::app_core::choices::LastChoices;
use crate::app_core::logic;
use crate::app_core::players::{self, Account, Amount, Crew, Fetched, Moment, Player, Study};
use crate::app_core::settings::Screen;

use super::state::{AppHandles, AppState};
use super::{actions, explore, practice, remote};

const LOOK_EVERY: Duration = Duration::from_millis(200);
/// How many lost games an engine looks at in one go.
pub const LOOKED_AT: usize = 20;

/// The pages about one player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Plan,
    Openings,
    Tactics,
    Losses,
    Results,
}

impl Page {
    pub const ALL: [Self; 5] = [
        Self::Plan,
        Self::Openings,
        Self::Tactics,
        Self::Losses,
        Self::Results,
    ];
}

impl std::fmt::Display for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Plan => "Plan",
            Self::Openings => "Openings",
            Self::Tactics => "Tactics and trades",
            Self::Losses => "Losing moves",
            Self::Results => "Results",
        })
    }
}

#[derive(Clone, Copy)]
pub struct PlayersState {
    pub known: RwSignal<Vec<Player>>,
    /// How many games of the player shown cannot be studied.
    pub left_out: RwSignal<usize>,
    pub site: RwSignal<Site>,
    pub name: RwSignal<String>,
    pub amount: RwSignal<Amount>,
    /// Whose games are studied.
    pub shown: RwSignal<Option<Account>>,
    pub page: RwSignal<Page>,
    /// All of the games, and what those of the chosen speed say.
    games: RwSignal<Arc<Vec<PlayerGame>>>,
    pub speed: RwSignal<Option<Speed>>,
    pub study: RwSignal<Arc<Study>>,
    pub reading: RwSignal<bool>,
    /// The colour to prepare an opening for.
    pub with_white: RwSignal<bool>,
    pub moments: RwSignal<Vec<Moment>>,
    /// Whose games are being fetched, and how many have arrived.
    pub fetching: RwSignal<Option<Account>>,
    pub arrived: RwSignal<usize>,
    /// How many lost games the engine has looked at, while it does.
    pub looked_at: RwSignal<Option<usize>>,
    pub notice: RwSignal<String>,
    stop_fetch: RwSignal<Arc<AtomicBool>>,
    stop_engine: RwSignal<Arc<AtomicBool>>,
}

impl PlayersState {
    pub fn new(last: &LastChoices) -> Self {
        Self {
            known: RwSignal::new(Vec::new()),
            left_out: RwSignal::new(0),
            site: RwSignal::new(last.player_site),
            name: RwSignal::new(String::new()),
            amount: RwSignal::new(last.player_amount),
            shown: RwSignal::new(None),
            page: RwSignal::new(Page::default()),
            games: RwSignal::default(),
            speed: RwSignal::new(None),
            study: RwSignal::default(),
            reading: RwSignal::new(false),
            with_white: RwSignal::new(true),
            moments: RwSignal::new(Vec::new()),
            fetching: RwSignal::new(None),
            arrived: RwSignal::new(0),
            looked_at: RwSignal::new(None),
            notice: RwSignal::new(String::new()),
            stop_fetch: RwSignal::default(),
            stop_engine: RwSignal::default(),
        }
    }

    /// The speeds of the games that are here.
    pub fn speeds(self) -> Vec<Speed> {
        self.games.with(|games| {
            let has = |speed: &Speed| games.iter().any(|game| game.speed == Some(*speed));
            Speed::ALL.into_iter().filter(has).collect()
        })
    }
}

/// The accounts of the person who uses the app.
pub fn own_accounts(state: AppState) -> Vec<Account> {
    state
        .settings
        .with(|settings| players::own_accounts(&settings.accounts))
}

pub fn is_own(state: AppState, account: &Account) -> bool {
    own_accounts(state).iter().any(|own| own.is(account))
}

/// Shows the screen with everybody whose games are here.
pub fn open_screen(state: AppState, handles: &AppHandles) {
    let shown = handles.clone();
    handles.later(players::list, move |known| {
        let first = known.first().map(|player| player.account.clone());
        state.players.known.set(known);
        if state.players.shown.with_untracked(Option::is_none)
            && let Some(first) = first
        {
            show(state, &shown, first);
        }
    });
    state.screen.set(Screen::Players);
}

/// Studies the games of somebody that are here.
pub fn show(state: AppState, handles: &AppHandles, account: Account) {
    let here = state.players;
    stop_engine(state);
    here.shown.set(Some(account.clone()));
    here.speed.set(None);
    here.moments.set(Vec::new());
    here.games.set(Arc::default());
    here.left_out.set(0);
    here.study.set(Arc::default());
    here.reading.set(true);
    let asked = account.clone();
    let read = move || {
        let games = players::read(&account);
        let study = players::study(&games, None);
        (games, study)
    };
    let started = handles.ask("mujrim-players", read, move |(games, study)| {
        if here
            .shown
            .with_untracked(|shown| shown.as_ref() != Some(&asked))
        {
            return;
        }
        let all = here.known.with_untracked(|known| {
            let player = known.iter().find(|player| player.account == asked);
            player.map_or(0, |player| player.games)
        });
        here.left_out.set(all.saturating_sub(games.len()));
        here.games.set(Arc::new(games));
        here.study.set(Arc::new(study));
        here.reading.set(false);
    });
    if !started {
        here.reading.set(false);
    }
}

pub fn choose_speed(state: AppState, handles: &AppHandles, speed: Option<Speed>) {
    let here = state.players;
    if here.speed.get_untracked() == speed {
        return;
    }
    stop_engine(state);
    here.speed.set(speed);
    here.moments.set(Vec::new());
    let games = here.games.get_untracked();
    let asked = here.shown.get_untracked();
    handles.ask(
        "mujrim-players",
        move || players::study(&games, speed),
        move |study| {
            let same = here.shown.get_untracked() == asked && here.speed.get_untracked() == speed;
            if same {
                here.study.set(Arc::new(study));
            }
        },
    );
}

/// Fetches the games of the name in the field.
pub fn fetch_typed(state: AppState, handles: &AppHandles) {
    let here = state.players;
    let account = here
        .name
        .with_untracked(|name| Account::new(here.site.get_untracked(), name));
    match account {
        Ok(account) => fetch(state, handles, account),
        Err(error) => here.notice.set(error),
    }
}

/// Fetches the games of somebody, or those that are new, and studies them.
pub fn fetch(state: AppState, handles: &AppHandles, account: Account) {
    let then = handles.clone();
    let asked = account.clone();
    fetch_then(state, handles, account, move |fetched| {
        fetched_games(state, &then, asked, fetched);
    });
}

/// Fetches the games of somebody and hands on how it went. Nothing happens while another fetch
/// goes on.
pub fn fetch_then(
    state: AppState,
    handles: &AppHandles,
    account: Account,
    then: impl FnOnce(Result<Fetched, String>) + 'static,
) {
    let here = state.players;
    if here.fetching.with_untracked(Option::is_some) {
        return;
    }
    let stop = Arc::<AtomicBool>::default();
    let count = Arc::<AtomicUsize>::default();
    here.stop_fetch.set(stop.clone());
    here.arrived.set(0);
    here.notice.set(String::new());
    here.fetching.set(Some(account.clone()));
    let amount = here.amount.get_untracked();
    let job = {
        let count = count.clone();
        move || {
            let tell = |games| count.store(games, Ordering::Relaxed);
            let fetched = players::fetch(&players::hosts(), &account, amount, &stop, tell);
            (fetched, players::list())
        }
    };
    let started = handles.ask("mujrim-fetch", job, move |(fetched, known)| {
        here.fetching.set(None);
        here.known.set(known);
        then(fetched);
    });
    if started {
        follow_fetch(state, count);
    } else {
        here.fetching.set(None);
    }
}

fn follow_fetch(state: AppState, count: Arc<AtomicUsize>) {
    if state.players.fetching.with_untracked(Option::is_none) {
        return;
    }
    let arrived = count.load(Ordering::Relaxed);
    if state.players.arrived.get_untracked() != arrived {
        state.players.arrived.set(arrived);
    }
    Timer::after(LOOK_EVERY, move || follow_fetch(state, count));
}

fn fetched_games(
    state: AppState,
    handles: &AppHandles,
    account: Account,
    fetched: Result<Fetched, String>,
) {
    let here = state.players;
    match fetched {
        Ok(done) => {
            let new = logic::counted(done.new, "new game");
            here.notice.set(match (done.stopped, done.games) {
                (true, _) => format!("Stopped. {new} arrived and are kept."),
                (false, 0) => format!("{} has no public games there.", account.name),
                (false, _) => format!("{new}. {} in all.", logic::counted(done.games, "game")),
            });
            here.name.set(String::new());
            if is_own(state, &account) && done.new > 0 {
                keep_in_library(state, handles, account.clone(), done.arrived);
            }
            if done.games > 0 {
                show(state, handles, account);
            }
        }
        Err(error) => here.notice.set(error),
    }
}

pub fn stop_fetch(state: AppState) {
    state
        .players
        .stop_fetch
        .with_untracked(|stop| stop.store(true, Ordering::Relaxed));
}

/// The own games can be reviewed like all others.
pub fn keep_in_library(state: AppState, handles: &AppHandles, account: Account, newest: usize) {
    let then = handles.clone();
    handles.ask(
        "mujrim-own-games",
        move || players::for_library(&account, newest),
        move |parts| {
            let last = parts.len();
            for (number, part) in parts.into_iter().enumerate() {
                let shown = then.clone();
                then.library(
                    move |library| library.import_pgn_text(&part),
                    move |added| match added {
                        Err(error) => state.players.notice.set(error),
                        Ok(_) if number + 1 == last => {
                            actions::refresh_study(state.on(Screen::Review), &shown);
                        }
                        Ok(_) => {}
                    },
                );
            }
        },
    );
}

/// Removes somebody from the list, with the games.
pub fn forget(state: AppState, handles: &AppHandles, account: Account) {
    let here = state.players;
    if here
        .shown
        .with_untracked(|shown| shown.as_ref() == Some(&account))
    {
        stop_engine(state);
        here.shown.set(None);
    }
    let remove = move || (players::forget(&account), players::list());
    handles.later(remove, move |(removed, known)| {
        here.known.set(known);
        if let Err(error) = removed {
            here.notice.set(error);
        }
    });
}

/// Keeps up with the games of somebody, or no longer.
pub fn watch(state: AppState, handles: &AppHandles, account: Account, on: bool) {
    let here = state.players;
    let change = move || (players::watch(&account, on), players::list());
    handles.later(change, move |(changed, known)| {
        here.known.set(known);
        if let Err(error) = changed {
            here.notice.set(error);
        }
    });
}

/// Lets the engine of the Analysis screen find the moves that lost the newest games.
pub fn look_at_losses(state: AppState, handles: &AppHandles) {
    let here = state.players;
    if here.looked_at.with_untracked(Option::is_some) {
        return;
    }
    if Effect::untrack(|| remote::engines_rest(state)) {
        return here.notice.set(remote::ENGINES_REST.to_owned());
    }
    let Some(engine) = Effect::untrack(|| explore::chosen(state))
        .into_iter()
        .next()
    else {
        here.notice.set(
            "No engine is installed. The Engines page of Develop shows where they belong."
                .to_owned(),
        );
        return;
    };
    let stop = Arc::<AtomicBool>::default();
    let found = Arc::<Mutex<(usize, Vec<Moment>)>>::default();
    here.stop_engine.set(stop.clone());
    here.moments.set(Vec::new());
    here.notice.set(String::new());
    here.looked_at.set(Some(0));
    let study = here.study.get_untracked();
    let job = {
        let (stop, found) = (stop.clone(), found.clone());
        move || {
            let start = || players::start_one_of_many(&engine.path);
            let tell = |_, moment: Option<Moment>| {
                let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
                found.0 += 1;
                found.1.extend(moment);
                found.1.sort_by_key(|moment| moment.game);
            };
            let lost = players::newest_lost(&study.games, LOOKED_AT);
            players::moments(&lost, &Crew::new(&engine.name, &start), &stop, tell)
        }
    };
    let news = found.clone();
    let started = handles.ask("mujrim-losses", job, {
        let stop = stop.clone();
        move |ended| {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            take_news(state, &news);
            here.looked_at.set(None);
            if let Err(error) = ended {
                here.notice.set(format!("The engine stopped: {error}"));
            }
        }
    });
    if started {
        follow_engine(state, stop, found);
    } else {
        here.looked_at.set(None);
    }
}

fn take_news(state: AppState, found: &Mutex<(usize, Vec<Moment>)>) {
    let here = state.players;
    let found = found.lock().unwrap_or_else(PoisonError::into_inner);
    if here.looked_at.get_untracked() != Some(found.0) {
        here.looked_at.set(Some(found.0));
    }
    if here.moments.with_untracked(Vec::len) != found.1.len() {
        here.moments.set(found.1.clone());
    }
}

fn follow_engine(state: AppState, stop: Arc<AtomicBool>, found: Arc<Mutex<(usize, Vec<Moment>)>>) {
    let running = state.players.looked_at.with_untracked(Option::is_some);
    if !running || stop.load(Ordering::Relaxed) {
        return;
    }
    take_news(state, &found);
    Timer::after(LOOK_EVERY, move || follow_engine(state, stop, found));
}

/// Ends the search for losing moves. What was found stays.
pub fn stop_engine(state: AppState) {
    state
        .players
        .stop_engine
        .with_untracked(|stop| stop.store(true, Ordering::Relaxed));
    state.players.looked_at.set(None);
}

/// Shows a line on the board of Analysis, from the side that plays it.
pub fn show_line(state: AppState, handles: &AppHandles, moves: &[String], white: bool) {
    show_moves(state, handles, moves, moves.len(), white);
}

/// Shows one of the games at a place, seen by the one who played against them.
pub fn show_game(state: AppState, handles: &AppHandles, game: usize, ply: usize) {
    let study = state.players.study.get_untracked();
    if let Some(game) = study.games.get(game) {
        show_moves(state, handles, &game.moves.to_vec(), ply, !game.white);
    }
}

fn show_moves(state: AppState, handles: &AppHandles, moves: &[String], ply: usize, white: bool) {
    let analysis = state.open(Screen::Analysis);
    match analysis
        .board
        .show_line(START_FEN.to_owned(), moves.to_vec(), ply)
    {
        Ok(()) => {
            analysis.board.face(white);
            actions::view_ply(analysis, handles, ply);
        }
        Err(error) => state.players.notice.set(error),
    }
}

/// Learns a line by heart.
pub fn practise_line(state: AppState, handles: &AppHandles, moves: &[String], white: bool) {
    let side = side_of(white);
    if let Err(error) = practice::drill(state, handles, START_FEN, moves, side) {
        state.players.notice.set(error);
    }
}

const fn side_of(white: bool) -> PrepSide {
    if white {
        PrepSide::White
    } else {
        PrepSide::Black
    }
}

/// Puts a line with the other prepared ones.
pub fn save_line(
    state: AppState,
    handles: &AppHandles,
    opening: Option<&str>,
    moves: Vec<String>,
    white: bool,
) {
    let here = state.players;
    let shown = here.shown.get_untracked();
    let against = shown.map_or_else(String::new, |account| account.name);
    let name = format!("{} against {against}", opening.unwrap_or("Line"));
    let line = logic::save_current_line(
        name,
        side_of(white),
        START_FEN.to_owned(),
        moves,
        String::new(),
    );
    let line = match line {
        Ok(line) => line,
        Err(error) => return here.notice.set(error),
    };
    let saved = format!("“{}” is in Repertoire, under My lines.", line.name);
    handles.library(
        move |library| library.save_line(&line),
        move |result| here.notice.set(result.err().unwrap_or(saved)),
    );
    actions::refresh_saved_lines(state, handles);
}

/// Goes on with new puzzles of a theme.
pub fn practise_theme(state: AppState, handles: &AppHandles, theme: Theme) {
    state.practice.choice.update(|choice| {
        choice.theme = Some(theme);
        choice.opening = None;
    });
    practice::begin(state.on(Screen::Learn), handles, practice::Source::New);
}

/// Turns the losing moves into puzzles that come back.
pub fn keep_moments(state: AppState, handles: &AppHandles) {
    let here = state.players;
    let added = {
        let mut training = handles.training.borrow_mut();
        let Some(store) = training.as_mut() else {
            let text = "The puzzle collection could not be opened.";
            return here.notice.set(text.to_owned());
        };
        let puzzles = here
            .moments
            .with_untracked(|found| found.iter().map(Moment::puzzle).collect::<Vec<_>>());
        store.add_all(puzzles)
    };
    actions::refresh_training_due(state, handles);
    here.notice.set(match added {
        Ok(0) => "These positions are in Learn already.".to_owned(),
        Ok(count) => format!("{} added to Learn.", logic::counted(count, "puzzle")),
        Err(error) => format!("The puzzles could not be saved: {error}"),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::players::tests::{ada, game, keep, review_lost_game};
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp};

    fn prepared(_: AppState, _: &AppHandles) {
        keep(
            &(0..12)
                .map(|number| game(number, number < 8))
                .collect::<Vec<_>>(),
        );
    }

    fn opened() -> TestApp {
        let mut app = TestApp::open_with(DEFAULT_SIZE, prepared);
        app.click("Opponents");
        app.settle();
        app
    }

    #[test]
    fn the_page_shows_how_to_beat_somebody() {
        let mut app = opened();
        let shown = app.state.players.shown.get_untracked();
        assert!(shown.is_some_and(|shown| shown.is(&ada())));
        assert!(app.shows("How to beat them"));
        app.click("Tactics and trades");
        assert!(app.shows("How they get mated"));
        app.click("Results");
        assert!(app.shows("Their openings"), "{:?}", app.texts());
    }

    #[test]
    fn own_games_lead_to_the_puzzles_that_help() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, |state, handles| {
            prepared(state, handles);
            state
                .settings
                .update(|settings| settings.accounts.lichess = ada().name);
        });
        app.click("Opponents");
        app.settle();
        assert!(app.shows("What to work on"), "{:?}", app.texts());
        assert!(!app.shows("How to beat them"));
        let solve = "Solve: attack on f2 or f7";
        app.scroll_to(floem::kurbo::Point::new(800.0, 600.0), solve);
        app.click(solve);
        assert_eq!(app.state.screen.get_untracked(), Screen::Learn);
        let board = app.board(Screen::Learn);
        let given = board.active_puzzle.get_untracked().expect("a puzzle");
        assert!(given.puzzle.themes.iter().any(|theme| theme.contains("f2")));
    }

    #[test]
    fn games_that_cannot_be_used_are_counted() {
        let app = {
            let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| {
                let other = "[Event \"Casual game\"]\n[Variant \"From Position\"]\n\
                             [FEN \"4k3/8/8/8/8/8/4P3/4K3 w - - 0 1\"]\n[SetUp \"1\"]\n";
                let odd = game(20, true).replacen("[Event \"Rated blitz game\"]\n", other, 1);
                keep(&[game(1, true), game(2, false), odd]);
            });
            app.click("Opponents");
            app.settle();
            app
        };
        assert!(app.shows("Lichess · 1 game is not used: a variant, or no moves"));
    }

    #[test]
    fn a_lost_game_opens_on_the_board_of_analysis() {
        let mut app = opened();
        app.click("Tactics and trades");
        app.click("Game 1");
        assert_eq!(app.state.screen.get_untracked(), Screen::Analysis);
        let board = app.board(Screen::Analysis);
        assert!(!board.move_log.with_untracked(Vec::is_empty));
    }

    #[test]
    fn a_name_that_cannot_be_one_is_told_at_once() {
        let mut app = opened();
        app.state.players.name.set("no such name".to_owned());
        app.click("Get games");
        assert!(app.state.players.fetching.get_untracked().is_none());
        assert!(app.shows("Enter a username of Lichess"));
    }

    #[test]
    fn a_site_that_cannot_be_reached_leaves_the_games_alone() {
        let mut app = opened();
        fetch(app.state, &app.handles.clone(), ada());
        for _ in 0..400 {
            app.settle();
            if app.state.players.fetching.get_untracked().is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(app.state.players.fetching.get_untracked().is_none());
        assert!(!app.state.players.notice.get_untracked().is_empty());
        assert_eq!(players::read(&ada()).len(), 12);
    }

    #[test]
    fn a_player_is_removed_only_after_a_yes() {
        let mut app = opened();
        app.click("Remove…");
        assert_eq!(players::list().len(), 1);
        app.click("Remove");
        app.settle();
        assert!(players::list().is_empty());
        assert!(app.shows("Prepare for somebody"));
    }

    #[test]
    fn home_leads_to_a_name() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, prepared);
        app.click("Home");
        app.click("Prepare");
        assert_eq!(app.state.screen.get_untracked(), Screen::Players);
        assert!(app.state.players.fetching.get_untracked().is_none());
    }

    #[test]
    fn losing_moves_become_puzzles_once() {
        let app = opened();
        review_lost_game();
        let games = players::read(&ada());
        let engine = || Err("no engine".to_owned());
        let mut found = Vec::new();
        players::moments(
            &players::newest_lost(&games, 1),
            &Crew::new("Test", &engine),
            &AtomicBool::default(),
            |_, one| {
                found.extend(one);
            },
        )
        .expect("the review is there");
        app.state.players.moments.set(found);
        keep_moments(app.state, &app.handles);
        let notice = app.state.players.notice;
        assert_eq!(notice.get_untracked(), "1 puzzle added to Learn.");
        keep_moments(app.state, &app.handles);
        assert_eq!(
            notice.get_untracked(),
            "These positions are in Learn already."
        );
    }
}
