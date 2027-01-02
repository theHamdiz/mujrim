//! The work of the Lichess page: accounts, the games of a person, and bots that run.
//!
//! Lichess is heard on threads of their own. What they hear comes to the window as [`News`], in
//! the order in which it happened. Nothing here may help a person during a game.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use floem::prelude::*;
use floem::reactive::ChannelSignal;
use mujrim_lichess::{
    Account, Api, Brake, Calls, Challenge, ChatLine, Client, Error, Event, Events, Game, GameInfo,
    Heard, Login, News as Table, Pace, Profile, Reason, Room, Seat, Site, Speed, Stopping,
};
use types::Color;

use crate::app_core::choices::LastChoices;
use crate::app_core::lichess::{self, Against, BotNews, BotPlan, Role, Sought, Wish};
use crate::app_core::settings::Screen;
use crate::app_core::{background, browser, logic};

use super::remote::{self, Ending, Standing};
use super::session::GameInfo as BoardInfo;
use super::state::{AppHandles, AppState};

/// How often a thread looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(500);
/// How much a bot has to tell before the oldest is forgotten.
const LOG_LINES: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Play,
    Bots,
}

impl Tab {
    pub const ALL: [Self; 2] = [Self::Play, Self::Bots];
}

impl std::fmt::Display for Tab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Play => "Play",
            Self::Bots => "Bots",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotStage {
    Starting,
    Running,
    /// Plays its games to their end and takes no new ones.
    Ending,
    Stopped,
}

/// A bot that was started since the app was.
#[derive(Clone)]
pub struct BotRun {
    pub account: String,
    pub stage: BotStage,
    pub games: Vec<Arc<Game>>,
    pub log: Vec<String>,
    /// Why it is over, if nobody stopped it.
    pub trouble: Option<String>,
}

#[derive(Clone, Copy)]
pub struct LichessState {
    /// Lichess itself, or the one of a test.
    pub site: RwSignal<Site>,
    pub tab: RwSignal<Tab>,
    pub accounts: RwSignal<Vec<Account>>,
    /// The id of the account that plays.
    pub chosen: RwSignal<String>,
    /// The page of a sign-in that the browser shows.
    pub signing: RwSignal<Option<String>>,
    pub profile: RwSignal<Option<Profile>>,
    pub online: RwSignal<bool>,
    /// The games of the account that go on.
    pub games: RwSignal<Vec<GameInfo>>,
    pub challenges: RwSignal<Vec<Challenge>>,
    pub wish: RwSignal<Wish>,
    /// Who is challenged.
    pub name: RwSignal<String>,
    /// Somebody is being asked for a game.
    pub seeking: RwSignal<bool>,
    /// The game that is found next is the one that was asked for.
    expects: RwSignal<bool>,
    /// The id of the game that belongs on the board. Nothing is known of it before it arrives.
    following: RwSignal<Option<String>>,
    /// The game on the board.
    pub open: RwSignal<Option<Arc<Game>>>,
    /// The own move that Lichess has not confirmed yet.
    sent: RwSignal<Option<String>>,
    pub chat: RwSignal<Vec<ChatLine>>,
    pub message: RwSignal<String>,
    /// What went wrong, or what is to know.
    pub notice: RwSignal<String>,
    pub plans: RwSignal<Vec<BotPlan>>,
    pub bots: RwSignal<Vec<BotRun>>,
    /// The account of the bot whose game is on the board.
    pub watched: RwSignal<Option<String>>,
}

impl LichessState {
    pub fn new(last: &LastChoices) -> Self {
        Self {
            site: RwSignal::new(lichess::site()),
            tab: RwSignal::new(Tab::default()),
            accounts: RwSignal::new(Vec::new()),
            chosen: RwSignal::new(last.lichess_account.clone()),
            signing: RwSignal::new(None),
            profile: RwSignal::new(None),
            online: RwSignal::new(false),
            games: RwSignal::new(Vec::new()),
            challenges: RwSignal::new(Vec::new()),
            wish: RwSignal::new(last.lichess_wish.clone()),
            name: RwSignal::new(String::new()),
            seeking: RwSignal::new(false),
            expects: RwSignal::new(false),
            following: RwSignal::new(None),
            open: RwSignal::new(None),
            sent: RwSignal::new(None),
            chat: RwSignal::new(Vec::new()),
            message: RwSignal::new(String::new()),
            notice: RwSignal::new(String::new()),
            plans: RwSignal::new(last.lichess_bots.clone()),
            bots: RwSignal::new(Vec::new()),
            watched: RwSignal::new(None),
        }
    }

    /// The accounts that can be used for this.
    pub fn accounts_for(self, role: Role) -> Vec<Account> {
        self.accounts.with(|accounts| {
            let fit = accounts.iter().filter(|account| role.has(account));
            fit.cloned().collect()
        })
    }

    /// The account that plays.
    pub fn person(self) -> Option<Account> {
        let people = self.accounts_for(Role::Person);
        let chosen = self.chosen.get();
        let same = people.iter().find(|account| account.id == chosen);
        same.or(people.first()).cloned()
    }

    fn account(self, id: &str) -> Option<Account> {
        self.accounts
            .with_untracked(|accounts| accounts.iter().find(|one| one.id == id).cloned())
    }

    pub fn plan(self, account: &str) -> BotPlan {
        let known = self
            .plans
            .with(|plans| plans.iter().find(|plan| plan.account == account).cloned());
        known.unwrap_or_else(|| BotPlan::of(account))
    }

    pub fn change_plan(self, account: &str, change: impl FnOnce(&mut BotPlan)) {
        self.plans.update(|plans| {
            let at = plans
                .iter()
                .position(|plan| plan.account == account)
                .unwrap_or_else(|| {
                    plans.push(BotPlan::of(account));
                    plans.len() - 1
                });
            change(&mut plans[at]);
        });
    }

    pub fn bot(self, account: &str) -> Option<BotRun> {
        self.bots
            .with(|bots| bots.iter().find(|bot| bot.account == account).cloned())
    }

    fn change_bot(self, account: &str, change: impl FnOnce(&mut BotRun)) {
        self.bots.update(|bots| {
            if let Some(bot) = bots.iter_mut().find(|bot| bot.account == account) {
                change(bot);
            }
        });
    }

