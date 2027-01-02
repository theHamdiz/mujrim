//! Bots that play like a person: making them, playing them and throwing them away.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use floem::prelude::*;
use mujrim_study::scouting::Speed;

use crate::app_core::engine::{GameMode, PlayerConfig};
use crate::app_core::likeness::{self, Double, Picture};
use crate::app_core::personality::Personality;
use crate::app_core::play_clock::PlayTime;
use crate::app_core::players::{self as shelf, Account, hosts};
use crate::app_core::portrait::Portrait;
use crate::app_core::settings::Screen;
use crate::app_core::uci_process::ExternalEngineProtocol;

use super::state::{AppHandles, AppState};
use super::{actions, chrome, events, files, players};

const LOOK_EVERY: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
pub struct LikenessState {
    pub known: RwSignal<Vec<Double>>,
    /// The pictures of those that have one, by their names.
    portraits: RwSignal<HashMap<String, Portrait>>,
    /// Whom a bot is being made of.
    pub making: RwSignal<Option<Account>>,
    /// How much of it is done, as a part of one.
    pub done: RwSignal<f32>,
    stop: RwSignal<Arc<AtomicBool>>,
    /// What the last step led to.
    pub notice: RwSignal<String>,
    /// The reading that `known` and `portraits` come from.
    reading: RwSignal<u64>,
}

impl LikenessState {
    pub fn new() -> Self {
        Self {
            known: RwSignal::new(Vec::new()),
            portraits: RwSignal::new(HashMap::new()),
            making: RwSignal::new(None),
            done: RwSignal::new(0.0),
            stop: RwSignal::default(),
            notice: RwSignal::new(String::new()),
            reading: RwSignal::new(0),
        }
    }
}

/// Opens the page with the bots as they are now.
pub fn open_screen(state: AppState, handles: &AppHandles) {
    state.screen.set(Screen::Bots);
    handles.later(shelf::list, move |known| {
        state.players.known.set(known);
    });
    read_with_pictures(state, handles);
}

/// Opens the page and makes a bot of `account` there, unless it has one.
pub fn open_for(state: AppState, handles: &AppHandles, account: Account) {
    open_screen(state, handles);
    let has_one = state
        .likeness
        .known
        .with_untracked(|all| all.iter().any(|bot| bot.account.is(&account)));
    if !has_one {
        make(state, handles, account);
    }
}

/// How far the learning is, for those who look at another page.
pub fn activity(state: AppState) -> Option<String> {
    let here = state.likeness;
    here.making
        .with(Option::is_some)
        .then(|| format!("Learning {:.0} %", here.done.get() * 100.0))
}

/// All that is known about the bots, read away from the window.
struct Known {
    /// Which reading this is. Two can be under way, and the older one may arrive last.
    reading: u64,
    bots: Vec<Double>,
    portraits: HashMap<String, Portrait>,
}

impl Known {
    fn read() -> Self {
        static READINGS: AtomicU64 = AtomicU64::new(1);
        let reading = READINGS.fetch_add(1, Ordering::Relaxed);
        let bots = likeness::list();
        let portrait = |bot: &Double| Some((bot.name().to_owned(), bot.portrait()?));
        Self {
            reading,
            portraits: bots.iter().filter_map(portrait).collect(),
            bots,
        }
    }

    fn show(self, state: AppState) {
        let shown = state.likeness.reading;
        if self.reading < shown.get_untracked() {
            return;
        }
        shown.set(self.reading);
        state.likeness.portraits.set(self.portraits);
        state.likeness.known.set(self.bots);
    }
}

/// Reads which bots there are.
pub fn read(state: AppState, handles: &AppHandles) {
    handles.later(Known::read, move |known| known.show(state));
}

/// Reads them for their page, and fetches the pictures that nobody has looked for.
pub fn read_with_pictures(state: AppState, handles: &AppHandles) {
    let then = handles.clone();
    handles.later(Known::read, move |known| {
        let new = known.bots.iter().any(|bot| bot.picture == Picture::Unknown);
        known.show(state);
        if new {
            let own = players::own_accounts(state);
            let job = move || {
                likeness::look_for_pictures(&hosts(), &own, &AtomicBool::new(false));
                Known::read()
            };
            then.ask("mujrim-portraits", job, move |known| known.show(state));
        }
    });
}

/// What is shown beside the name of a player.
#[derive(Clone, PartialEq)]
pub enum Likeness {
    Personality(Personality),
    Portrait(Portrait),
    /// A bot whose account has no picture.
    Somebody,
}

/// The face of the player with this name, if it is a bot with one.
pub fn face(state: AppState, name: &str) -> Option<Likeness> {
    if let Some(one) = Personality::of_player(name) {
        return Some(Likeness::Personality(one));
    }
    let here = state.likeness;
    here.portraits
        .with(|all| all.get(name).cloned())
        .map(Likeness::Portrait)
        .or_else(|| {
            let is_bot = here
                .known
                .with(|all| all.iter().any(|bot| bot.name() == name));
            is_bot.then_some(Likeness::Somebody)
        })
}

