//! The work of the page Servers: a visit on a chess server, and the game that is played or watched
//! there. The server is heard on a thread of its own, and nothing helps a person during a game.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use floem::prelude::*;
use floem::reactive::ChannelSignal;
use mujrim_ics::{About, Game, Guest, News, Offer, Seek, Visit};
use types::Color;

use crate::app_core::choices::LastChoices;
use crate::app_core::logic;
use crate::app_core::servers::{self, Wish};
use crate::app_core::settings::Screen;

use super::remote::{self, Ending, Standing};
use super::session::GameInfo;
use super::state::{AppHandles, AppState};

/// How many lines of the server are kept.
const LOG_LINES: usize = 400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Play,
    Talk,
}

impl Tab {
    pub const ALL: [Self; 2] = [Self::Play, Self::Talk];
}

impl std::fmt::Display for Tab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Play => "Play",
            Self::Talk => "Commands",
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Away,
    Connecting,
    /// Inside, under this name.
    Inside(String),
}

#[derive(Clone, Copy)]
pub struct ServersState {
    pub tab: RwSignal<Tab>,
    pub address: RwSignal<String>,
    pub name: RwSignal<String>,
    /// Gone as soon as it is sent, and never saved.
    pub password: RwSignal<String>,
    pub stage: RwSignal<Stage>,
    pub seeks: RwSignal<Vec<Seek>>,
    pub offers: RwSignal<Vec<Offer>>,
    pub wish: RwSignal<Wish>,
    /// Who is asked for a game. Empty for anybody.
    pub rival: RwSignal<String>,
    pub seeking: RwSignal<bool>,
    /// A game to watch was asked for.
    watches: RwSignal<bool>,
    /// The game on the board.
    pub open: RwSignal<Option<Arc<Game>>>,
    /// An own game without a clock that was closed and goes on.
    pub left: RwSignal<Option<Arc<Game>>>,
    sent: RwSignal<Option<String>>,
    pub chat: RwSignal<Vec<String>>,
    pub message: RwSignal<String>,
    pub notice: RwSignal<String>,
    /// What the server says, with a number for each line.
    pub log: RwSignal<Vec<(usize, String)>>,
    pub typed: RwSignal<String>,
}

impl ServersState {
    pub fn new(last: &LastChoices) -> Self {
        Self {
            tab: RwSignal::new(Tab::default()),
            address: RwSignal::new(last.server.clone()),
            name: RwSignal::new(last.server_name.clone()),
            password: RwSignal::new(String::new()),
            stage: RwSignal::new(Stage::default()),
            seeks: RwSignal::new(Vec::new()),
            offers: RwSignal::new(Vec::new()),
            wish: RwSignal::new(last.server_wish.clone()),
            rival: RwSignal::new(String::new()),
            seeking: RwSignal::new(false),
            watches: RwSignal::new(false),
            open: RwSignal::new(None),
            left: RwSignal::new(None),
            sent: RwSignal::new(None),
            chat: RwSignal::new(Vec::new()),
            message: RwSignal::new(String::new()),
            notice: RwSignal::new(String::new()),
            log: RwSignal::new(Vec::new()),
            typed: RwSignal::new(String::new()),
        }
    }

    pub fn is_inside(self) -> bool {
        self.stage.with(|stage| matches!(stage, Stage::Inside(_)))
    }

    /// Whether the person is playing the game on the board.
    pub fn is_playing(self) -> bool {
        self.open.with(|game| {
            let game = game.as_ref();
            game.is_some_and(|game| game.me.is_some() && !game.is_over())
        })
    }

    /// Whether the game can leave the board while it goes on. With a clock it cannot.
    pub fn can_close(self) -> bool {
        let has_clock = |game: &Arc<Game>| game.clock.is_some();
        !self.is_playing() || !self.open.with(|game| game.as_ref().is_some_and(has_clock))
    }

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

    fn note(self, text: &str) {
        self.log.update(|lines| {
            let next = lines.last().map_or(0, |(number, _)| number + 1);
            if lines.len() == LOG_LINES {
                lines.remove(0);
            }
            lines.push((next, text.to_owned()));
        });
    }
}

/// The visit, and a number that tells it from those before.
#[derive(Default)]
pub struct Running {
    told: Option<Sender<(u64, News)>>,
    visit: Option<Visit>,
    number: u64,
}

pub type ServersHandle = Rc<RefCell<Running>>;

// --- Coming and going ----------------------------------------------------------------------

