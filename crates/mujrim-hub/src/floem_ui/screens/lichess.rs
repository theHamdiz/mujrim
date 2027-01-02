//! Lichess: playing there with an own account, and bots that play there with an engine.

use std::sync::Arc;

use floem::prelude::*;
use mujrim_lichess::{Account, Challenge, Game, GameInfo, Stopping};

use crate::app_core::engine::{self, BundledEngineChoice, PlayerConfig};
use crate::app_core::game_kind::GameKind;
use crate::app_core::lichess::{
    Against, BotPlan, MOST_BOT_GAMES, Role, Side, Timing, challenge_text, ending_text, game_text,
    listed_text, player_text, ratings_text,
};
use crate::app_core::personality::Personality;
use crate::app_core::settings::Screen;
use crate::app_core::uci_process::ExternalEngineProtocol;

use super::super::confirm::{Confirm, Named};
use super::super::lichess::{self, Act, BotStage, Tab};
use super::super::state::{AppHandles, AppState};
use super::super::{actions, passage, theme, widgets};
use super::page::{column, entry, rows, tabs, title};
use super::workspace;

const LOG_ROW_PX: f64 = 22.0;
const LOG_PX: f64 = 190.0;
/// How many messages of a game are in sight.
const CHAT_LINES: usize = 6;

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let tabs = tabs(
        state,
        &Tab::ALL,
        move || here.tab.get(),
        move |tab| here.tab.set(tab),
    );
    let opened = move || (here.tab.get(), here.open.with(Option::is_some));
    let page = handles.clone();
    workspace::workspace(
        state,
        handles,
        Some(tabs.into_any()),
        passage::arrives(
            state,
            opened,
            Stack::new()
                .children(move || match here.tab.get() {
                    Tab::Play => play_page(state, page.clone()).into_any(),
                    Tab::Bots => bots_page(state, page.clone()).into_any(),
                })
                .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32)),
        )
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32)),
    )
}

/// What went wrong, or what is to know.
fn notice(state: AppState) -> impl IntoView {
    let here = state.lichess;
    let pal = move || theme::palette(state.theme());
    widgets::only_when(
        Label::new(move || here.notice.get()).style(move |s| {
            s.width_full()
                .min_width(0.0)
                .text_wrap()
                .font_size(13.0)
                .color(theme::rgba(pal().text_primary))
        }),
        move || here.notice.with(|text| !text.is_empty()),
    )
}

fn named(account: &Account) -> Named {
    Named {
        id: account.id.clone(),
        name: account.name.clone(),
    }
}

// --- Playing -------------------------------------------------------------------------------

/// What the page shows at the moment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    SignedOut,
    Lobby,
    Game,
}

fn play_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let place = Memo::new(move |_| {
        if here.open.with(Option::is_some) {
            Place::Game
        } else if here.person().is_some() {
            Place::Lobby
        } else {
            Place::SignedOut
        }
    });
    Stack::new()
        .children(move || {
            let handles = handles.clone();
            match place.get() {
                Place::SignedOut => welcome(state, handles).into_any(),
                Place::Lobby => lobby(state, handles).into_any(),
                Place::Game => game_page(state, handles).into_any(),
            }
        })
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32))
}

fn welcome(state: AppState, handles: AppHandles) -> impl IntoView {
    column(vec![
        title(|| "Play on Lichess".to_owned()).into_any(),
        widgets::quiet(state, || {
            "Sign in with your account and play people from here. Your browser asks for the \
             password, the app never sees it."
                .to_owned()
        })
        .into_any(),
        sign_in(state, handles, Role::Person, "Sign in with Lichess").into_any(),
        notice(state).into_any(),
        widgets::quiet(state, || {
            "Lichess allows no help during a game, so there are no scores and no engine lines \
             here. Every game goes into Review when it is over."
                .to_owned()
        })
        .into_any(),
    ])
}

