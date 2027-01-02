//! Chess servers such as FICS: playing and watching there, and a line for every other command.

use floem::prelude::*;
use mujrim_ics::{About, Game, Offer};

use crate::app_core::lichess::Side;
use crate::app_core::servers::{
    KINDS, Time, ending_text, game_text, host, player_text, seek_text, seeker_text,
};
use crate::app_core::settings::Screen;

use super::super::confirm::Confirm;
use super::super::servers::{self, Act, Stage, Tab};
use super::super::state::{AppHandles, AppState};
use super::super::{actions, passage, theme, widgets};
use super::page::{column, entry, rows, tabs, title};
use super::workspace;

const SEEK_ROW_PX: f64 = 48.0;
const SEEKS_PX: f64 = 290.0;
const LOG_ROW_PX: f64 = 20.0;
const LOG_PX: f64 = 380.0;
/// How many messages of a game are in sight.
const CHAT_LINES: usize = 6;

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    let tabs = tabs(
        state,
        &Tab::ALL,
        move || here.tab.get(),
        move |tab| here.tab.set(tab),
    );
    let place = Memo::new(move |_| {
        if here.tab.get() == Tab::Talk {
            Place::Talk
        } else if here.open.with(Option::is_some) {
            Place::Game
        } else if here.is_inside() {
            Place::Lobby
        } else {
            Place::Outside
        }
    });
    let page = handles.clone();
    workspace::workspace(
        state,
        handles,
        Some(tabs.into_any()),
        passage::arrives(
            state,
            move || place.get(),
            Stack::new()
                .children(move || {
                    let handles = page.clone();
                    match place.get() {
                        Place::Outside => outside(state, handles).into_any(),
                        Place::Lobby => lobby(state, handles).into_any(),
                        Place::Game => game_page(state, handles).into_any(),
                        Place::Talk => talk_page(state, handles).into_any(),
                    }
                })
                .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32)),
        )
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32)),
    )
}

/// What the page shows at the moment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Outside,
    Lobby,
    Game,
    Talk,
}