pub fn connect(state: AppState, handles: &AppHandles) {
    let here = state.servers;
    leave(handles);
    forget(state);
    here.log.set(Vec::new());
    let address = here.address.get_untracked().trim().to_owned();
    let guest = Guest {
        name: here.name.get_untracked().trim().to_owned(),
        password: here.password.get_untracked(),
    };
    here.password.set(String::new());
    if address.is_empty() {
        return here
            .notice
            .set("Type the address of a server first.".to_owned());
    }
    if !guest.name.is_empty() && !servers::is_name(&guest.name) {
        return here
            .notice
            .set("A name has 3 to 17 letters and nothing else.".to_owned());
    }
    here.notice.set(String::new());
    here.stage.set(Stage::Connecting);

    let number = {
        let mut running = handles.servers.borrow_mut();
        running.number += 1;
        running.number
    };
    let told = told(state, handles);
    let visit = mujrim_ics::visit(&address, guest, move |news| {
        told.send((number, news)).is_ok()
    });
    handles.servers.borrow_mut().visit = Some(visit);
}

/// Where every visit sends what it hears, with its number.
fn told(state: AppState, handles: &AppHandles) -> Sender<(u64, News)> {
    if let Some(told) = &handles.servers.borrow().told {
        return told.clone();
    }
    let (told, news) = mpsc::channel();
    let scope = handles.ui_scope;
    let news = scope.enter(|| ChannelSignal::new(news));
    handles.servers.borrow_mut().told = Some(told.clone());
    let after = handles.clone();
    scope.create_effect(move |_| {
        news.with(|news: &Option<(u64, News)>| {
            // What an earlier visit still says is about nothing on the page.
            if let Some((number, news)) = news
                && after.servers.borrow().number == *number
            {
                Effect::untrack(|| take(state.on(Screen::Servers), &after, news));
            }
        });
    });
    told
}

/// Hangs up.
pub fn disconnect(state: AppState, handles: &AppHandles) {
    say(handles, "quit");
    leave(handles);
    forget(state);
    state.servers.notice.set(String::new());
}

/// Ends the visit when the window closes as well.
pub fn leave(handles: &AppHandles) {
    let mut running = handles.servers.borrow_mut();
    running.visit = None;
    running.number += 1;
}

/// Clears what only holds during a visit. A game that is over stays on the board.
fn forget(state: AppState) {
    let here = state.servers;
    here.stage.set(Stage::Away);
    here.seeks.set(Vec::new());
    here.offers.set(Vec::new());
    here.seeking.set(false);
    here.left.set(None);
    if here
        .open
        .with_untracked(|game| game.as_ref().is_some_and(|game| !game.is_over()))
    {
        clear_board(state);
    }
}

fn say(handles: &AppHandles, command: &str) {
    if let Some(visit) = &handles.servers.borrow().visit {
        visit.say(command);
    }
}

fn take(state: AppState, handles: &AppHandles, news: &News) {
    let here = state.servers;
    match news {
        News::Inside(name) => here.stage.set(Stage::Inside(name.clone())),
        News::Seeks(seeks) => {
            let mut seeks = seeks.clone();
            seeks.retain(servers::can_play);
            // People first, then the strongest.
            seeks.sort_by_key(|seek| (seek.computer, std::cmp::Reverse(seek.rating)));
            here.seeks.set(seeks);
        }
        News::Offers(offers) => here.offers.set(offers.clone()),
        News::Game(game) => hear_game(state, handles, game),
        News::Unwatched(number) => {
            let gone = here.open.with_untracked(|game| {
                let game = game.as_ref();
                game.is_some_and(|game| game.number == *number && game.me.is_none())
            });
            if gone {
                clear_board(state);
            }
        }
        News::Said { name, text } => {
            let line = format!("{name}: {text}");
            here.note(&line);
            let opponent = here.open.with_untracked(|game| {
                let game = game.as_ref();
                game.is_some_and(|game| game.white.name == *name || game.black.name == *name)
            });
            if opponent {
                here.chat.update(|lines| lines.push(line));
            }
        }
        News::Refused(words) => {
            here.notice.set(words.clone());
            here.sent.set(None);
            if let Some(game) = here.open.get_untracked() {
                remote::put_anew(state.board, standing(&game));
            }
        }
        News::Text(text) => {
            here.note(text);
            // A question that the server does not take would otherwise wait for ever.
            if here.seeking.get_untracked() && is_refusal(text) {
                here.seeking.set(false);
                here.notice.set(text.clone());
            }
        }
        News::Over(trouble) => {
            handles.servers.borrow_mut().visit = None;
            forget(state);
            here.notice.set(trouble.to_string());
        }
    }
}