    /// Whether the person is playing the game on the board.
    pub fn is_playing(self) -> bool {
        self.open.with(|game| {
            game.as_ref()
                .is_some_and(|game| game.me.is_some() && !game.is_over() && !self.watches())
        })
    }

    /// Whether the game can leave the board while it goes on. With a clock it cannot.
    pub fn can_close(self) -> bool {
        let has_clock = |game: &Arc<Game>| matches!(game.pace, Pace::Clock { .. });
        !self.is_playing() || !self.open.with(|game| game.as_ref().is_some_and(has_clock))
    }

    fn watches(self) -> bool {
        self.watched.with(Option::is_some)
    }

    /// Whether a game was opened that has not arrived yet.
    fn waits_for_game(self) -> bool {
        self.following.with(Option::is_some) && self.open.with(Option::is_none)
    }

    /// Whether the clocks of the game on the board have to be drawn again and again.
    pub fn clock_runs(self) -> bool {
        self.open.with(|game| {
            let clock = game.as_ref().and_then(|game| game.clock);
            clock.is_some_and(|clock| clock.running.is_some())
        })
    }

    /// What a side has left.
    pub fn time_left(self, side: Color) -> Option<Duration> {
        let now = Instant::now();
        self.open
            .with(|game| Some(game.as_ref()?.clock?.left(side, now)))
    }
}

/// Stops a thread when it is dropped.
#[derive(Default)]
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The account that is listened to.
struct Online {
    account: String,
    client: Client,
    _stop: Stop,
}

/// What runs at the moment. Dropping a part ends its thread.
#[derive(Default)]
pub struct Running {
    told: Option<Sender<News>>,
    signing: Option<Stop>,
    online: Option<Online>,
    seeking: Option<(u64, Stop)>,
    table: Option<(Calls, Stop)>,
    bots: BTreeMap<String, Brake>,
    questions: u64,
}

pub type LichessHandle = Rc<RefCell<Running>>;

/// What the threads have heard.
enum News {
    SignedIn(Role, Result<Account, Error>),
    Profile(String, Box<Profile>),
    Event(String, Event),
    Link(String, bool),
    /// Nothing more is heard of this account.
    Offline(String, Error),
    Sought(u64, Result<Sought, Error>),
    Game(Arc<Game>),
    Chat(String, ChatLine),
    /// The game could not be followed any more, or not at the moment.
    Trouble(String, Error),
    Bot(String, BotNews),
}

/// Where the threads send what they hear.
fn told(state: AppState, handles: &AppHandles) -> Sender<News> {
    if let Some(told) = &handles.lichess.borrow().told {
        return told.clone();
    }
    let (told, news) = mpsc::channel();
    let scope = handles.ui_scope;
    let news = scope.enter(|| ChannelSignal::new(news));
    handles.lichess.borrow_mut().told = Some(told.clone());
    let handles = handles.clone();
    scope.create_effect(move |_| {
        news.with(|news: &Option<News>| {
            if let Some(news) = news {
                Effect::untrack(|| take(state.on(Screen::Lichess), &handles, news));
            }
        });
    });
    told
}

fn take(state: AppState, handles: &AppHandles, news: &News) {
    let here = state.lichess;
    let chosen = handles
        .lichess
        .borrow()
        .online
        .as_ref()
        .map(|online| online.account.clone());
    let is_chosen = |id: &String| chosen.as_ref() == Some(id);
    match news {
        News::SignedIn(role, answer) => signed_in(state, handles, *role, answer),
        News::Profile(id, profile) if is_chosen(id) => {
            here.profile.set(Some(profile.as_ref().clone()));
        }
        News::Event(id, event) if is_chosen(id) => hear(state, handles, id, event),
        News::Link(id, online) if is_chosen(id) => here.online.set(*online),
        News::Offline(id, error) if is_chosen(id) => {
            handles.lichess.borrow_mut().online = None;
            here.online.set(false);
            here.notice.set(error.to_string());
        }
        News::Sought(number, answer) => found(state, handles, *number, answer),
        News::Game(game) if is_open(here, &game.id) => show(state, handles, game),
        News::Chat(id, line) if is_open(here, id) => {
            here.chat.update(|lines| lines.push(line.clone()));
        }
        News::Trouble(id, error) if is_open(here, id) => here.notice.set(error.to_string()),
        News::Bot(id, news) => hear_bot(state, handles, id, news),
        // It is about something that is no longer on the page.
        _ => {}
    }
}

// --- Accounts ------------------------------------------------------------------------------

/// Brings the page up to date when it comes to the front.
pub fn open_screen(state: AppState, handles: &AppHandles) {
    let state = state.open(Screen::Lichess);
    read_accounts(state, handles);
}

/// Reads who is signed in on this computer.
pub fn read_accounts(state: AppState, handles: &AppHandles) {
    let here = state.lichess;
    let after = handles.clone();
    handles.ask(
        "lichess accounts",
        || lichess::keyring().accounts(),
        move |accounts| match accounts {
            Ok(accounts) => {
                here.accounts.set(accounts);
                go_online(state, &after);
            }
            Err(error) => here.notice.set(error.to_string()),
        },
    );
}

/// Opens the page of Lichess that asks the person, in the browser.
pub fn sign_in(state: AppState, handles: &AppHandles, role: Role) {
    let here = state.lichess;
    here.notice.set(String::new());
    let site = here.site.get_untracked();
    let login = match Login::begin(&site, &role.scopes(), None) {
        Ok(login) => login,
        Err(error) => return here.notice.set(error.to_string()),
    };
    let address = login.address().to_owned();
    here.signing.set(Some(address.clone()));
    let (stop, told) = (Stop::default(), told(state, handles));
    let stopped = Arc::clone(&stop.0);
    handles.lichess.borrow_mut().signing = Some(stop);
    background::beside("lichess sign-in", move || {
        let account = login.wait(lichess::SIGN_IN_TIME, stopped);
        let kept = account.and_then(|account| {
            lichess::keyring().put(&account)?;
            Ok(account)
        });
        let _ = told.send(News::SignedIn(role, kept));
    });
    handles.ask(
        "browser",
        move || browser::open(&address),
        move |opened| {
            if let Err(error) = opened {
                here.notice.set(error);
            }
        },
    );
}