/// What went wrong, or what is to know.
fn notice(state: AppState) -> impl IntoView {
    let here = state.servers;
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

// --- Coming in -----------------------------------------------------------------------------

fn outside(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    let waits = move || here.stage.with(|stage| *stage == Stage::Connecting);
    let has_name = move || here.name.with(|name| !name.trim().is_empty());
    let (enter, go, stop) = (handles.clone(), handles.clone(), handles);
    column(vec![
        title(|| "Play on a chess server".to_owned()).into_any(),
        widgets::quiet(state, || {
            "FICS is free and has been there since 1995. Other servers that speak its language \
             work too. Without a name you come as a guest."
                .to_owned()
        })
        .into_any(),
        widgets::text_row(state, "Server", here.address).into_any(),
        widgets::labelled(
            state,
            "Name",
            widgets::text_field(here.name)
                .placeholder("Guest")
                .accessible_label("Name"),
        )
        .into_any(),
        widgets::only_when(
            widgets::labelled(
                state,
                "Password",
                widgets::password_field(state, here.password, move || {
                    servers::connect(state, &enter);
                }),
            ),
            has_name,
        )
        .into_any(),
        widgets::only_when(
            widgets::quiet(state, || {
                "These servers know no encryption: your password travels in the open. Use one \
                 that you have nowhere else. The app does not keep it."
                    .to_owned()
            }),
            has_name,
        )
        .into_any(),
        notice(state).into_any(),
        widgets::only_when(
            widgets::primary_button(state, "Connect", move || servers::connect(state, &go)),
            move || !waits(),
        )
        .into_any(),
        widgets::only_when(
            widgets::button_row(vec![
                widgets::quiet(state, || "Connecting…".to_owned()).into_any(),
                widgets::ghost_button(state, "Cancel", move || {
                    servers::disconnect(state, &stop);
                })
                .into_any(),
            ]),
            waits,
        )
        .into_any(),
    ])
}

// --- The lobby -----------------------------------------------------------------------------

fn lobby(state: AppState, handles: AppHandles) -> impl IntoView {
    column(vec![
        standing(state, handles.clone()).into_any(),
        notice(state).into_any(),
        challenges(state, handles.clone()).into_any(),
        left_game(state, handles.clone()).into_any(),
        new_game(state, handles.clone()).into_any(),
        seeks(state, handles.clone()).into_any(),
        watching(state, handles).into_any(),
    ])
}

fn standing(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    let name = move || {
        here.stage.with(|stage| match stage {
            Stage::Inside(name) => name.clone(),
            _ => String::new(),
        })
    };
    Stack::vertical()
        .children((
            title(name),
            widgets::quiet(state, move || {
                format!(
                    "On {}",
                    here.address.with(|address| host(address).to_owned())
                )
            }),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Leave", move || {
                    servers::disconnect(state, &handles);
                })
                .into_any(),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

/// Two keys that answer an offer.
fn answers(
    state: AppState,
    handles: &AppHandles,
    offer: &Offer,
    labels: [&'static str; 2],
) -> Vec<floem::AnyView> {
    let number = offer.number;
    let key = |label, yes| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || {
            servers::answer(state, &handles, number, yes);
        })
        .into_any()
    };
    vec![key(labels[0], true), key(labels[1], false)]
}

/// Those who want to play.
fn challenges(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    let all = move || {
        let mut offers = here.offers.get();
        offers.retain(|offer| offer.about == About::Game);
        offers
    };
    rows(all, move |offer| {
        entry(
            state,
            format!("{} wants to play", offer.name),
            offer.terms.clone(),
            answers(state, &handles, &offer, ["Accept", "Decline"]),
        )
        .into_any()
    })
}

/// The own game that was closed and goes on.
fn left_game(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    rows(
        move || here.left.get().into_iter().collect(),
        move |game: std::sync::Arc<Game>| {
            let handles = handles.clone();
            let opponent = match game.me {
                Some(types::Color::White) => &game.black,
                _ => &game.white,
            };
            let turn = if game.is_my_turn() {
                "Your move"
            } else {
                "Their move"
            };
            let open = widgets::ghost_button(state, "Open", move || {
                servers::return_to_game(state, &handles);
            });
            entry(
                state,
                player_text(opponent),
                turn.to_owned(),
                vec![open.into_any()],
            )
            .into_any()
        },
    )
}

fn new_game(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    let wish = here.wish;
    let pal = move || theme::palette(state.theme());
    let (ask, enter, stop) = (handles.clone(), handles.clone(), handles);
    let seeking = move || here.seeking.get();
    Stack::vertical()
        .children((
            widgets::section_label("New game", pal),
            widgets::text_field(here.rival)
                .placeholder("Against anybody, or a name")
                .accessible_label("Against")
                .on_enter(move |_| servers::seek(state, &enter)),
            widgets::picker_row(
                state,
                "Time",
                move || wish.with(|wish| wish.time),
                Time::ALL,
                move |time| wish.update(|wish| wish.time = time),
            ),
            widgets::picker_row(
                state,
                "Game",
                move || wish.with(|wish| wish.game_kind()),
                KINDS.map(|(kind, _)| kind),
                move |kind| wish.update(|wish| wish.kind = kind.to_string()),
            ),
            widgets::segments_below(
                state,
                "You play",
                move || wish.with(|wish| wish.side),
                Side::ALL,
                move |side| wish.update(|wish| wish.side = side),
            ),
            widgets::toggle_row(
                state,
                "Rated",
                move || wish.with(|wish| wish.rated),
                move |on| wish.update(|wish| wish.rated = on),
            ),
            widgets::only_when(
                widgets::primary_button(state, "Find a game", move || servers::seek(state, &ask)),
                move || !seeking(),
            ),
            widgets::only_when(
                widgets::button_row(vec![
                    widgets::quiet(state, || "Waiting for an answer…".to_owned()).into_any(),
                    widgets::ghost_button(state, "Stop looking", move || {
                        servers::stop_seeking(state, &stop);
                    })
                    .into_any(),
                ]),
                seeking,
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
}

/// Everybody who looks for a game. Pressing one begins it.
fn seeks(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    let pal = move || theme::palette(state.theme());
    let none = move || here.seeks.with(Vec::is_empty);
    Stack::vertical()
        .children((
            widgets::section_label("Who looks for a game", pal),
            widgets::only_when(
                widgets::quiet(state, || "Nobody at the moment.".to_owned()),
                none,
            ),
            widgets::only_when(
                widgets::long_list(
                    move || widgets::Rows::from(here.seeks.get()),
                    |seek| (seek.number, seek.rating),
                    SEEK_ROW_PX,
                    move |seek| {
                        let handles = handles.clone();
                        let number = seek.number;
                        Button::new()
                            .children(
                                Stack::vertical()
                                    .children((
                                        Label::new(seeker_text(&seek))
                                            .style(|s| s.font_size(14.0).text_ellipsis()),
                                        widgets::quiet(state, move || seek_text(&seek)),
                                    ))
                                    .style(|s| s.width_full().min_width(0.0).row_gap(2.0)),
                            )
                            .on_click(move |_| servers::play(state, &handles, number))
                            .style(move |s| {
                                widgets::entry(s, theme::palette(state.theme()), false)
                                    .width_full()
                                    .min_width(0.0)
                                    .height(SEEK_ROW_PX)
                                    .justify_start()
                                    .padding_horiz(8.0)
                            })
                    },
                )
                .style(move |s| {
                    let all = here.seeks.with(Vec::len) as f64 * SEEK_ROW_PX;
                    s.width_full().height(all.min(SEEKS_PX))
                }),
                move || !none(),
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn watching(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let key = |label, kind| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || servers::watch(state, &handles, kind))
            .into_any()
    };
    Stack::vertical()
        .children((
            widgets::section_label("Watch", pal),
            widgets::button_row(vec![
                key("Best blitz game", 'b'),
                key("Best long game", 's'),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

// --- The game on the board -----------------------------------------------------------------

fn game_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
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

/// What the opponent asks during a game.
fn offers(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    rows(
        move || here.offers.get(),
        move |offer| {
            let question = match offer.about {
                About::Draw => "offers a draw.",
                About::Takeback => "wants to take moves back.",
                About::Abort => "wants to call the game off.",
                About::Adjourn => "wants to go on another day.",
                About::Game => "wants to play again.",
                About::Other => "asks for something.",
            };
            entry(
                state,
                format!("{} {question}", offer.name),
                offer.terms.clone(),
                answers(state, &handles, &offer, ["Accept", "Decline"]),
            )
            .into_any()
        },
    )
}

fn game_keys(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    let key = |label, act| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || servers::act(state, &handles, act)).into_any()
    };
    let close = handles.clone();
    // Nobody waits for a game that has hardly begun.
    let fresh = move || state.board.move_log.with(|moves| moves.len() < 2);
    let out_of_time = move || {
        state.clock_now_ms.track();
        here.open.with(|game| {
            let Some((clock, me)) = game.as_ref().and_then(|game| Some((game.clock?, game.me?)))
            else {
                return false;
            };
            clock
                .left(me.opponent(), std::time::Instant::now())
                .is_zero()
        })
    };
    let out_of_time = Memo::new(move |_| here.is_playing() && out_of_time());
    widgets::only_when(
        widgets::button_row(vec![
            widgets::only_when(key("Claim the win on time", Act::Flag), move || {
                out_of_time.get()
            })
            .into_any(),
            key("Offer a draw", Act::Draw),
            widgets::only_when(key("Take back", Act::Takeback), move || !fresh()).into_any(),
            widgets::only_when(key("Call it off", Act::Abort), fresh).into_any(),
            widgets::only_when(key("Go on another day", Act::Adjourn), move || !fresh()).into_any(),
            widgets::ghost_button(state, "Resign", move || {
                state.confirm.set(Some(Confirm::ResignOn(Screen::Servers)));
            })
            .into_any(),
            widgets::only_when(
                widgets::ghost_button(state, "Close for now", move || {
                    servers::close_game(state, &close);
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
    let here = state.servers;
    let result = move || {
        here.open
            .with(|game| game.as_deref().map(ending_text))
            .unwrap_or_default()
    };
    let own = move || {
        here.open
            .with(|game| game.as_ref().is_some_and(|game| game.me.is_some()))
    };
    let over = move || {
        here.open
            .with(|game| game.as_ref().is_some_and(|game| game.is_over()))
    };
    let (review, again, close) = (handles.clone(), handles.clone(), handles);
    let leave = move |label, shown: fn(bool) -> bool| {
        let close = close.clone();
        let key = widgets::ghost_button(state, label, move || servers::close_game(state, &close));
        widgets::only_when(key, move || shown(over())).into_any()
    };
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
                            servers::act(state, &again, Act::Rematch);
                        }),
                        move || own() && here.is_inside() && !here.seeking.get(),
                    )
                    .into_any(),
                    leave("Close", |over| over),
                    leave("Stop watching", |over| !over),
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
    let here = state.servers;
    let last = move || {
        here.chat.with(|lines| {
            let first = lines.len().saturating_sub(CHAT_LINES);
            lines[first..].join("\n")
        })
    };
    let own = move || {
        here.open
            .with(|game| game.as_ref().is_some_and(|game| game.me.is_some()))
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
                    .on_enter(move |_| servers::talk(state, &handles)),
            ))
            .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
        move || own() && here.is_inside(),
    )
}

// --- Everything else -----------------------------------------------------------------------

/// What the server says, and a line for its commands.
fn talk_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.servers;
    let pal = move || theme::palette(state.theme());
    let key = |label, command: &'static str| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || {
            servers::send(state, &handles, command);
        })
        .into_any()
    };
    let keys = vec![
        key("List tournaments", "tell mamer listtourneys"),
        key("List games", "games"),
        key("Who is here", "who"),
        key("News", "news"),
        key("Help", "help"),
    ];
    let newest = move || here.log.with(|lines| lines.len().checked_sub(1));
    let log = widgets::long_list_at(
        move || widgets::Rows::from(here.log.get()),
        |(number, _): &(usize, String)| *number,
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
        newest,
    )
    .style(|s| s.width_full().height(LOG_PX));
    column(vec![
        title(|| "Everything else".to_owned()).into_any(),
        widgets::quiet(state, || {
            "Tournaments, chess news and talk go through commands. Type one, or press a button. \
             To enter a tournament: tell mamer join 5, with its number."
                .to_owned()
        })
        .into_any(),
        widgets::only_when(
            widgets::quiet(state, || "Connect on the page Play first.".to_owned()),
            move || !here.is_inside(),
        )
        .into_any(),
        widgets::only_when(widgets::button_row(keys), move || here.is_inside()).into_any(),
        log.into_any(),
        widgets::only_when(
            widgets::text_field(here.typed)
                .placeholder("Command")
                .accessible_label("Command")
                .on_enter(move |_| servers::send_typed(state, &handles)),
            move || here.is_inside(),
        )
        .into_any(),
    ])
}