fn is_refusal(text: &str) -> bool {
    const WORDS: [&str; 7] = [
        "There is no player matching",
        "You can only have",
        "Only registered",
        "Unregistered players cannot",
        "declines the match",
        "is not logged in",
        "You can't",
    ];
    WORDS.iter().any(|words| text.contains(words))
}

// --- Finding a game ------------------------------------------------------------------------

/// Asks for the game that is set up.
pub fn seek(state: AppState, handles: &AppHandles) {
    let here = state.servers;
    let rival = here.rival.get_untracked().trim().to_owned();
    if !rival.is_empty() && !servers::is_name(&rival) {
        return here
            .notice
            .set("A name has 3 to 17 letters and nothing else.".to_owned());
    }
    here.notice.set(String::new());
    here.seeking.set(true);
    let command = here.wish.with_untracked(|wish| wish.command(&rival));
    say(handles, &command);
}

/// Takes the questions back.
pub fn stop_seeking(state: AppState, handles: &AppHandles) {
    state.servers.seeking.set(false);
    say(handles, "unseek");
    say(handles, "withdraw all");
}

/// Plays with somebody who looks for a game.
pub fn play(state: AppState, handles: &AppHandles, seek: u32) {
    state.servers.notice.set(String::new());
    say(handles, &format!("play {seek}"));
}

pub fn answer(state: AppState, handles: &AppHandles, offer: u32, yes: bool) {
    let here = state.servers;
    here.offers
        .update(|offers| offers.retain(|other| other.number != offer));
    let word = if yes { "accept" } else { "decline" };
    say(handles, &format!("{word} {offer}"));
}

/// Watches the best game of a kind, in the place of the one that was watched.
pub fn watch(state: AppState, handles: &AppHandles, kind: char) {
    if Effect::untrack(|| state.servers.is_playing()) {
        return;
    }
    close_game(state, handles);
    state.servers.watches.set(true);
    say(handles, &format!("observe /{kind}"));
}

// --- The game on the board -----------------------------------------------------------------

fn clear_board(state: AppState) {
    let here = state.servers;
    here.open.set(None);
    here.sent.set(None);
    here.chat.set(Vec::new());
    remote::clear(state.on(Screen::Servers).board);
}

fn standing(game: &Game) -> Standing<'_> {
    let result = game.end.as_ref().map_or("*", |end| end.result.as_str());
    Standing {
        start: &game.start,
        moves: &game.moves,
        info: GameInfo {
            white: servers::player_text(&game.white),
            black: servers::player_text(&game.black),
            event: format!("Chess server · {}", servers::game_text(game)),
            date: logic::pgn_date(logic::today_day()),
            result: result.to_owned(),
        },
    }
}

fn hear_game(state: AppState, handles: &AppHandles, game: &Arc<Game>) {
    let here = state.servers;
    let was_left = here
        .left
        .with_untracked(|left| left.as_ref().is_some_and(|left| left.number == game.number));
    if was_left && !game.is_over() {
        return here.left.set(Some(Arc::clone(game)));
    }
    let before = here.open.get_untracked();
    let goes_on = before
        .as_ref()
        .is_some_and(|before| before.number == game.number && !before.is_over());
    if goes_on {
        here.open.set(Some(Arc::clone(game)));
        remote::bring_up(state, handles, here.sent, standing(game));
    } else {
        // An own game comes first. Another one is shown only if somebody asked for it.
        let asked = here.watches.get_untracked() && before.is_none();
        let busy = !Effect::untrack(|| here.can_close());
        // One that was closed comes back at its end, to be kept.
        if busy || (game.is_over() && !was_left) || (game.me.is_none() && !asked) {
            return;
        }
        if was_left {
            here.left.set(None);
        } else if Effect::untrack(|| here.is_playing()) {
            here.left.set(before);
        }
        put_up(state, handles, game);
        if game.me.is_some() && !was_left {
            here.tab.set(Tab::Play);
            state.screen.set(Screen::Servers);
        }
    }
    if let Some(end) = &game.end {
        let ending = Ending {
            words: servers::ending_text(game),
            result: &end.result,
            last: game.board(),
            own: game.me.is_some(),
            counts: game.me.is_some() && end.result != "*" && !game.moves.is_empty(),
        };
        remote::finish(state, handles, ending);
        here.offers
            .update(|offers| offers.retain(|offer| offer.about == About::Game));
    }
}