/// The button that opens the browser, and what can be done while it is open.
fn sign_in(state: AppState, handles: AppHandles, role: Role, label: &'static str) -> impl IntoView {
    let here = state.lichess;
    // Where there are accounts already, something else is the main thing to do.
    let first = move || here.accounts_for(role).is_empty();
    let waits = move || here.signing.with(Option::is_some);
    let begin = handles.clone();
    Stack::vertical()
        .children((
            widgets::only_when(
                widgets::primary_button(state, label, {
                    let begin = begin.clone();
                    move || lichess::sign_in(state, &begin, role)
                }),
                move || !waits() && first(),
            ),
            widgets::only_when(
                widgets::ghost_button(state, label, move || {
                    lichess::sign_in(state, &begin, role);
                }),
                move || !waits() && !first(),
            ),
            widgets::only_when(
                Stack::vertical()
                    .children((
                        widgets::quiet(state, || "Go on in your browser.".to_owned()),
                        widgets::button_row(vec![
                            widgets::ghost_button(state, "Copy the address", move || {
                                let address = here.signing.get_untracked().unwrap_or_default();
                                if floem::Clipboard::set_contents(address).is_ok() {
                                    here.notice.set("The address is copied.".to_owned());
                                }
                            })
                            .into_any(),
                            widgets::ghost_button(state, "Cancel", move || {
                                lichess::cancel_sign_in(state, &handles);
                            })
                            .into_any(),
                        ]),
                    ))
                    .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
                waits,
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).items_start())
}

fn lobby(state: AppState, handles: AppHandles) -> impl IntoView {
    column(vec![
        account_card(state, handles.clone()).into_any(),
        notice(state).into_any(),
        challenges(state, handles.clone()).into_any(),
        running_games(state, handles.clone()).into_any(),
        new_game(state, handles).into_any(),
    ])
}

fn account_card(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let people = Memo::new(move |_| {
        let people = here.accounts_for(Role::Person);
        people.iter().map(named).collect::<Vec<_>>()
    });
    let standing = move || {
        if !here.online.get() {
            return "Connecting…".to_owned();
        }
        here.profile
            .with(|profile| profile.as_ref().map(ratings_text))
            .unwrap_or_default()
    };
    let choose = handles.clone();
    let others = move || {
        let people = people.get();
        if people.len() < 2 {
            return Empty::new().into_any();
        }
        let keys = people.into_iter().map(|one| {
            let (handles, id) = (choose.clone(), one.id.clone());
            let chosen = move || here.person().is_some_and(|account| account.id == one.id);
            Button::new()
                .children(one.name.clone())
                .on_click(move |_| lichess::choose(state, &handles, &id))
                .style(move |s| widgets::tab(s, theme::palette(state.theme()), chosen()))
                .into_any()
        });
        widgets::button_row(keys.collect()).into_any()
    };
    let asks = handles.clone();
    Stack::vertical()
        .children((
            title(move || here.person().map_or_else(String::new, |person| person.name)),
            widgets::quiet(state, standing),
            Stack::new()
                .children(others)
                .style(|s| s.width_full().min_width(0.0)),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Add an account", move || {
                    lichess::sign_in(state, &asks, Role::Person);
                })
                .into_any(),
                widgets::ghost_button(state, "Sign out", move || {
                    if let Some(person) = Effect::untrack(|| here.person()) {
                        state.confirm.set(Some(Confirm::SignOut(named(&person))));
                    }
                })
                .into_any(),
            ]),
            widgets::only_when(
                widgets::button_row(vec![
                    widgets::quiet(state, || "Go on in your browser.".to_owned()).into_any(),
                    widgets::ghost_button(state, "Cancel", move || {
                        lichess::cancel_sign_in(state, &handles);
                    })
                    .into_any(),
                ]),
                move || here.signing.with(Option::is_some),
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

/// Those who want to play.
fn challenges(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let row = move |challenge: Challenge, handles: &AppHandles| {
        let name = challenge
            .challenger
            .as_ref()
            .map_or_else(|| "Somebody".to_owned(), player_text);
        // Nobody can play by rules that the app does not know.
        let known = challenge.ruleset.is_some();
        let key = |label, yes| {
            let (handles, id) = (handles.clone(), challenge.id.clone());
            widgets::ghost_button(state, label, move || {
                lichess::answer(state, &handles, &id, yes);
            })
            .into_any()
        };
        let mut keys = vec![key("Decline", false)];
        if known {
            keys.insert(0, key("Accept", true));
        }
        entry(
            state,
            format!("{name} wants to play"),
            challenge_text(&challenge),
            keys,
        )
        .into_any()
    };
    rows(move || here.challenges.get(), move |one| row(one, &handles))
}

/// The games that go on.
fn running_games(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let row = move |game: GameInfo, handles: &AppHandles| {
        let (handles, id) = (handles.clone(), game.id.clone());
        entry(
            state,
            player_text(&game.opponent),
            listed_text(&game),
            vec![
                widgets::ghost_button(state, "Open", move || {
                    lichess::open_game(state, &handles, &id);
                })
                .into_any(),
            ],
        )
        .into_any()
    };
    rows(move || here.games.get(), move |game| row(game, &handles))
}

fn new_game(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let wish = here.wish;
    let pal = move || theme::palette(state.theme());
    let against = move || wish.with(|wish| wish.against);
    let (ask, enter, stop) = (handles.clone(), handles.clone(), handles);
    let times = move || {
        let against = against();
        widgets::picker_row(
            state,
            "Time",
            move || wish.with(|wish| wish.timing),
            Timing::offered(against),
            move |timing| wish.update(|wish| wish.timing = timing),
        )
    };
    // The list of times changes only with the opponent.
    let times = {
        let kind = Memo::new(move |_| against());
        Stack::new()
            .children(move || {
                kind.track();
                Effect::untrack(times)
            })
            .style(|s| s.width_full().min_width(0.0))
    };
    let form = Stack::vertical()
        .children((
            widgets::section_label("New game", pal),
            widgets::segments_below(state, "Against", against, Against::ALL, move |one| {
                wish.update(|wish| wish.ask(one));
            }),
            widgets::only_when(
                widgets::text_field(here.name)
                    .placeholder("Name on Lichess")
                    .accessible_label("Name on Lichess")
                    .on_enter(move |_| lichess::seek(state, &enter)),
                move || against() == Against::Somebody,
            ),
            widgets::only_when(
                widgets::stepper_row(
                    state,
                    "Level",
                    "",
                    move || wish.with(|wish| wish.level),
                    move |level| wish.update(|wish| wish.level = level),
                    1,
                    8,
                ),
                move || against() == Against::Computer,
            ),
            times,
            widgets::picker_row(
                state,
                "Game",
                move || wish.with(|wish| wish.game_kind()),
                GameKind::ALL,
                move |kind| wish.update(|wish| wish.kind = kind.to_string()),
            ),
            widgets::segments_below(
                state,
                "You play",
                move || wish.with(|wish| wish.side),
                Side::ALL,
                move |side| wish.update(|wish| wish.side = side),
            ),
            widgets::only_when(
                widgets::toggle_row(
                    state,
                    "Rated",
                    move || wish.with(|wish| wish.rated),
                    move |on| wish.update(|wish| wish.rated = on),
                ),
                move || against() != Against::Computer,
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0));
    let seeking = move || here.seeking.get();
    Stack::vertical()
        .children((
            form,
            widgets::only_when(
                widgets::primary_button(state, "Find a game", move || lichess::seek(state, &ask)),
                move || !seeking(),
            ),
            widgets::only_when(
                widgets::button_row(vec![
                    widgets::quiet(state, move || match against() {
                        Against::Anyone => "Looking for somebody…".to_owned(),
                        _ => "Waiting for an answer…".to_owned(),
                    })
                    .into_any(),
                    widgets::ghost_button(state, "Stop looking", move || {
                        lichess::stop_seeking(state, &stop);
                    })
                    .into_any(),
                ]),
                seeking,
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0))
}

// --- The game on the board -----------------------------------------------------------------

fn game_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let about = move || {
        here.open
            .with(|game| game.as_deref().map(game_text))
            .unwrap_or_default()
    };
    column(vec![
        workspace::player_rows(state).into_any(),
        widgets::quiet(state, about).into_any(),
        notice(state).into_any(),
        offers(state, handles.clone()).into_any(),
        workspace::pane_title("Moves").into_any(),
        workspace::move_list(state, handles.clone()).into_any(),
        workspace::ply_nav(state, handles.clone()).into_any(),
        game_keys(state, handles.clone()).into_any(),
        after_game(state, handles.clone()).into_any(),
        chat(state, handles).into_any(),
    ])
}

/// What the opponent asks, and what can be claimed.
fn offers(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let game = move |of: fn(&Game) -> bool| {
        here.is_playing() && here.open.with(|game| game.as_deref().is_some_and(of))
    };
    let question = |text: &'static str, keys: [(&'static str, Act); 2], of: fn(&Game) -> bool| {
        let keys = keys.map(|(label, act)| {
            let handles = handles.clone();
            widgets::ghost_button(state, label, move || lichess::act(state, &handles, act))
                .into_any()
        });
        widgets::only_when(
            Stack::vertical()
                .children((
                    Label::new(text).style(|s| s.font_bold().font_size(14.0)),
                    widgets::button_row(keys.into()),
                ))
                .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
            move || game(of),
        )
    };
    Stack::vertical()
        .children((
            question(
                "Your opponent offers a draw.",
                [("Accept", Act::Draw(true)), ("Decline", Act::Draw(false))],
                Game::is_offered_draw,
            ),
            question(
                "Your opponent wants to take a move back.",
                [
                    ("Allow it", Act::Takeback(true)),
                    ("Refuse", Act::Takeback(false)),
                ],
                |game| game.takeback_offer.is_some() && game.takeback_offer != game.me,
            ),
            question(
                "Your opponent has left.",
                [
                    ("Claim the win", Act::ClaimWin),
                    ("Call it a draw", Act::ClaimDraw),
                ],
                |game| {
                    let since = game.gone.as_ref().and_then(|gone| gone.claim_at);
                    since.is_some_and(|since| since <= std::time::Instant::now())
                },
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn game_keys(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let can_abort = move || {
        here.open
            .with(|game| game.as_deref().is_some_and(Game::can_abort))
    };
    let close = handles.clone();
    let key = |label, act| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || lichess::act(state, &handles, act))
    };
    widgets::only_when(
        widgets::button_row(vec![
            widgets::only_when(key("Offer a draw", Act::Draw(true)), move || !can_abort())
                .into_any(),
            widgets::only_when(key("Take back", Act::Takeback(true)), move || !can_abort())
                .into_any(),
            widgets::only_when(key("Call it off", Act::Abort), can_abort).into_any(),
            widgets::only_when(
                widgets::ghost_button(state, "Resign", move || {
                    state.confirm.set(Some(Confirm::ResignOn(Screen::Lichess)));
                }),
                move || !can_abort(),
            )
            .into_any(),
            widgets::only_when(
                widgets::ghost_button(state, "Close for now", move || {
                    lichess::close_game(state, &close);
                }),
                move || here.can_close(),
            )
            .into_any(),
        ]),
        move || here.is_playing(),
    )
}

/// How the game ended, and what comes next.
fn after_game(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let result = move || {
        here.open.with(|game| {
            let over = game.as_deref().filter(|game| game.is_over());
            over.map(ending_text).unwrap_or_default()
        })
    };
    let own = move || here.watched.with(Option::is_none);
    let (review, again, close) = (handles.clone(), handles.clone(), handles);
    let has_moves = move || state.board.move_log.with(|moves| !moves.is_empty());
    widgets::only_when(
        Stack::vertical()
            .children((
                widgets::only_when(title(result), move || !result().is_empty()),
                widgets::button_row(vec![
                    widgets::only_when(
                        widgets::primary_button(state, "Review game", move || {
                            actions::review_this_game(state, &review);
                        }),
                        move || !result().is_empty() && has_moves(),
                    )
                    .into_any(),
                    widgets::only_when(
                        widgets::ghost_button(state, "Rematch", move || {
                            lichess::rematch(state, &again);
                        }),
                        move || own() && !here.seeking.get(),
                    )
                    .into_any(),
                    widgets::ghost_button(state, "Close", move || {
                        lichess::stop_seeking(state, &close);
                        lichess::close_game(state, &close);
                    })
                    .into_any(),
                ]),
                widgets::only_when(
                    widgets::quiet(state, || "Waiting for an answer…".to_owned()),
                    move || here.seeking.get(),
                ),
            ))
            .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
        move || !here.is_playing(),
    )
}

fn chat(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let last = move || {
        here.chat.with(|lines| {
            let first = lines.len().saturating_sub(CHAT_LINES);
            let text =
                |line: &mujrim_lichess::ChatLine| format!("{}: {}", line.username, line.text);
            lines[first..]
                .iter()
                .map(text)
                .collect::<Vec<_>>()
                .join("\n")
        })
    };
    widgets::only_when(
        Stack::vertical()
            .children((
                widgets::only_when(widgets::quiet(state, last), move || {
                    here.chat.with(|lines| !lines.is_empty())
                }),
                widgets::text_field(here.message)
                    .placeholder("Write to your opponent")
                    .accessible_label("Write to your opponent")
                    .on_enter(move |_| lichess::say(state, &handles)),
            ))
            .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
        move || here.watched.with(Option::is_none),
    )
}

// --- Bots ----------------------------------------------------------------------------------

fn bots_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let bots = Memo::new(move |_| {
        let bots = here.accounts_for(Role::Bot);
        let known = bots.iter().map(|bot| (named(bot), bot.is_bot));
        known.collect::<Vec<_>>()
    });
    let cards = {
        let handles = handles.clone();
        move || {
            let bots = bots.get();
            let cards = bots.into_iter().map(|(bot, is_bot)| {
                let card = if is_bot {
                    bot_card(state, handles.clone(), bot).into_any()
                } else {
                    no_bot_yet(state, bot).into_any()
                };
                widgets::card(state, card).into_any()
            });
            cards.collect::<Vec<_>>()
        }
    };
    column(vec![
        title(|| "Bots on Lichess".to_owned()).into_any(),
        widgets::quiet(state, || {
            "A bot account plays with an engine of your choice, against people and other bots, as \
             long as the app is open."
                .to_owned()
        })
        .into_any(),
        notice(state).into_any(),
        watched_game(state, handles.clone()).into_any(),
        Stack::vertical()
            .children(cards)
            .style(|s| s.width_full().min_width(0.0).row_gap(12.0))
            .into_any(),
        sign_in(state, handles, Role::Bot, "Add a bot account").into_any(),
        widgets::quiet(state, || {
            "Make a new account on lichess.org for it. An account that has played a game cannot \
             become a bot."
                .to_owned()
        })
        .into_any(),
    ])
}

/// The moves of the game that is watched.
fn watched_game(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lichess;
    let watches = move || here.watched.with(Option::is_some);
    let close = handles.clone();
    widgets::only_when(
        Stack::vertical()
            .children((
                workspace::player_rows(state),
                workspace::move_list(state, handles.clone()),
                workspace::ply_nav(state, handles),
                widgets::ghost_button(state, "Stop watching", move || {
                    lichess::close_game(state, &close);
                }),
            ))
            .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
        watches,
    )
}

fn no_bot_yet(state: AppState, account: Named) -> impl IntoView {
    let (title, out) = (account.name.clone(), account.clone());
    Stack::vertical()
        .children((
            heading(title),
            widgets::quiet(state, || "This is not a bot account yet.".to_owned()),
            widgets::button_row(vec![
                widgets::primary_button(state, "Make it a bot", move || {
                    state.confirm.set(Some(Confirm::BecomeBot(account.clone())));
                })
                .into_any(),
                widgets::ghost_button(state, "Sign out", move || {
                    state.confirm.set(Some(Confirm::SignOut(out.clone())));
                })
                .into_any(),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn heading(name: String) -> impl IntoView {
    Label::new(name).style(|s| {
        widgets::title_face(s)
            .font_size(17.0)
            .min_width(0.0)
            .text_ellipsis()
    })
}

fn bot_card(state: AppState, handles: AppHandles, account: Named) -> impl IntoView {
    let here = state.lichess;
    let id = Arc::<str>::from(account.id.as_str());
    let run = {
        let id = Arc::clone(&id);
        Memo::new(move |_| {
            let stage = here.bot(&id).map(|bot| (bot.stage, bot.trouble));
            stage.unwrap_or((BotStage::Stopped, None))
        })
    };
    let stage = move || run.get().0;
    let stands = move || match run.get() {
        (BotStage::Starting, _) => "Starting…".to_owned(),
        (BotStage::Running, _) => "Online".to_owned(),
        (BotStage::Ending, _) => "Ends after its games".to_owned(),
        (BotStage::Stopped, Some(why)) => why,
        (BotStage::Stopped, None) => "Not running".to_owned(),
    };
    let key = |label, show: fn(BotStage) -> bool, act: Box<dyn Fn()>, main: bool| {
        let key = if main {
            widgets::primary_button(state, label, act).into_any()
        } else {
            widgets::ghost_button(state, label, act).into_any()
        };
        widgets::only_when(key, move || show(stage())).into_any()
    };
    let (start, end) = (handles.clone(), handles.clone());
    let (begin, finish) = (Arc::clone(&id), Arc::clone(&id));
    let (stop, out) = (account.clone(), account.clone());
    let keys = widgets::button_row(vec![
        key(
            "Start",
            |stage| stage == BotStage::Stopped,
            Box::new(move || lichess::start_bot(state, &start, &begin)),
            true,
        ),
        key(
            "End after its games",
            |stage| stage == BotStage::Running,
            Box::new(move || {
                lichess::end_bot(state, &end, &finish, Stopping::AfterGames);
            }),
            false,
        ),
        key(
            "Stop now",
            |stage| matches!(stage, BotStage::Running | BotStage::Ending),
            Box::new(move || state.confirm.set(Some(Confirm::StopBot(stop.clone())))),
            false,
        ),
        key(
            "Sign out",
            |stage| stage == BotStage::Stopped,
            Box::new(move || state.confirm.set(Some(Confirm::SignOut(out.clone())))),
            false,
        ),
    ]);
    Stack::vertical()
        .children((
            heading(account.name),
            widgets::quiet(state, stands),
            keys,
            bot_games(state, handles, Arc::clone(&id)),
            widgets::only_when(bot_log(state, Arc::clone(&id)), {
                let id = Arc::clone(&id);
                move || here.bot(&id).is_some_and(|bot| !bot.log.is_empty())
            }),
            widgets::only_when(bot_settings(state, id), move || {
                stage() == BotStage::Stopped
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
}

fn bot_games(state: AppState, handles: AppHandles, id: Arc<str>) -> impl IntoView {
    let here = state.lichess;
    // A row is made anew only when a game begins or ends, and not at every move.
    let games = {
        let id = Arc::clone(&id);
        Memo::new(move |_| {
            let games = here.bot(&id).map(|bot| bot.games).unwrap_or_default();
            let row = |game: &Arc<Game>| {
                let opponent = game.opponent().map_or_else(String::new, player_text);
                (game.id.clone(), opponent, game_text(game))
            };
            games.iter().map(row).collect::<Vec<_>>()
        })
    };
    rows(
        move || games.get(),
        move |(game, opponent, about)| {
            let (handles, id) = (handles.clone(), Arc::clone(&id));
            entry(
                state,
                opponent,
                about,
                vec![
                    widgets::ghost_button(state, "Watch", move || {
                        let bot = Effect::untrack(|| here.bot(&id));
                        let games = bot.map(|bot| bot.games).unwrap_or_default();
                        if let Some(game) = games.iter().find(|one| one.id == game) {
                            lichess::watch(state, &handles, &id, game);
                        }
                    })
                    .into_any(),
                ],
            )
            .into_any()
        },
    )
}

/// What the bot has done, the latest first.
fn bot_log(state: AppState, id: Arc<str>) -> impl IntoView {
    let here = state.lichess;
    let pal = move || theme::palette(state.theme());
    let lines = move || {
        let log = here.bot(&id).map(|bot| bot.log).unwrap_or_default();
        let latest_first: Vec<_> = log.into_iter().enumerate().rev().collect();
        widgets::Rows::from(latest_first)
    };
    widgets::long_list(
        lines,
        |(number, text): &(usize, String)| (*number, text.clone()),
        LOG_ROW_PX,
        move |(_, text)| {
            Label::new(text).style(move |s| {
                s.width_full()
                    .min_width(0.0)
                    .height(LOG_ROW_PX)
                    .font_size(12.0)
                    .text_ellipsis()
                    .color(theme::rgba(pal().text_secondary))
            })
        },
    )
    .style(|s| s.width_full().height(LOG_PX))
}

fn bot_settings(state: AppState, id: Arc<str>) -> impl IntoView {
    let here = state.lichess;
    let plan = {
        let id = Arc::clone(&id);
        Memo::new(move |_| here.plan(&id))
    };
    let change = move |change: &dyn Fn(&mut BotPlan)| here.change_plan(&id, |plan| change(plan));
    let change = std::rc::Rc::new(change);
    let toggle = |label: &'static str, of: fn(&mut BotPlan) -> &mut bool| {
        let change = change.clone();
        widgets::toggle_row(
            state,
            label,
            move || *of(&mut plan.get()),
            move |on| change(&|plan| *of(plan) = on),
        )
    };
    let number = |of: fn(&mut BotPlan) -> &mut i32| {
        let change = change.clone();
        (
            move || *of(&mut plan.get()),
            move |now| change(&|plan| *of(plan) = now),
        )
    };
    let threads = number(|plan| &mut plan.threads);
    let memory = number(|plan| &mut plan.hash_mb);
    let games = number(|plan| &mut plan.at_once);
    Stack::vertical()
        .children((
            bot_engine(state, plan, {
                let change = change.clone();
                move |player: PlayerConfig| change(&|plan| plan.engine = player.encode())
            }),
            widgets::stepper_row(
                state,
                "Threads",
                "",
                threads.0,
                threads.1,
                1,
                engine::max_threads(),
            ),
            widgets::memory_row(state, "Memory", memory.0, memory.1, engine::max_hash_mb()),
            widgets::stepper_row(
                state,
                "Games at once",
                "",
                games.0,
                games.1,
                1,
                MOST_BOT_GAMES,
            ),
            toggle("Plays people", |plan| &mut plan.people),
            toggle("Plays bots", |plan| &mut plan.bots),
            toggle("Rated games", |plan| &mut plan.rated),
            toggle("Casual games", |plan| &mut plan.casual),
            toggle("Variants its engine knows", |plan| &mut plan.variants),
            toggle("Games over days", |plan| &mut plan.slow),
            toggle("Challenges other bots", |plan| &mut plan.seeks),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
}

/// The engine of a bot, and its personality if it has several.
fn bot_engine(
    state: AppState,
    plan: Memo<BotPlan>,
    choose: impl Fn(PlayerConfig) + Clone + 'static,
) -> impl IntoView {
    let player = Memo::new(move |_| plan.with(BotPlan::player));
    let engines = {
        let choose = choose.clone();
        move || {
            let installed = state.installed.get();
            let choices: Vec<_> = installed
                .engines
                .iter()
                .enumerate()
                .map(|(index, engine)| BundledEngineChoice {
                    index,
                    label: engine.name.clone(),
                })
                .collect();
            let paths: Vec<_> = installed
                .engines
                .iter()
                .map(|engine| engine.path.to_string_lossy().into_owned())
                .collect();
            let (known, all, choose) = (choices.clone(), paths.clone(), choose.clone());
            let active = move || {
                let now = player.get();
                let at = known.iter().find(|choice| {
                    matches!(&now, Some(PlayerConfig::External { path, .. })
                        if *path == all[choice.index])
                });
                at.cloned().unwrap_or_else(|| BundledEngineChoice {
                    index: usize::MAX,
                    label: "Choose an engine".to_owned(),
                })
            };
            widgets::picker(state, active, choices, move |choice| {
                if let Some(path) = paths.get(choice.index) {
                    choose(PlayerConfig::engine(
                        path.clone(),
                        ExternalEngineProtocol::Uci,
                    ));
                }
            })
        }
    };
    let manner = move || {
        let player = player.get();
        player.and_then(|player| player.personality())
    };
    Stack::vertical()
        .children((
            Stack::new()
                .children(engines)
                .style(|s| s.width_full().min_width(0.0)),
            widgets::only_when(
                widgets::picker_row(
                    state,
                    "Personality",
                    move || Manner(manner().unwrap_or_default()),
                    Personality::ALL.map(Manner),
                    move |manner| {
                        if let Some(PlayerConfig::External { path, protocol, .. }) =
                            player.get_untracked()
                        {
                            choose(PlayerConfig::External {
                                path,
                                protocol,
                                personality: manner.0,
                            });
                        }
                    },
                ),
                move || manner().is_some(),
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
}

/// A personality under its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Manner(Personality);

impl std::fmt::Display for Manner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.name())
    }
}