pub fn cancel_sign_in(state: AppState, handles: &AppHandles) {
    handles.lichess.borrow_mut().signing = None;
    state.lichess.signing.set(None);
}

fn signed_in(state: AppState, handles: &AppHandles, role: Role, answer: &Result<Account, Error>) {
    let here = state.lichess;
    match answer {
        Ok(account) => {
            cancel_sign_in(state, handles);
            here.accounts.update(|accounts| {
                accounts.retain(|other| other.id != account.id);
                accounts.push(account.clone());
            });
            if role == Role::Person {
                if here.is_playing() || here.waits_for_game() {
                    here.notice.set(format!(
                        "{} is signed in, and can play when this game is over.",
                        account.name
                    ));
                } else {
                    choose(state, handles, &account.id);
                }
            }
        }
        // Somebody pressed Cancel, or began again.
        Err(Error::Stopped) => {}
        Err(error) => {
            cancel_sign_in(state, handles);
            here.notice.set(error.to_string());
        }
    }
}

/// Plays with another account.
pub fn choose(state: AppState, handles: &AppHandles, id: &str) {
    if keeps_account(state) {
        return;
    }
    state.lichess.chosen.set(id.to_owned());
    go_online(state, handles);
}

/// Says so when a game on the board still needs the account that is online.
fn keeps_account(state: AppState) -> bool {
    let plays = Effect::untrack(|| state.lichess.is_playing());
    if plays {
        state
            .lichess
            .notice
            .set("Your game goes on. Finish or close it before you leave this account.".to_owned());
    }
    plays
}

pub fn sign_out(state: AppState, handles: &AppHandles, id: &str) {
    let here = state.lichess;
    let is_online = handles
        .lichess
        .borrow()
        .online
        .as_ref()
        .is_some_and(|online| online.account == id);
    if is_online && keeps_account(state) {
        return;
    }
    end_bot(state, handles, id, Stopping::Now);
    if is_online {
        go_offline(state, handles);
    }
    here.accounts
        .update(|accounts| accounts.retain(|account| account.id != id));
    let (site, id) = (here.site.get_untracked(), id.to_owned());
    let after = handles.clone();
    handles.ask(
        "lichess sign-out",
        move || lichess::sign_out(&site, &id),
        move |answer| {
            if let Err(error) = answer {
                here.notice.set(format!(
                    "The account is gone from this computer, but Lichess was not told: {error}"
                ));
            }
            go_online(state, &after);
        },
    );
}

/// Makes a bot of an account. Lichess never makes a person of it again.
pub fn become_bot(state: AppState, handles: &AppHandles, id: &str) {
    let here = state.lichess;
    let Some(account) = here.account(id) else {
        return;
    };
    let site = here.site.get_untracked();
    handles.ask(
        "lichess bot",
        move || lichess::become_bot(&site, &account),
        move |answer| match answer {
            Ok(bot) => here.accounts.update(|accounts| {
                if let Some(account) = accounts.iter_mut().find(|other| other.id == bot.id) {
                    *account = bot;
                }
            }),
            Err(error) => here.notice.set(error.to_string()),
        },
    );
}

fn go_offline(state: AppState, handles: &AppHandles) {
    let here = state.lichess;
    stop_seeking(state, handles);
    let mut running = handles.lichess.borrow_mut();
    running.online = None;
    if !here.watches() {
        running.table = None;
        drop(running);
        clear_board(state);
    }
    here.online.set(false);
    here.profile.set(None);
    here.games.set(Vec::new());
    here.challenges.set(Vec::new());
}

/// Listens to what happens to the account that plays.
fn go_online(state: AppState, handles: &AppHandles) {
    let here = state.lichess;
    let account = Effect::untrack(|| here.person());
    let now = handles
        .lichess
        .borrow()
        .online
        .as_ref()
        .map(|online| online.account.clone());
    let wanted = account.as_ref().map(|account| account.id.clone());
    // Another account would take the game off the board.
    if now == wanted || now.is_some() && Effect::untrack(|| here.is_playing()) {
        return;
    }
    if now.is_some() {
        go_offline(state, handles);
    }
    let Some(account) = account else {
        return;
    };
    let client = match lichess::client(&here.site.get_untracked(), &account) {
        Ok(client) => client,
        Err(error) => return here.notice.set(error.to_string()),
    };
    here.notice.set(String::new());
    let (stop, told) = (Stop::default(), told(state, handles));
    let (ear, id) = (client.with_stop(Arc::clone(&stop.0)), account.id.clone());
    handles.lichess.borrow_mut().online = Some(Online {
        account: account.id,
        client,
        _stop: stop,
    });
    background::beside("lichess", move || listen(&ear, &id, &told));
}

fn listen(client: &Client, id: &str, told: &Sender<News>) {
    let id = || id.to_owned();
    match client.account() {
        Ok(profile) => drop(told.send(News::Profile(id(), Box::new(profile)))),
        Err(error) if error.passes() => {}
        Err(error) => return drop(told.send(News::Offline(id(), error))),
    }
    let mut events = Events::of_account(client);
    let mut open = false;
    loop {
        let sent = match events.next(LOOK) {
            Ok(Heard::Told(event)) => told.send(News::Event(id(), event)),
            Ok(_) => Ok(()),
            Err(Error::Stopped) => return,
            Err(error) => return drop(told.send(News::Offline(id(), error))),
        };
        if events.is_open() != open {
            open = !open;
            let _ = told.send(News::Link(id(), open));
        }
        // The window is gone.
        if sent.is_err() {
            return;
        }
    }
}