/// Puts a game on the board that was not there.
fn put_up(state: AppState, handles: &AppHandles, game: &Arc<Game>) {
    let (here, board) = (state.servers, state.board);
    clear_board(state);
    here.notice.set(String::new());
    here.seeking.set(false);
    here.watches.set(false);
    here.open.set(Some(Arc::clone(game)));
    remote::begin(board, game.me, standing(game));
    board.face(game.me != Some(Color::Black));
    remote::rest_engines(state, handles);
}

/// Goes back to the game that was closed.
pub fn return_to_game(state: AppState, handles: &AppHandles) {
    let here = state.servers;
    if let Some(game) = here.left.get_untracked() {
        here.left.set(None);
        put_up(state.on(Screen::Servers), handles, &game);
    }
}

/// Sends the move that was played on the board.
pub fn moved(state: AppState, handles: &AppHandles, uci: &str) {
    let here = state.servers;
    let Some(game) = here.open.get_untracked() else {
        return;
    };
    let Some(text) = game.for_server(uci) else {
        return remote::put_anew(state.board, standing(&game));
    };
    here.sent.set(Some(uci.to_owned()));
    here.notice.set(String::new());
    say(handles, &text);
}

/// What can be done in a game besides moving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Draw,
    Takeback,
    Adjourn,
    Abort,
    Resign,
    /// Wins on time, where the server does not look by itself.
    Flag,
    Rematch,
}

pub fn act(state: AppState, handles: &AppHandles, act: Act) {
    state.servers.notice.set(String::new());
    let mine = Effect::untrack(|| {
        let game = state.servers.open.get();
        game.is_some_and(|game| game.is_my_turn())
    });
    say(
        handles,
        match act {
            Act::Draw => "draw",
            // The own last move: the answer to it has to go as well when there is one.
            Act::Takeback if mine => "takeback 2",
            Act::Takeback => "takeback 1",
            Act::Adjourn => "adjourn",
            Act::Abort => "abort",
            Act::Resign => "resign",
            Act::Flag => "flag",
            Act::Rematch => "rematch",
        },
    );
    if act == Act::Rematch {
        state.servers.seeking.set(true);
    }
}

/// Sends what was typed to the opponent.
pub fn talk(state: AppState, handles: &AppHandles) {
    let here = state.servers;
    let text = here.message.get_untracked().trim().to_owned();
    if text.is_empty() {
        return;
    }
    here.message.set(String::new());
    say(handles, &format!("say {text}"));
    here.chat.update(|lines| lines.push(format!("You: {text}")));
}

/// Sends a command as it was typed.
pub fn send_typed(state: AppState, handles: &AppHandles) {
    let here = state.servers;
    let text = here.typed.get_untracked().trim().to_owned();
    if !text.is_empty() {
        here.typed.set(String::new());
        send(state, handles, &text);
    }
}

pub fn send(state: AppState, handles: &AppHandles, command: &str) {
    let here = state.servers;
    here.note(&format!("> {command}"));
    // Whoever watches a game by a command sees it on the board.
    let word = command.split_whitespace().next().unwrap_or_default();
    if matches!(word, "observe" | "obs" | "ob" | "o") && !Effect::untrack(|| here.is_playing()) {
        close_game(state, handles);
        here.watches.set(true);
    }
    say(handles, command);
}

/// Takes a game off the board that has ended, is only watched or has no clock.
pub fn close_game(state: AppState, handles: &AppHandles) {
    let here = state.servers;
    if !Effect::untrack(|| here.can_close()) {
        return;
    }
    if let Some(game) = here.open.get_untracked().filter(|game| !game.is_over()) {
        if game.me.is_some() {
            here.left.set(Some(game));
        } else {
            say(handles, &format!("unobserve {}", game.number));
        }
    }
    here.seeking.set(false);
    clear_board(state);
}

/// What goes on while another page is in front.
pub fn activity(state: AppState) -> Option<String> {
    let here = state.servers;
    if here.is_playing() {
        let mine = here
            .open
            .with(|game| game.as_ref().is_some_and(|game| game.is_my_turn()));
        return Some(if mine { "Your move" } else { "Server game" }.to_owned());
    }
    let waits = here
        .left
        .with(|game| game.as_ref().is_some_and(|game| game.is_my_turn()));
    if waits {
        return Some("Your move".to_owned());
    }
    let asked = here.offers.with(|offers| !offers.is_empty());
    asked.then(|| "Challenge".to_owned())
}

