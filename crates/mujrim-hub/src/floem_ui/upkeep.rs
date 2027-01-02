//! Keeping up with the games of the person here and of those who are watched, beside the window.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use floem::prelude::*;

use crate::app_core::logic;
use crate::app_core::memory;
use crate::app_core::players::{self, Account, Crew, Exercise, Lesson};
use crate::app_core::settings::AppSettings;
use crate::app_core::tournament_live::EventPhase;
use crate::app_core::upkeep::{
    self, Forecast, Found, Games, Learned, LooksAt, Person, Progress, Upkeep,
};

use super::players as window;
use super::state::{AppHandles, AppState};
use super::{actions, explore, remote, widgets};

const LOOK_EVERY: Duration = Duration::from_millis(200);
/// The start of the app comes first.
const FIRST: Duration = Duration::from_secs(10);
/// A computer that slept does not know how long. So it looks at the clock this often.
const LONGEST: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy)]
pub struct UpkeepState {
    /// What the own games taught, by account.
    pub learned: RwSignal<Arc<Vec<Learned>>>,
    /// What is going on, from the first question to the last game an engine looks at.
    pub doing: RwSignal<Option<Progress>>,
    pub notice: RwSignal<String>,
    /// The first page of the app, which asks where the person plays.
    pub welcome: RwSignal<bool>,
    /// When the games of somebody were last asked for, however that ended.
    tried: RwSignal<HashMap<Account, u64>>,
    stop: RwSignal<Arc<AtomicBool>>,
    /// Whether the engines go on as soon as they may: nobody else needs the computer then.
    rests: RwSignal<bool>,
    /// Whether the engines were ended for somebody else before they had seen every game.
    cut_off: RwSignal<bool>,
    /// Counts the plans, so that only the newest one is followed.
    plan: RwSignal<u64>,
}

impl Default for UpkeepState {
    fn default() -> Self {
        Self {
            learned: RwSignal::default(),
            doing: RwSignal::new(None),
            notice: RwSignal::new(String::new()),
            welcome: RwSignal::new(false),
            tried: RwSignal::default(),
            stop: RwSignal::default(),
            rests: RwSignal::new(false),
            cut_off: RwSignal::new(false),
            plan: RwSignal::new(0),
        }
    }
}

/// Shows what is known from before, and looks for new games whenever it is time.
pub fn follow(state: AppState, handles: AppHandles) {
    let here = state.upkeep;
    let handles_for_rest = handles.clone();
    let known = || (upkeep::learned(), players::list());
    handles.later(known, move |(learned, known)| {
        here.learned.set(Arc::new(learned));
        state.players.known.set(known);
    });
    let new_here = state.settings.with_untracked(AppSettings::is_new_here);
    here.welcome.set(new_here);
    let wanted = Memo::new(move |_| {
        // A name that is still being typed is nobody.
        let typing = state.show_options.get() || here.welcome.get();
        let own = window::own_accounts(state);
        (!typing).then(|| (state.settings.with(|settings| settings.upkeep), own))
    });
    Effect::new(move |_| {
        wanted.track();
        state.players.known.track();
        // Tests say when.
        if !cfg!(test) {
            plan(state, &handles, FIRST);
        }
    });
    let then = handles_for_rest;
    let busy = Memo::new(move |_| others_need_it(state));
    Effect::new(move |_| {
        if busy.get() {
            rest(state);
        } else if here.rests.get_untracked() {
            here.rests.set(false);
            look(state, &then, people(state));
        }
    });
}

/// Whether the engines have to leave the computer alone: for an event, or because a person plays
/// on a server.
fn others_need_it(state: AppState) -> bool {
    let event = state
        .tournament_snapshot
        .with(|event| event.phase() == EventPhase::Running);
    event || remote::engines_rest(state)
}

/// Lets the engines pause until nothing else needs the computer.
fn rest(state: AppState) {
    let here = state.upkeep;
    let looks = here
        .doing
        .with_untracked(|doing| doing.as_ref().is_some_and(|doing| doing.looked.is_some()));
    if looks {
        here.rests.set(true);
        here.cut_off.set(true);
        stop_now(state);
    }
}