fn hear(state: AppState, handles: &AppHandles, me: &str, event: &Event) {
    let here = state.lichess;
    match event {
        Event::GameStart { game } => {
            here.games.update(|games| {
                games.retain(|other| other.id != game.id);
                games.push(game.as_ref().clone());
            });
            here.challenges
                .update(|open| open.retain(|challenge| challenge.id != game.id));
            let asked_for = here.expects.get_untracked();
            // A game with a clock does not wait until somebody finds it.
            let urgent = game.speed != Some(Speed::Correspondence);
            let on_board = here.is_playing() && is_open(here, &game.id);
            if (asked_for || urgent) && here.can_close() && !on_board {
                stop_seeking(state, handles);
                open_game(state, handles, &game.id);
                if asked_for {
                    state.screen.set(Screen::Lichess);
                }
            } else if urgent && !on_board {
                here.notice.set(format!(
                    "Another game has begun, against {}. Its clock runs, and it is in the list of \
                     your games.",
                    lichess::player_text(&game.opponent)
                ));
            }
            remote::rest_engines(state, handles);
        }
        Event::GameFinish { game } => {
            here.games
                .update(|games| games.retain(|other| other.id != game.id));
        }
        Event::Challenge { challenge } => {
            let own = challenge.challenger.as_ref().is_some_and(|who| who.is(me));
            if !own {
                here.challenges.update(|open| {
                    open.retain(|other| other.id != challenge.id);
                    open.push(challenge.as_ref().clone());
                });
            }
        }
        Event::ChallengeCanceled { challenge } | Event::ChallengeDeclined { challenge } => {
            here.challenges
                .update(|open| open.retain(|other| other.id != challenge.id));
        }
        Event::Unknown => {}
    }
}

// --- Asking for a game ---------------------------------------------------------------------

/// Asks for the game that is set up.
pub fn seek(state: AppState, handles: &AppHandles) {
    let here = state.lichess;
    let wish = here.wish.get_untracked();
    if let Err(error) = wish.terms() {
        return here.notice.set(error.to_string());
    }
    let told = told(state, handles);
    let mut running = handles.lichess.borrow_mut();
    running.questions += 1;
    let (number, stop) = (running.questions, Stop::default());
    let Some(online) = &running.online else {
        return here
            .notice
            .set("Lichess is not connected. Try again in a moment.".to_owned());
    };
    let client = online.client.with_stop(Arc::clone(&stop.0));
    running.seeking = Some((number, stop));
    drop(running);
    here.notice.set(String::new());
    here.seeking.set(true);
    here.expects.set(true);
    let name = here.name.get_untracked();
    background::beside("lichess search", move || {
        let _ = told.send(News::Sought(number, lichess::seek(&client, &wish, &name)));
    });
}

/// Takes the question back.
pub fn stop_seeking(state: AppState, handles: &AppHandles) {
    handles.lichess.borrow_mut().seeking = None;
    state.lichess.seeking.set(false);
    state.lichess.expects.set(false);
}

fn found(state: AppState, handles: &AppHandles, number: u64, answer: &Result<Sought, Error>) {
    let here = state.lichess;
    let asked = handles.lichess.borrow().seeking.as_ref().map(|it| it.0);
    if asked != Some(number) {
        return;
    }
    handles.lichess.borrow_mut().seeking = None;
    here.seeking.set(false);
    let words = match answer {
        // The stream of events brings the game.
        Ok(Sought::Found(None)) => return,
        Ok(Sought::Found(Some(game))) => {
            here.expects.set(false);
            return open_game(state, handles, game);
        }
        Ok(Sought::Sent) => {
            "The question is on Lichess. The game appears here when somebody takes it.".to_owned()
        }
        Ok(Sought::Nobody(why)) => why.clone(),
        Err(error) => error.to_string(),
    };
    here.expects.set(false);
    here.notice.set(words);
}

/// Challenges the last opponent to the same game.
pub fn rematch(state: AppState, handles: &AppHandles) {
    let here = state.lichess;
    let Some(game) = here.open.get_untracked() else {
        return;
    };
    let Some(opponent) = game.opponent() else {
        return;
    };
    here.wish.update(|wish| {
        match opponent.ai_level {
            Some(level) => {
                wish.against = Against::Computer;
                wish.level = i32::from(level);
            }
            None => wish.against = Against::Somebody,
        }
        wish.timing = lichess::Timing(game.pace);
        wish.rated = game.rated;
        wish.kind = crate::app_core::game_kind::GameKind::of(game.board()).to_string();
        wish.side = match game.me {
            Some(Color::White) => lichess::Side::Black,
            _ => lichess::Side::White,
        };
    });
    here.name.set(opponent.name.clone());
    seek(state, handles);
}

/// Accepts a challenge, or declines it.
pub fn answer(state: AppState, handles: &AppHandles, challenge: &str, yes: bool) {
    let here = state.lichess;
    let Some(client) = client(handles) else {
        return;
    };
    here.expects.set(yes);
    here.challenges
        .update(|open| open.retain(|other| other.id != challenge));
    let id = challenge.to_owned();
    handles.ask(
        "lichess answer",
        move || {
            if yes {
                client.accept(&id)
            } else {
                client.decline(&id, Reason::Generic)
            }
        },
        move |answer| {
            if let Err(error) = answer {
                here.expects.set(false);
                here.notice.set(error.to_string());
            }
        },
    );
}

fn client(handles: &AppHandles) -> Option<Client> {
    let running = handles.lichess.borrow();
    running.online.as_ref().map(|online| online.client.clone())
}

// --- The game on the board -----------------------------------------------------------------

fn is_open(here: LichessState, id: &str) -> bool {
    here.following
        .with_untracked(|following| following.as_deref() == Some(id))
}

/// Puts a game of the account on the board and follows it.
pub fn open_game(state: AppState, handles: &AppHandles, id: &str) {
    let state = state.on(Screen::Lichess);
    let here = state.lichess;
    let told = told(state, handles);
    let mut running = handles.lichess.borrow_mut();
    let Some(online) = &running.online else {
        return;
    };
    let stop = Stop::default();
    let client = online.client.with_stop(Arc::clone(&stop.0));
    let me = online.account.clone();
    // What is asked for in a game goes on when another one is opened.
    let calls = match Calls::new(&online.client, Api::Board, id) {
        Ok(calls) => calls,
        Err(error) => return here.notice.set(error.to_string()),
    };
    running.table = Some((calls, stop));
    drop(running);
    clear_board(state);
    here.tab.set(Tab::Play);
    here.following.set(Some(id.to_owned()));
    let id = id.to_owned();
    background::beside("lichess game", move || follow(&client, &id, &me, &told));
}