#[cfg(test)]
mod tests {
    use mujrim_ics::server::Server;
    use types::{Board, Variant};

    use super::*;
    use crate::floem_ui::explore;
    use crate::floem_ui::harness::{TestApp, library};

    /// The line a server sends for the position after these moves.
    fn line(moves: &[&str], relation: i32) -> String {
        let mut board = Board::start(Variant::Standard);
        for uci in moves {
            let mv = logic::apply_uci_move(&mut board.clone(), uci).expect("a legal move");
            board.make_move(mv);
        }
        mujrim_ics::server::diagram(&board, 7, relation)
    }

    const INFO: &str =
        "<g1> 7 p=0 t=blitz r=0 u=1,0 it=300,0 i=300,0 pt=0 rt=0,1500 ts=1,0 m=2 n=0";

    fn until(app: &mut TestApp, what: &str, holds: impl Fn(&TestApp) -> bool) {
        let began = Instant::now();
        while !holds(app) {
            assert!(began.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(5));
            app.settle();
        }
    }

    /// A guest inside.
    fn visiting() -> (Server, TestApp) {
        let server = Server::start();
        let mut app = TestApp::open();
        app.click("Servers");
        app.state.servers.address.set(server.address());
        app.settle();
        app.click("Connect");
        until(&mut app, "the greeting", |app| {
            app.state.servers.stage.get_untracked() == Stage::Inside("GuestABCD".to_owned())
        });
        (server, app)
    }

    fn playing() -> (Server, TestApp) {
        let (server, mut app) = visiting();
        server.say(INFO);
        server.say(&line(&[], 1));
        until(&mut app, "the game", |app| {
            Effect::untrack(|| app.state.servers.is_playing())
        });
        (server, app)
    }

    fn moves(app: &TestApp) -> Vec<String> {
        app.board(Screen::Servers).move_log.get_untracked()
    }

    #[test]
    fn a_game_is_found_played_and_kept() {
        let (server, mut app) = visiting();
        app.scroll_to(floem::kurbo::Point::new(1090.0, 300.0), "Find a game");
        app.click("Find a game");
        server.wait_for("seek 5 3 u");
        server.say(INFO);
        server.say(&line(&[], 1));
        until(&mut app, "the game", |app| {
            Effect::untrack(|| app.state.servers.is_playing())
        });
        assert!(app.shows("Bob (1500)"));
        assert!(!app.state.servers.seeking.get_untracked());

        app.play("e2e4");
        server.wait_for("e2e4");
        server.say(&line(&["e2e4"], -1));
        server.say(&line(&["e2e4", "e7e5"], 1));
        until(&mut app, "the answer", |app| moves(app).len() == 2);
        assert_eq!(moves(&app), ["e2e4", "e7e5"]);

        server.say("{Game 7 (Ada vs. Bob) Bob resigns} 1-0");
        until(&mut app, "the end", |app| {
            !Effect::untrack(|| app.state.servers.is_playing())
        });
        app.settle();
        assert!(app.shows("You won: Bob resigns"));
        assert!(app.offers("Review game"));
        let saved = library().search(&mujrim_study::database::GameQuery::default());
        assert_eq!(saved.len(), 1);
    }

    #[test]
    fn a_move_that_the_server_refuses_is_taken_back() {
        let (server, mut app) = playing();
        app.play("a2a3");
        server.wait_for("a2a3");
        server.say("Illegal move (a2a3).");
        until(&mut app, "the refusal", |app| moves(app).is_empty());
        assert!(app.shows("Illegal move (a2a3)."));
    }

    #[test]
    fn engines_rest_and_offers_can_be_answered() {
        let (server, mut app) = playing();
        server.say("<pf> 3 w=Bob t=draw p=#");
        until(&mut app, "the offer", |app| app.shows("Bob offers a draw."));
        app.click("Accept");
        server.wait_for("accept 3");
        app.state.screen.set(Screen::Analysis);
        app.settle();
        explore::start(app.state.on(Screen::Analysis), &app.handles);
        let status = app.board(Screen::Analysis).status.get_untracked();
        assert_eq!(status, remote::ENGINES_REST);
    }