/// Asks for a picture and gives it to a bot.
pub fn choose_picture(state: AppState, handles: &AppHandles, file: String) {
    let job = move || {
        let chosen = files::ask_for_picture()?;
        Some((likeness::choose_picture(&file, &chosen), Known::read()))
    };
    handles.ask("mujrim-portraits", job, move |done| {
        let Some((chosen, known)) = done else {
            return;
        };
        known.show(state);
        state.likeness.notice.set(chosen.err().unwrap_or_default());
    });
}

/// Gives a bot the picture of the account it learned from.
pub fn use_account_picture(state: AppState, handles: &AppHandles, bot: &Double) {
    let (file, name) = (bot.file.clone(), bot.account.name.clone());
    let own = players::own_accounts(state);
    let job = move || {
        let free = AtomicBool::new(false);
        let found = likeness::use_account_picture(&hosts(), &file, &own, &free);
        (found, Known::read())
    };
    handles.ask("mujrim-portraits", job, move |(found, known)| {
        known.show(state);
        state.likeness.notice.set(match found {
            Ok(true) => String::new(),
            Ok(false) => format!("The account of {name} has no picture."),
            Err(error) => error,
        });
    });
}

/// Makes a bot of somebody whose games are here, or makes it again.
pub fn make(state: AppState, handles: &AppHandles, account: Account) {
    let here = state.likeness;
    if here.making.with_untracked(Option::is_some) {
        return;
    }
    let notice = state.likeness.notice;
    notice.set(String::new());
    let stop = Arc::<AtomicBool>::default();
    here.stop.set(stop.clone());
    here.done.set(0.0);
    here.making.set(Some(account.clone()));
    // The bits of a number between nought and one.
    let part = Arc::<AtomicU32>::default();
    let own = players::own_accounts(state);
    let job = {
        let part = part.clone();
        move || {
            let made = likeness::teacher().and_then(|engine| {
                likeness::make(&engine, &account, &stop, |done| {
                    part.store(done.to_bits(), Ordering::Relaxed);
                })
            });
            if made.is_ok() {
                likeness::look_for_pictures(&hosts(), &own, &stop);
            }
            (made, Known::read())
        }
    };
    let then = handles.clone();
    let started = handles.ask("mujrim-likeness", job, move |(made, known)| {
        here.making.set(None);
        known.show(state);
        match made {
            Ok(double) => {
                notice.set(format!("“{}” is ready.", double.name()));
                actions::look_for_engines(state, &then);
            }
            Err(error) => notice.set(error),
        }
    });
    if started {
        follow(state, part);
    } else {
        here.making.set(None);
    }
}

fn follow(state: AppState, part: Arc<AtomicU32>) {
    let here = state.likeness;
    if here.making.with_untracked(Option::is_none) {
        return;
    }
    let done = f32::from_bits(part.load(Ordering::Relaxed));
    if here.done.get_untracked().to_bits() != done.to_bits() {
        here.done.set(done);
    }
    Timer::after(LOOK_EVERY, move || follow(state, part));
}

pub fn stop(state: AppState) {
    state
        .likeness
        .stop
        .with_untracked(|stop| stop.store(true, Ordering::Relaxed));
}

pub fn delete(state: AppState, handles: &AppHandles, file: String) {
    let here = state.likeness;
    let being_made = here.known.with_untracked(|all| {
        let bot = all.iter().find(|bot| bot.file == file);
        bot.is_some_and(|bot| {
            here.making
                .with_untracked(|who| who.as_ref().is_some_and(|who| bot.account.is(who)))
        })
    });
    if being_made {
        stop(state);
    }
    let then = handles.clone();
    let job = move || (likeness::delete(&file), Known::read());
    handles.later(job, move |(deleted, known)| {
        known.show(state);
        if let Err(error) = deleted {
            state.likeness.notice.set(error);
        }
        actions::look_for_engines(state, &then);
    });
}

/// Opens the form for an event with these bots, and with those that are chosen already if they
/// should `join` them.
pub fn enter(state: AppState, handles: &AppHandles, bots: &[Double], join: bool) {
    let paths: Vec<PathBuf> = bots.iter().map(Double::path).collect();
    events::open_setup(state.open(Screen::Tournaments), handles);
    state.tournament_setup.update(|setup| {
        let chosen = &mut setup.selected_engine_paths;
        if !join {
            chosen.clear();
        }
        chosen.retain(|known| !paths.contains(known));
        chosen.extend(paths);
        setup.sanitize_for_gui();
    });
}