fn follow(client: &Client, id: &str, me: &str, told: &Sender<News>) {
    let trouble = |error| drop(told.send(News::Trouble(id.to_owned(), error)));
    let mut seat = match Seat::take(client, Api::Board, id, me) {
        Ok(seat) => seat,
        Err(error) => return trouble(error),
    };
    loop {
        match seat.next(LOOK) {
            Ok(Table::Synced | Table::Changed) => {
                if let Some(game) = seat.game() {
                    let _ = told.send(News::Game(Arc::new(game.clone())));
                }
            }
            Ok(Table::Chat(line)) => drop(told.send(News::Chat(id.to_owned(), line))),
            Ok(Table::Lost(error)) => trouble(error),
            Ok(Table::Nothing) => {}
            Ok(Table::Ended) | Err(Error::Stopped) => return,
            Err(error) => return trouble(error),
        }
    }
}

fn clear_board(state: AppState) {
    let (here, board) = (state.lichess, state.on(Screen::Lichess).board);
    here.open.set(None);
    here.following.set(None);
    here.watched.set(None);
    here.sent.set(None);
    here.chat.set(Vec::new());
    here.notice.set(String::new());
    remote::clear(board);
}

/// Brings the board to where the game is.
fn show(state: AppState, handles: &AppHandles, game: &Arc<Game>) {
    let (here, board) = (state.lichess, state.board);
    let before = here.open.get_untracked();
    let was_over = before.as_ref().is_some_and(|before| before.is_over());
    here.open.set(Some(Arc::clone(game)));
    if before.is_none() {
        let watched = here.watched.with_untracked(Option::is_some);
        remote::begin(board, game.me.filter(|_| !watched), standing(game));
        board.face(game.me != Some(Color::Black));
        remote::rest_engines(state, handles);
    } else {
        // The connection is back.
        here.notice.set(String::new());
        remote::bring_up(state, handles, here.sent, standing(game));
    }
    if game.is_over() && !was_over {
        finish(state, handles, game);
    }
}

fn standing(game: &Game) -> Standing<'_> {
    Standing {
        start: &game.start,
        moves: &game.moves,
        info: BoardInfo {
            white: lichess::player_text(&game.white),
            black: lichess::player_text(&game.black),
            event: format!("Lichess · {}", lichess::game_text(game)),
            date: logic::pgn_date(logic::today_day()),
            result: lichess::result(game).to_owned(),
        },
    }
}

fn finish(state: AppState, handles: &AppHandles, game: &Game) {
    let here = state.lichess;
    here.games
        .update(|games| games.retain(|other| other.id != game.id));
    let ending = Ending {
        words: lichess::ending_text(game),
        result: lichess::result(game),
        last: game.board(),
        own: here.watched.with_untracked(Option::is_none),
        counts: game.status != mujrim_lichess::Status::Aborted && !game.moves.is_empty(),
    };
    remote::finish(state, handles, ending);
    // The rating has changed.
    if let Some(client) = client(handles).filter(|_| game.rated) {
        handles.ask(
            "lichess rating",
            move || client.account(),
            move |profile| {
                if let Ok(profile) = profile {
                    here.profile.set(Some(profile));
                }
            },
        );
    }
}

/// Sends the move that was played on the board.
pub fn moved(state: AppState, handles: &AppHandles, uci: &str) {
    let here = state.lichess;
    let Some(game) = here.open.get_untracked() else {
        return;
    };
    let calls = handles
        .lichess
        .borrow()
        .table
        .as_ref()
        .map(|(calls, _)| calls.clone());
    let (Some(calls), Some(text)) = (calls, game.for_lichess(uci)) else {
        return remote::put_anew(state.board, standing(&game));
    };
    here.sent.set(Some(uci.to_owned()));
    here.notice.set(String::new());
    handles.ask(
        "lichess move",
        move || calls.play(&text, false),
        move |answer| {
            let Err(error) = answer else { return };
            here.notice.set(error.to_string());
            here.sent.set(None);
            // Lichess knows what was played, and the board shows that.
            if let Some(now) = here.open.get_untracked().filter(|now| now.id == game.id) {
                remote::put_anew(state.board, standing(&now));
            }
        },
    );
}

/// What can be done in a game besides moving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Draw(bool),
    Takeback(bool),
    Resign,
    Abort,
    ClaimWin,
    ClaimDraw,
}

pub fn act(state: AppState, handles: &AppHandles, act: Act) {
    let here = state.lichess;
    let calls = handles
        .lichess
        .borrow()
        .table
        .as_ref()
        .map(|(calls, _)| calls.clone());
    let Some(calls) = calls else {
        return;
    };
    handles.ask(
        "lichess game",
        move || match act {
            Act::Draw(yes) => calls.draw(yes),
            Act::Takeback(yes) => calls.takeback(yes),
            Act::Resign => calls.resign(),
            Act::Abort => calls.abort(),
            Act::ClaimWin => calls.claim_victory(),
            Act::ClaimDraw => calls.claim_draw(),
        },
        move |answer| {
            if let Err(error) = answer {
                here.notice.set(error.to_string());
            }
        },
    );
}

/// Sends what was typed to the opponent.
pub fn say(state: AppState, handles: &AppHandles) {
    let here = state.lichess;
    let text = here.message.get_untracked().trim().to_owned();
    let calls = handles
        .lichess
        .borrow()
        .table
        .as_ref()
        .map(|(calls, _)| calls.clone());
    let Some(calls) = calls.filter(|_| !text.is_empty()) else {
        return;
    };
    here.message.set(String::new());
    handles.ask(
        "lichess chat",
        move || calls.chat(Room::Player, &text),
        move |answer| {
            if let Err(error) = answer {
                here.notice.set(error.to_string());
            }
        },
    );
}

/// Takes a game off the board that has ended, is only watched or has no clock.
pub fn close_game(state: AppState, handles: &AppHandles) {
    if !Effect::untrack(|| state.lichess.can_close()) {
        return;
    }
    handles.lichess.borrow_mut().table = None;
    clear_board(state);
}

/// What goes on while another page is in front.
pub fn activity(state: AppState) -> Option<String> {
    let here = state.lichess;
    if here.is_playing() {
        let mine = here
            .open
            .with(|game| game.as_ref().is_some_and(|game| game.is_my_turn()));
        return Some(if mine { "Your move" } else { "Lichess game" }.to_owned());
    }
    if here.challenges.with(|open| !open.is_empty()) {
        return Some("Challenge".to_owned());
    }
    let running = here.bots.with(|bots| {
        let runs = |bot: &&BotRun| bot.stage != BotStage::Stopped;
        bots.iter().filter(runs).count()
    });
    (running > 0).then(|| logic::counted(running, "bot"))
}