fn people(state: AppState) -> Vec<Person> {
    let own = Effect::untrack(|| window::own_accounts(state));
    let usual = state.players.amount.get_untracked();
    let wanted = state.settings.with_untracked(|settings| settings.upkeep);
    let learned = state.upkeep.learned.get_untracked();
    let known = state.players.known;
    known.with_untracked(|known| upkeep::people(&own, known, &learned, wanted, usual))
}

/// Waits until somebody's games should be looked for again, at least for `least`.
fn plan(state: AppState, handles: &AppHandles, least: Duration) {
    let here = state.upkeep;
    let number = here.plan.get_untracked() + 1;
    here.plan.set(number);
    let Some(next) = waits(state).into_iter().map(|(_, wait)| wait).min() else {
        return;
    };
    let handles = handles.clone();
    Timer::after(next.clamp(least, LONGEST), move || {
        if here.plan.get_untracked() != number {
            return;
        }
        let typing = state.show_options.get_untracked() || here.welcome.get_untracked();
        if typing || here.doing.with_untracked(Option::is_some) {
            // Both end in a new plan.
            return;
        }
        let due = waits(state)
            .into_iter()
            .filter(|(_, wait)| wait.is_zero())
            .map(|(person, _)| person)
            .collect::<Vec<_>>();
        if due.is_empty() {
            plan(state, &handles, FIRST);
        } else {
            look(state, &handles, due);
        }
    });
}

fn waits(state: AppState) -> Vec<(Person, Duration)> {
    let Upkeep { every, .. } = state.settings.with_untracked(|settings| settings.upkeep);
    let now = upkeep::now();
    state.upkeep.tried.with_untracked(|tried| {
        people(state)
            .into_iter()
            .filter_map(|person| {
                let wait = upkeep::wait(every, &person, tried.get(&person.account).copied(), now)?;
                Some((person, wait))
            })
            .collect()
    })
}

/// Looks at the own games now.
pub fn look_at_own(state: AppState, handles: &AppHandles) {
    let own = people(state).into_iter().filter(|person| person.own);
    look(state, handles, own.collect());
}

/// All that one look at somebody's games needs from its first step to its last.
struct Round {
    stop: Arc<AtomicBool>,
    news: Arc<Mutex<Progress>>,
}