    #[test]
    fn a_game_without_a_clock_is_closed_and_opened_again() {
        let (server, mut app) = visiting();
        let untimed = |moves: &[&str], relation| {
            line(moves, relation).replace(" 5 3 39 39 290000 280000 ", " 0 0 39 39 0 0 ")
        };
        server.say(&INFO.replace("300,0", "0,0"));
        server.say(&untimed(&[], 1));
        let here = app.state.servers;
        until(&mut app, "the game", |_| {
            Effect::untrack(|| here.is_playing())
        });
        let rest = |app: &TestApp| Effect::untrack(|| remote::engines_rest(app.state));
        assert!(rest(&app));
        let side = floem::kurbo::Point::new(1090.0, 300.0);
        app.scroll_to(side, "Close for now");
        app.click("Close for now");
        assert!(!rest(&app));
        assert_eq!(
            Effect::untrack(|| activity(app.state)).as_deref(),
            Some("Your move")
        );
        app.scroll_to(side, "Open");
        app.click("Open");
        assert!(rest(&app) && here.left.with_untracked(Option::is_none));
        app.play("e2e4");
        server.wait_for("e2e4");
    }

    #[test]
    fn a_game_on_the_clock_cannot_be_closed() {
        let (_server, app) = playing();
        assert!(!app.offers("Close for now"));
        close_game(app.state.on(Screen::Servers), &app.handles);
        assert!(Effect::untrack(|| app.state.servers.is_playing()));
    }

    #[test]
    fn a_second_visit_is_heard_like_the_first() {
        let (server, mut app) = visiting();
        app.click("Leave");
        server.wait_until_left();
        let second = Server::start();
        app.state.servers.address.set(second.address());
        app.settle();
        app.click("Connect");
        until(&mut app, "the greeting", |app| {
            app.state.servers.stage.get_untracked() == Stage::Inside("GuestABCD".to_owned())
        });
        second.say("Hello");
        until(&mut app, "a line", |app| {
            let log = app.state.servers.log.get_untracked();
            log.iter().any(|(_, text)| text == "Hello")
        });
    }

    #[test]
    fn a_watched_game_is_for_looking_only() {
        let (server, mut app) = visiting();
        // Nobody asked for this one.
        server.say(&line(&["d2d4"], 0));
        server.say("Hello");
        until(&mut app, "a line", |app| {
            app.state
                .servers
                .log
                .with_untracked(|log| log.iter().any(|(_, text)| text == "Hello"))
        });
        assert!(app.state.servers.open.get_untracked().is_none());

        watch(app.state, &app.handles, 'b');
        server.wait_for("observe /b");
        server.say(&line(&["d2d4", "d7d5"], 0));
        until(&mut app, "the game", |app| {
            app.state.servers.open.get_untracked().is_some()
        });
        assert!(!app.offers("Resign"));
        app.play("c2c4");
        assert!(!server.heard().iter().any(|one| one == "c2c4"));
        app.scroll_to(floem::kurbo::Point::new(1090.0, 300.0), "Stop watching");
        app.click("Stop watching");
        server.wait_for("unobserve 7");
    }

    #[test]
    fn a_lost_connection_is_told_and_leaving_hangs_up() {
        let (server, mut app) = playing();
        drop(server);
        until(&mut app, "the loss", |app| {
            app.state.servers.stage.get_untracked() == Stage::Away
        });
        assert!(app.shows("The connection to the server is gone."));

        let (server, mut app) = visiting();
        app.click("Leave");
        server.wait_for("quit");
        server.wait_until_left();
        assert!(app.offers("Connect"));
    }

    #[test]
    fn a_password_is_forgotten_as_soon_as_it_is_sent() {
        let server = Server::start();
        let mut app = TestApp::open();
        app.click("Servers");
        let here = app.state.servers;
        here.address.set(server.address());
        here.name.set("ada".to_owned());
        here.password.set("secret".to_owned());
        app.settle();
        assert!(app.shows("your password travels in the open"));
        assert!(!app.shows("secret"));
        app.click("Connect");
        assert!(here.password.with_untracked(String::is_empty));
        until(&mut app, "the greeting", |_| {
            here.stage.get_untracked() == Stage::Inside("ada".to_owned())
        });
    }

    #[test]
    fn commands_go_to_the_server_and_its_words_come_back() {
        let (server, mut app) = visiting();
        app.click("Commands");
        app.click("List tournaments");
        server.wait_for("tell mamer listtourneys");
        server.say(":There are no tourneys right now.");
        until(&mut app, "the answer", |app| {
            app.shows("no tourneys right now")
        });
    }
}