/// Opens the form for a new game with the bot on the other side, and with a clock for `speed`.
pub fn play(state: AppState, handles: &AppHandles, double: &Double, speed: Option<Speed>) {
    if let Some(speed) = speed {
        actions::update_settings(state, |settings| {
            settings.play_time = PlayTime::of_speed(speed);
        });
    }
    actions::select_mode(state, GameMode::HumanVsEngine);
    let path = double.path().to_string_lossy().into_owned();
    let bot = PlayerConfig::engine(path, ExternalEngineProtocol::Uci);
    state.next_player(false).set(bot);
    chrome::go_to(state, handles, Screen::Play);
    state.play_setup.set(true);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app_core::likeness::tests::TEACHER;
    use crate::app_core::players::tests::{game, keep};
    use crate::app_core::portrait::tests::plain;
    use crate::app_core::storage::test_support;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn a_bot_is_made_played_and_deleted_on_its_page() {
        keep(&[game(1, true), game(2, false)]);
        test_support::engine("mujrim-ateed", TEACHER);
        let mut app = TestApp::open();
        open_screen(app.state, &app.handles);
        app.settle();
        assert!(app.shows("None yet."), "{:?}", app.texts());
        let ada = crate::app_core::players::tests::ada();
        open_for(app.state, &app.handles, ada.clone());
        app.settle();
        assert!(app.shows("“Like Ada” is ready."), "{:?}", app.texts());
        assert!(app.shows("Make it again"), "{:?}", app.texts());
        let bot = likeness::list().remove(0);
        assert!(face(app.state, bot.name()) == Some(Likeness::Somebody));
        app.click("Use their picture");
        assert!(app.shows("could not be reached"), "{:?}", app.texts());
        let picture = bot.path().with_file_name("chosen.png");
        std::fs::write(&picture, plain(30, 30, [200, 0, 0])).expect("a picture");
        likeness::choose_picture(&bot.file, &picture).expect("chosen");
        read(app.state, &app.handles);
        app.settle();
        let shown = face(app.state, "Like Ada");
        assert!(
            matches!(shown, Some(Likeness::Portrait(_))),
            "on every board"
        );
        assert!(face(app.state, "Like Bo").is_none());
        assert!(app.shows("1500 · 2 games · guesses 51 of 100 moves"));
        open_for(app.state, &app.handles, ada);
        assert!(
            app.state.likeness.making.with_untracked(Option::is_none),
            "it has one"
        );
        app.click("Enter in a tournament");
        app.settle();
        assert_eq!(app.state.screen.get_untracked(), Screen::Tournaments);
        let chosen = app
            .state
            .tournament_setup
            .get_untracked()
            .selected_engine_paths;
        assert!(
            chosen
                .iter()
                .any(|path| path.ends_with("Like Ada.likeness"))
        );
        assert!(
            app.shows("Plays as in their blitz games (1500)"),
            "{:?}",
            app.texts()
        );
        app.state.tournament_setup.update(|setup| {
            setup.time_control = crate::app_core::tournament_setup::TimeControlPreset::OneMinute;
        });
        app.settle();
        assert!(app.shows("Too few bullet games: plays as in blitz"));
        open_screen(app.state, &app.handles);
        app.settle();
        app.click("Play blitz");
        app.settle();
        let time = app
            .state
            .settings
            .with_untracked(|settings| settings.play_time);
        assert_eq!(time.speed(), Some(Speed::Blitz));
        assert_eq!(app.state.screen.get_untracked(), Screen::Play);
        let black = app.state.next_player(false);
        let path = black.with_untracked(|player| match player {
            PlayerConfig::External { path, .. } => path.clone(),
            other => panic!("{other:?}"),
        });
        assert!(path.ends_with("Like Ada.likeness"));
        app.state.play_setup.set(false);
        std::fs::write(bot.path(), "Mujrim likeness 1\n").expect("an old one");
        open_screen(app.state, &app.handles);
        app.settle();
        assert!(app.shows("this one cannot play it"), "{:?}", app.texts());
        assert!(!app.shows("Enter in a tournament"));
        app.click("Delete…");
        app.settle();
        assert!(app.shows("Delete “Like Ada”?"));
        app.click("Delete");
        app.settle();
        app.settle();
        assert!(likeness::list().is_empty());
        assert!(!app.shows("Make it again"));
    }

    #[test]
    fn what_goes_wrong_stands_on_the_page() {
        keep(&[game(1, true)]);
        test_support::engine("mujrim-ateed", "echo 'too few games' >&2; exit 1");
        let mut app = TestApp::open();
        open_screen(app.state, &app.handles);
        app.settle();
        app.click("Make a bot");
        app.settle();
        let text = "Ateed could not learn from the games: too few games.";
        assert!(app.shows(text), "{:?}", app.texts());
        assert!(app.state.likeness.making.with_untracked(Option::is_none));
    }
}