// --- Bots ----------------------------------------------------------------------------------

pub fn start_bot(state: AppState, handles: &AppHandles, id: &str) {
    let here = state.lichess;
    let Some(account) = here.account(id) else {
        return;
    };
    let (plan, now) = Effect::untrack(|| (here.plan(id), here.bot(id)));
    if now.is_some_and(|bot| bot.stage != BotStage::Stopped) {
        return;
    }
    here.bots.update(|bots| {
        bots.retain(|bot| bot.account != id);
        bots.push(BotRun {
            account: id.to_owned(),
            stage: BotStage::Starting,
            games: Vec::new(),
            log: Vec::new(),
            trouble: None,
        });
    });
    let (site, told, id) = (
        here.site.get_untracked(),
        told(state, handles),
        id.to_owned(),
    );
    background::beside("lichess bot", move || {
        lichess::run_bot(&site, &account, &plan, |news| {
            let _ = told.send(News::Bot(id.clone(), news));
        });
    });
}

pub fn end_bot(state: AppState, handles: &AppHandles, id: &str, stopping: Stopping) {
    if let Some(brake) = handles.lichess.borrow().bots.get(id) {
        brake.stop(stopping);
        state
            .lichess
            .change_bot(id, |bot| bot.stage = BotStage::Ending);
    }
}

fn hear_bot(state: AppState, handles: &AppHandles, id: &str, news: &BotNews) {
    let here = state.lichess;
    match news {
        BotNews::Running(brake) => {
            handles
                .lichess
                .borrow_mut()
                .bots
                .insert(id.to_owned(), brake.clone());
            here.change_bot(id, |bot| bot.stage = BotStage::Running);
        }
        BotNews::Game(game) => {
            here.change_bot(id, |bot| {
                match bot.games.iter_mut().find(|other| other.id == game.id) {
                    Some(known) => *known = Arc::clone(game),
                    None => bot.games.push(Arc::clone(game)),
                }
                bot.games.retain(|game| !game.is_over());
            });
            let watched = here
                .watched
                .with_untracked(|watched| watched.as_deref() == Some(id));
            if watched && is_open(here, &game.id) {
                show(state, handles, game);
            }
        }
        BotNews::Said(text) => here.change_bot(id, |bot| {
            if bot.log.len() == LOG_LINES {
                bot.log.remove(0);
            }
            bot.log.push(text.clone());
        }),
        BotNews::Over(trouble) => {
            handles.lichess.borrow_mut().bots.remove(id);
            here.change_bot(id, |bot| {
                bot.stage = BotStage::Stopped;
                bot.games.clear();
                bot.trouble.clone_from(trouble);
            });
        }
    }
}

/// Puts a game of a bot on the board, where it can only be watched.
pub fn watch(state: AppState, handles: &AppHandles, bot: &str, game: &Arc<Game>) {
    let state = state.on(Screen::Lichess);
    let here = state.lichess;
    if Effect::untrack(|| here.is_playing()) {
        here.notice
            .set("Finish your own game first. There is one board.".to_owned());
        return;
    }
    handles.lichess.borrow_mut().table = None;
    clear_board(state);
    here.watched.set(Some(bot.to_owned()));
    here.following.set(Some(game.id.clone()));
    show(state, handles, game);
}