impl Round {
    fn tell(news: &Mutex<Progress>, change: impl FnOnce(&mut Progress)) {
        change(&mut news.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// Fetches the games of everybody, then lets engines look at all of them together.
fn look(state: AppState, handles: &AppHandles, people: Vec<Person>) {
    let here = state.upkeep;
    if people.is_empty() || here.doing.with_untracked(Option::is_some) {
        return;
    }
    let now = upkeep::now();
    here.tried.update(|tried| {
        tried.extend(people.iter().map(|person| (person.account.clone(), now)));
    });
    let first = Progress::of(&people);
    let round = Round {
        stop: Arc::default(),
        news: Arc::new(Mutex::new(first.clone())),
    };
    here.stop.set(round.stop.clone());
    here.cut_off.set(false);
    here.notice.set(String::new());
    here.doing.set(Some(first));
    let job = {
        let (stop, news) = (round.stop.clone(), round.news.clone());
        move || {
            let games = upkeep::fetch_all(&players::hosts(), &people, &stop, &|place, arrival| {
                Round::tell(&news, |news| news.accounts[place].1 = arrival);
            });
            let games = people.into_iter().zip(games).collect::<Vec<_>>();
            (games, upkeep::learned(), players::list())
        }
    };
    let (then, news) = (handles.clone(), round.news.clone());
    let started = handles.ask("mujrim-upkeep", job, move |(games, learned, known)| {
        here.learned.set(Arc::new(learned));
        state.players.known.set(known);
        let mut arrived = Vec::with_capacity(games.len());
        for (person, games) in games {
            match games {
                Some(Ok(games)) => {
                    take_games(state, &then, &person, &games);
                    arrived.push((person, games));
                }
                Some(Err(error)) if person.own => here.notice.set(error),
                Some(Err(_)) | None => {}
            }
        }
        look_at_games(state, &then, arrived, round);
    });
    if started {
        show_news(state, news);
    } else {
        here.doing.set(None);
    }
}

/// The games are in the library and on the page of the player before an engine sees them.
fn take_games(state: AppState, handles: &AppHandles, person: &Person, games: &Games) {
    let (account, fetched) = (&person.account, games.fetched);
    if fetched.new == 0 {
        return;
    }
    if person.own {
        window::keep_in_library(state, handles, account.clone(), fetched.arrived);
    }
    let shown = state.players.shown.get_untracked();
    let in_sight = shown.is_some_and(|shown| shown.is(account));
    if in_sight && state.players.looked_at.with_untracked(Option::is_none) {
        window::show(state, handles, account.clone());
    }
}

/// Everything is done, or as much as the person wanted.
fn finish(state: AppState, handles: &AppHandles) {
    let here = state.upkeep;
    here.doing.set(None);
    handles.later(memory::give_back, |()| {});
    if here.cut_off.get_untracked() && !here.rests.get_untracked() {
        // Whoever needed the computer was done before the engines had ended.
        here.cut_off.set(false);
        let people = people(state);
        if !people.is_empty() {
            return look(state, handles, people);
        }
    }
    if !cfg!(test) {
        plan(state, handles, FIRST);
    }
}

fn look_at_games(
    state: AppState,
    handles: &AppHandles,
    arrived: Vec<(Person, Games)>,
    round: Round,
) {
    let here = state.upkeep;
    let looks_at = state
        .settings
        .with_untracked(|settings| settings.upkeep.looks_at);
    let stopped = round.stop.load(Ordering::Relaxed);
    if arrived.is_empty() || looks_at == LooksAt::Nothing || stopped {
        return finish(state, handles);
    }
    if Effect::untrack(|| others_need_it(state)) {
        here.rests.set(true);
        return finish(state, handles);
    }
    let engine = Effect::untrack(|| explore::chosen(state))
        .into_iter()
        .next();
    let Some(engine) = engine else {
        let text = "No engine is installed, so none looked at the games.";
        here.notice.set(text.to_owned());
        return finish(state, handles);
    };
    let Round { stop, news } = round;
    let job = {
        let stop = stop.clone();
        move || {
            let start = || players::start_one_of_many(&engine.path);
            let crew = Crew::new(&engine.name, &start);
            let mut forecast = Forecast::new(Instant::now());
            let (people, games): (Vec<_>, Vec<_>) = arrived.into_iter().unzip();
            let (found, problem) = upkeep::look_at_games(&games, &crew, &stop, |done, of| {
                let left = forecast.after(done, of, Instant::now());
                Round::tell(&news, |news| {
                    news.looked = Some((done, of));
                    news.left = left.or_else(|| news.left.take());
                });
            });
            (people, games, found, problem)
        }
    };
    let then = handles.clone();
    let started = handles.ask(
        "mujrim-engines",
        job,
        move |(people, games, found, problem)| {
            // They only go on by themselves when something else needed the computer.
            let done = !here.cut_off.get_untracked();
            for (person, found) in people.iter().zip(&found) {
                take_found(state, &then, person, found);
            }
            if let Some(problem) = problem {
                here.notice
                    .set(format!("The engines did not look at every game: {problem}"));
            }
            let keep = move || {
                let own = people.iter().zip(games.iter().zip(&found));
                let mut own =
                    own.filter(|(person, (games, _))| person.own && games.fetched.games > 0);
                let kept =
                    own.try_for_each(|(_, (games, found))| upkeep::conclude(games, found, done));
                (kept, upkeep::learned())
            };
            let end = then.clone();
            then.later(keep, move |(kept, learned)| {
                here.learned.set(Arc::new(learned));
                if let Err(error) = kept {
                    here.notice.set(error);
                }
                finish(state, &end);
            });
        },
    );
    if !started {
        finish(state, handles);
    }
}

fn show_news(state: AppState, news: Arc<Mutex<Progress>>) {
    let here = state.upkeep;
    if here.doing.with_untracked(Option::is_none) {
        return;
    }
    let now = news.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if here
        .doing
        .with_untracked(|doing| doing.as_ref() != Some(&now))
    {
        here.doing.set(Some(now));
    }
    Timer::after(LOOK_EVERY, move || show_news(state, news));
}

fn stop_now(state: AppState) {
    state
        .upkeep
        .stop
        .with_untracked(|stop| stop.store(true, Ordering::Relaxed));
}

/// Ends it, until it is time again. What arrived and what the engines saw is kept.
pub fn stop(state: AppState) {
    state.upkeep.rests.set(false);
    state.upkeep.cut_off.set(false);
    stop_now(state);
}

/// Brings what the engines found to Learn and to the studies.
fn take_found(state: AppState, handles: &AppHandles, person: &Person, found: &Found) {
    let here = state.upkeep;
    if person.own {
        keep_puzzles(state, handles, found);
    }
    if !found.chapters.is_empty() {
        let (name, chapters) = (person.account.name.clone(), found.chapters.clone());
        let then = handles.clone();
        handles.library(
            move |library| upkeep::add_to_study(library, &name, chapters),
            move |changed| match changed {
                Ok(true) => actions::refresh_studies(state, &then),
                Ok(false) => {}
                Err(error) => here.notice.set(error),
            },
        );
    }
}

/// The positions in which the person here went wrong come back in Learn.
fn keep_puzzles(state: AppState, handles: &AppHandles, found: &Found) {
    let added = {
        let mut training = handles.training.borrow_mut();
        let Some(store) = training.as_mut() else {
            return;
        };
        store.add_all(found.puzzles())
    };
    match added {
        Ok(0) => {}
        Ok(_) => actions::refresh_training_due(state, handles),
        Err(error) => {
            let text = format!("The puzzles could not be saved: {error}");
            state.upkeep.notice.set(text);
        }
    }
}

/// "3 new games · looked at on 2026-12-31".
pub fn news_text(learned: &Learned) -> String {
    let day = logic::pgn_date(learned.at / 86_400).replace('.', "-");
    let new = match learned.new {
        0 => logic::counted(learned.games, "game"),
        new => logic::counted(new, "new game"),
    };
    format!("{new} on {}, looked at on {day}", learned.account.site)
}

/// What a lesson leads to.
pub fn exercise(
    state: AppState,
    handles: &AppHandles,
    lesson: &Lesson,
) -> Option<impl IntoView + use<>> {
    let handles = handles.clone();
    let next = lesson.next.clone()?;
    let name = match &next {
        Exercise::Puzzles(theme) => format!("Solve: {}", theme.name()),
        Exercise::Line(..) => "Show".to_owned(),
    };
    Some(widgets::ghost_button(state, name, move || {
        close_welcome(state);
        match &next {
            Exercise::Puzzles(theme) => window::practise_theme(state, &handles, *theme),
            Exercise::Line(moves, white) => window::show_line(state, &handles, moves, *white),
        }
    }))
}

/// The app does not ask again.
pub fn close_welcome(state: AppState) {
    if !state.upkeep.welcome.get_untracked() {
        return;
    }
    state.settings.update(|settings| settings.welcomed = true);
    state.persist_settings();
    state.upkeep.welcome.set(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::players::tests::{ada, game, keep};
    use crate::app_core::settings::Screen;
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp};

    fn first_start() -> TestApp {
        let mut app = TestApp::open();
        app.state
            .settings
            .update(|settings| settings.welcomed = false);
        assert!(app.state.settings.with_untracked(AppSettings::is_new_here));
        // What `follow` does at the start, where the harness would press through the page.
        app.state.upkeep.welcome.set(true);
        app.settle();
        app
    }

    #[test]
    fn the_first_start_asks_where_one_plays() {
        let mut app = first_start();
        assert!(app.shows("Welcome to Mujrim"));
        app.click("Look at my games");
        assert!(
            app.shows("Where do you play?"),
            "there is nobody to look at"
        );
        let field = app.text_inputs()[0];
        app.click_at(field);
        app.type_text("ada");
        app.click("Look at my games");
        app.settle();
        // No site can be reached here, and that is said.
        assert!(app.shows("Try again"), "{:?}", app.texts());
        assert!(!app.state.upkeep.notice.get_untracked().is_empty());
        app.click("Start");
        assert!(!app.shows("Welcome to Mujrim"));
        let saved = app.saved_settings();
        assert!(saved.welcomed && saved.accounts.lichess == "ada");
    }

    #[test]
    fn nobody_has_to_say_anything() {
        let mut app = first_start();
        app.click("Not now");
        assert!(!app.shows("Welcome to Mujrim"));
        assert!(app.saved_settings().welcomed);
        app.click("Home");
        app.click("Enter your names");
        assert!(app.shows("Where do you play?"));
    }

    #[test]
    fn the_front_page_says_what_to_work_on() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, |state, _| {
            keep(
                &(0..12)
                    .map(|number| game(number, number < 8))
                    .collect::<Vec<_>>(),
            );
            state
                .settings
                .update(|settings| settings.accounts.lichess = ada().name);
            let study = players::study(&players::read(&ada()), None);
            let learned = Learned {
                account: ada(),
                at: 0,
                games: 12,
                new: 2,
                lessons: study.lessons(),
                looked_at: LooksAt::NewestLost,
                settled: true,
            };
            upkeep::keep(&learned).expect("kept");
        });
        app.click("Home");
        assert!(app.shows("2 new games on Lichess, looked at on 1970-01-01"));
        let solve = "Solve: attack on f2 or f7";
        app.scroll_to(floem::kurbo::Point::new(800.0, 600.0), solve);
        app.click(solve);
        assert_eq!(app.state.screen.get_untracked(), Screen::Learn);
    }

    #[test]
    fn an_opponent_is_watched_until_told_otherwise() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| {
            keep(&[game(1, true)]);
        });
        app.click("Opponents");
        app.settle();
        for on in [true, false] {
            app.click("Watch: get new games by itself");
            app.settle();
            assert_eq!(players::list()[0].watched, on);
            assert_eq!(people(app.state).len(), usize::from(on));
        }
    }

    #[test]
    fn every_site_is_named_while_its_games_arrive() {
        use crate::app_core::upkeep::Arrival;
        use updater::games::Site;

        let mut app = TestApp::open_with(DEFAULT_SIZE, |state, _| {
            state.settings.update(|settings| {
                settings.accounts.lichess = "ada".to_owned();
                settings.accounts.chess_com = "ada_c".to_owned();
            });
        });
        let doing = app.state.upkeep.doing;
        let account = |site, name| Account::new(site, name).expect("a name");
        let mut now = Progress {
            accounts: vec![
                (account(Site::Lichess, "ada"), Arrival::Arriving(1_250)),
                (account(Site::ChessCom, "ada_c"), Arrival::Waiting),
            ],
            looked: None,
            left: None,
        };
        doing.set(Some(now.clone()));
        app.click("Home");
        let page = floem::kurbo::Point::new(800.0, 600.0);
        app.scroll_to(page, "Chess.com · ada_c");
        assert!(app.shows("Lichess · ada") && app.shows("1,250 games arrived"));
        assert!(app.shows("Chess.com · ada_c") && app.shows("Waiting"));
        assert!(!app.shows("Engines have looked"));

        now.accounts[1].1 = Arrival::Here { new: 3 };
        now.looked = Some((40, 1_600));
        now.left = Some("about 12 minutes left".to_owned());
        doing.set(Some(now));
        app.settle();
        app.scroll_to(page, "Stop");
        assert!(app.shows("3 new games"));
        assert!(app.shows("Engines have looked at 40 of 1,600 games, about 12 minutes left"));
        app.click("Stop");
        assert!(
            app.state
                .upkeep
                .stop
                .get_untracked()
                .load(Ordering::Relaxed)
        );
    }

    #[test]
    fn engines_go_on_after_an_event() {
        let app = TestApp::open();
        let here = app.state.upkeep;
        rest(app.state);
        assert!(!here.rests.get_untracked(), "nothing goes on");
        here.doing.set(Some(Progress {
            accounts: Vec::new(),
            looked: Some((1, 2)),
            left: None,
        }));
        rest(app.state);
        assert!(here.rests.get_untracked());
        stop(app.state);
        assert!(
            !here.rests.get_untracked(),
            "a person who stops it means it"
        );
    }

    #[test]
    fn a_short_interruption_does_not_end_the_look() {
        let app = TestApp::open_with(DEFAULT_SIZE, |state, _| {
            state
                .settings
                .update(|settings| settings.accounts.lichess = ada().name);
        });
        let here = app.state.upkeep;
        here.doing.set(Some(Progress {
            accounts: Vec::new(),
            looked: Some((1, 2)),
            left: None,
        }));
        rest(app.state);
        // The event is over before the engines have ended.
        here.rests.set(false);
        assert!(here.cut_off.get_untracked());
        here.tried.set(Default::default());
        finish(app.state, &app.handles);
        assert!(!here.cut_off.get_untracked());
        assert_eq!(here.tried.with_untracked(|tried| tried.len()), 1);
    }
}