/// Ends everything when the window closes. Games of bots go on, and a bot that is started again
/// finds them.
pub fn leave(handles: &AppHandles) {
    let mut running = handles.lichess.borrow_mut();
    for brake in running.bots.values() {
        brake.stop(Stopping::Now);
    }
    *running = Running::default();
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use mujrim_lichess::server::{Reply, Server};

    use super::*;
    use crate::app_core::lichess::tests::account as test_account;
    use crate::floem_ui::harness::{TestApp, library};
    use crate::floem_ui::{actions, explore};

    type Line = Arc<Mutex<Option<Sender<Option<String>>>>>;

    /// A Lichess where Ada plays Bob.
    struct Lichess {
        server: Server,
        events: Line,
        table: Line,
    }

    const START: &str = r#"{"type":"gameStart","game":{"gameId":"abcdefgh","color":"white","fen":"x","variant":{"key":"standard"},"speed":"blitz","opponent":{"id":"bob","username":"Bob","rating":1500},"isMyTurn":true}}"#;

    impl Lichess {
        fn open() -> Self {
            Self::open_for(Role::Person)
        }

        fn open_for(role: Role) -> Self {
            let title = if role == Role::Bot { "BOT" } else { "CM" };
            let (events, table) = (Line::default(), Line::default());
            let (ears, seat) = (Arc::clone(&events), Arc::clone(&table));
            let open = |line: &Line| {
                let (reply, sender) = Reply::stream();
                *line.lock().expect("a line") = Some(sender);
                reply
            };
            let server = Server::start(move |asked| match asked.path.as_str() {
                "/api/account" => Reply::ok(&format!(
                    r#"{{"id":"ada","username":"Ada","title":"{title}","perfs":{{"blitz":{{"games":9,"rating":2000}}}}}}"#
                )),
                "/api/stream/event" => open(&ears),
                "/api/board/game/stream/abcdefgh" | "/api/bot/game/stream/abcdefgh" => open(&seat),
                "/api/board/game/abcdefgh/move/a2a3" => {
                    Reply::json(400, r#"{"error":"Not your turn"}"#)
                }
                _ => Reply::ok(r#"{"ok":true}"#),
            });
            Self {
                server,
                events,
                table,
            }
        }

        fn say(line: &Line, text: &str) {
            let line = line.lock().expect("a line");
            let sender = line.as_ref().expect("somebody listens");
            sender.send(Some(format!("{text}\n"))).expect("it is open");
        }

        fn sit(&self) {
            let state = Self::state("", "started");
            let full = format!(
                r#"{{"type":"gameFull","id":"abcdefgh","variant":{{"key":"standard","name":"x"}},"clock":{{"initial":180000,"increment":2000}},"speed":"blitz","rated":true,"createdAt":1,"white":{{"id":"ada","name":"Ada","rating":2000}},"black":{{"id":"bob","name":"Bob","rating":1500}},"initialFen":"startpos","state":{state}}}"#
            );
            Self::say(&self.table, &full);
        }

        /// The same game without a clock.
        fn sit_without_a_clock(&self) {
            let full = r#"{"type":"gameFull","id":"abcdefgh","variant":{"key":"standard","name":"x"},"speed":"correspondence","rated":true,"createdAt":1,"white":{"id":"ada","name":"Ada","rating":2000},"black":{"id":"bob","name":"Bob","rating":1500},"initialFen":"startpos","state":{"type":"gameState","moves":"","wtime":2147483647,"btime":2147483647,"winc":0,"binc":0,"status":"started"}}"#;
            Self::say(&self.table, full);
        }

        fn state(moves: &str, status: &str) -> String {
            format!(
                r#"{{"type":"gameState","moves":"{moves}","wtime":170000,"btime":160000,"winc":2000,"binc":2000,"status":"{status}"}}"#
            )
        }
    }

    fn until(app: &mut TestApp, what: &str, holds: impl Fn(&TestApp) -> bool) {
        for _ in 0..500 {
            app.settle();
            if holds(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let notice = app.state.lichess.notice.get_untracked();
        panic!("{what} did not happen: {notice:?}");
    }

    /// Ada is online and sits at the game with Bob.
    fn playing(lichess: &Lichess) -> TestApp {
        playing_at(lichess, Lichess::sit)
    }

    fn playing_at(lichess: &Lichess, sit: impl Fn(&Lichess)) -> TestApp {
        lichess::keyring()
            .put(&test_account("Ada", Role::Person))
            .expect("a keyring");
        let mut app = TestApp::open();
        app.state.lichess.site.set(lichess.server.site());
        app.click("Lichess");
        until(&mut app, "the connection", |app| {
            app.state.lichess.online.get_untracked()
        });
        Lichess::say(&lichess.events, START);
        let table = Arc::clone(&lichess.table);
        until(&mut app, "sitting down", move |_| {
            table.lock().expect("a line").is_some()
        });
        sit(lichess);
        until(&mut app, "the game", |app| {
            app.state.lichess.open.with_untracked(Option::is_some)
        });
        app
    }

    fn moves(app: &TestApp) -> Vec<String> {
        app.board(Screen::Lichess).move_log.get_untracked()
    }

    #[test]
    fn a_game_on_lichess_is_played_on_the_board() {
        let lichess = Lichess::open();
        let mut app = playing(&lichess);
        assert!(app.shows("Ada (2000)") && app.shows("Bob (1500)"));
        assert!(app.shows("2:4") || app.shows("2:5"), "{:?}", app.texts());
        assert!(!actions::shows_engine_help(app.state.on(Screen::Lichess)));

        app.play("e2e4");
        let server = &lichess.server;
        until(&mut app, "the move", |_| {
            let posted = server.posted();
            posted.iter().any(|post| post.contains("/move/e2e4"))
        });
        Lichess::say(&lichess.table, &Lichess::state("e2e4", "started"));
        Lichess::say(&lichess.table, &Lichess::state("e2e4 e7e5", "started"));
        until(&mut app, "the answer", |app| moves(app).len() == 2);
        assert_eq!(moves(&app), ["e2e4", "e7e5"]);

        let end = Lichess::state("e2e4 e7e5", "resign");
        let end = end.replace("\"status\"", "\"winner\":\"white\",\"status\"");
        Lichess::say(&lichess.table, &end);
        until(&mut app, "the end", |app| app.shows("Review game"));
        assert!(!app.state.lichess.is_playing());
        let games = library().search(&mujrim_study::database::GameQuery::default());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].metadata.white, "Ada (2000)");
        assert_eq!(games[0].metadata.result, "1-0");
    }

    #[test]
    fn a_move_that_lichess_refuses_is_taken_back() {
        let lichess = Lichess::open();
        let mut app = playing(&lichess);
        app.play("a2a3");
        until(&mut app, "the refusal", |app| {
            !app.state.lichess.notice.with_untracked(String::is_empty)
        });
        assert_eq!(moves(&app), [""; 0]);
        assert!(app.shows("Not your turn"));
    }

    #[test]
    fn engines_rest_during_a_game_on_lichess() {
        let lichess = Lichess::open();
        let mut app = playing(&lichess);
        app.state.screen.set(Screen::Analysis);
        app.settle();
        explore::start(app.state.on(Screen::Analysis), &app.handles);
        app.settle();
        let status = app.board(Screen::Analysis).status.get_untracked();
        assert_eq!(status, remote::ENGINES_REST);
        // The navigation says that the game waits.
        assert!(app.shows("Your move"));
    }

    #[test]
    fn nothing_else_is_looked_at_by_engines_either() {
        let lichess = Lichess::open();
        let app = playing(&lichess);
        crate::floem_ui::players::look_at_losses(app.state, &app.handles);
        let players = app.state.players;
        assert_eq!(players.notice.get_untracked(), remote::ENGINES_REST);
        assert!(players.looked_at.with_untracked(Option::is_none));
    }

    #[test]
    fn a_game_keeps_its_account() {
        let lichess = Lichess::open();
        let app = playing(&lichess);
        let here = app.state.lichess;
        let other = test_account("Cy", Role::Person);
        signed_in(app.state, &app.handles, Role::Person, &Ok(other));
        assert!(here.account("cy").is_some());
        choose(app.state, &app.handles, "cy");
        sign_out(app.state, &app.handles, "ada");
        assert!(
            here.notice
                .get_untracked()
                .starts_with("Your game goes on.")
        );
        assert!(here.account("ada").is_some());
        assert!(Effect::untrack(|| here.is_playing()));
        let online = app.handles.lichess.borrow();
        let account = online.online.as_ref().map(|online| online.account.clone());
        assert_eq!(account.as_deref(), Some("ada"));
    }

    #[test]
    fn a_game_without_a_clock_is_closed_and_opened_again() {
        let lichess = Lichess::open();
        let mut app = playing_at(&lichess, Lichess::sit_without_a_clock);
        let rest = |app: &TestApp| Effect::untrack(|| remote::engines_rest(app.state));
        assert!(rest(&app));
        app.scroll_to(floem::kurbo::Point::new(1090.0, 300.0), "Close for now");
        app.click("Close for now");
        assert!(!rest(&app));
        *lichess.table.lock().expect("a line") = None;
        app.scroll_to(floem::kurbo::Point::new(1090.0, 300.0), "Open");
        app.click("Open");
        let table = Arc::clone(&lichess.table);
        until(&mut app, "sitting down", move |_| {
            table.lock().expect("a line").is_some()
        });
        lichess.sit_without_a_clock();
        until(&mut app, "the game", |app| {
            app.state.lichess.open.with_untracked(Option::is_some)
        });
        assert!(rest(&app));
    }

    #[test]
    fn a_game_on_the_clock_cannot_be_closed() {
        let lichess = Lichess::open();
        let app = playing(&lichess);
        assert!(!app.offers("Close for now"));
        close_game(app.state.on(Screen::Lichess), &app.handles);
        assert!(app.state.lichess.open.with_untracked(Option::is_some));
    }

    #[test]
    fn a_challenge_can_be_declined() {
        let lichess = Lichess::open();
        lichess::keyring()
            .put(&test_account("Ada", Role::Person))
            .expect("a keyring");
        let mut app = TestApp::open();
        app.state.lichess.site.set(lichess.server.site());
        app.click("Lichess");
        until(&mut app, "the connection", |app| {
            app.state.lichess.online.get_untracked()
        });
        let challenge = |id: &str, from: &str| {
            format!(
                r#"{{"type":"challenge","challenge":{{"id":"{id}","url":"x","status":"created","challenger":{{"id":"{from}","name":"{from}","rating":1500}},"destUser":null,"variant":{{"key":"standard","name":"x"}},"rated":false,"speed":"rapid","timeControl":{{"type":"clock","limit":600,"increment":0}},"color":"random","perf":{{"name":"Rapid"}}}}}}"#
            )
        };
        // What Ada asks others is no question to Ada.
        Lichess::say(&lichess.events, &challenge("mine1234", "ada"));
        Lichess::say(&lichess.events, &challenge("bobs1234", "Bob"));
        until(&mut app, "the challenge", |app| {
            app.shows("Bob (1500) wants to play")
        });
        assert_eq!(app.state.lichess.challenges.with_untracked(Vec::len), 1);
        app.click("Decline");
        let server = &lichess.server;
        until(&mut app, "the answer", |_| {
            let posted = server.posted();
            posted
                .iter()
                .any(|post| post.contains("/challenge/bobs1234/decline"))
        });
        assert!(!app.shows("wants to play"));
    }

    #[cfg(unix)]
    #[test]
    fn a_bot_plays_and_can_be_watched() {
        let engine = crate::app_core::storage::test_support::engine(
            "opener",
            r#"while read -r line; do case "$line" in
uci) echo "id name Opener"; echo uciok;;
isready) echo readyok;;
go*) echo "info depth 3 score cp 20 pv e2e4"; echo "bestmove e2e4";;
quit) exit;;
esac; done"#,
        );
        lichess::keyring()
            .put(&test_account("Ada", Role::Bot))
            .expect("a keyring");
        let lichess = Lichess::open_for(Role::Bot);
        let mut app = TestApp::open();
        app.state.lichess.site.set(lichess.server.site());
        app.click("Lichess");
        // The bots of the app have a page of this name too.
        app.state.lichess.tab.set(Tab::Bots);
        app.settle();
        let player = crate::app_core::engine::PlayerConfig::engine(
            engine.to_string_lossy().into_owned(),
            crate::app_core::uci_process::ExternalEngineProtocol::Uci,
        );
        app.state
            .lichess
            .change_plan("ada", |plan| plan.engine = player.encode());
        app.click("Start");
        let events = Arc::clone(&lichess.events);
        until(&mut app, "the bot online", move |_| {
            events.lock().expect("a line").is_some()
        });
        Lichess::say(&lichess.events, START);
        let table = Arc::clone(&lichess.table);
        until(&mut app, "sitting down", move |_| {
            table.lock().expect("a line").is_some()
        });
        lichess.sit();
        let server = &lichess.server;
        until(&mut app, "the move", |_| {
            let posted = server.posted();
            posted
                .iter()
                .any(|post| post.contains("/api/bot/game/abcdefgh/move/e2e4"))
        });
        until(&mut app, "the game", |app| app.shows("Watch"));
        app.click("Watch");
        assert!(app.shows("Stop watching"));
        Lichess::say(&lichess.table, &Lichess::state("e2e4", "started"));
        until(&mut app, "the move on the board", |app| {
            moves(app) == ["e2e4"]
        });
        // Nobody moves for the bot, and nobody helps it.
        app.play("e7e5");
        assert_eq!(moves(&app), ["e2e4"]);
        app.click("Stop watching");
        assert!(moves(&app).is_empty());
        app.click("Stop now");
        assert!(app.shows("Stop Ada now?"));
        app.click("Keep playing");
        end_bot(app.state, &app.handles, "ada", Stopping::Now);
        until(&mut app, "the end", |app| app.shows("Not running"));
    }

    #[test]
    fn a_bot_without_an_engine_says_so() {
        lichess::keyring()
            .put(&test_account("Robo", Role::Bot))
            .expect("a keyring");
        let mut app = TestApp::open();
        app.click("Lichess");
        // A bot is nobody who plays from here.
        assert!(app.shows("Sign in with Lichess"));
        // The bots of the app have a page of this name too.
        app.state.lichess.tab.set(Tab::Bots);
        app.settle();
        app.click("Start");
        until(&mut app, "the reason", |app| {
            let bot = app.state.lichess.bots.get_untracked();
            bot.first().is_some_and(|bot| bot.trouble.is_some())
        });
        assert!(app.shows("Start"));
        app.click("Sign out");
        assert!(app.shows("Sign Robo out?"));
    }

    #[test]
    fn a_sign_in_can_be_called_off() {
        let mut app = TestApp::open();
        app.click("Lichess");
        app.click("Sign in with Lichess");
        assert!(app.shows("Go on in your browser."));
        app.click("Cancel");
        assert!(app.shows("Sign in with Lichess"));
        assert!(app.handles.lichess.borrow().signing.is_none());
    }
}
