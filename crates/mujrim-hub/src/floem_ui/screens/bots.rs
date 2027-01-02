//! Bots: those that play like a person, what they know about each speed, and how to make one.

use floem::AnyView;
use floem::prelude::*;
use floem::taffy::style::FlexWrap;

use crate::app_core::likeness::{AtSpeed, Double, Picture};
use crate::app_core::logic;
use crate::app_core::palette::Tone;
use crate::app_core::players::Player;
use crate::app_core::settings::Screen;

use super::super::confirm::Confirm;
use super::super::state::{AppHandles, AppState};
use super::super::{chrome, likeness, theme, widgets};
use super::develop::{notice, page};

/// Fewer games than this say little about somebody.
const ENOUGH: usize = 200;

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let content = Stack::vertical().children((
        widgets::page_title(
            state,
            "Bots",
            "Each plays like the person it learned from, and at every speed as they do there.",
        ),
        widgets::card(state, bots(state, handles.clone())),
        widgets::card(state, whom(state, handles)),
    ));
    Stack::vertical()
        .children((
            notice(state, state.likeness.notice),
            page(state, content).style(|s| s.flex_basis(0.0).flex_grow(1.0f32).min_height(0.0)),
        ))
        .style(|s| s.size_full().min_width(0.0).min_height(0.0))
}

fn whom(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.likeness;
    let fetch = handles.clone();
    let rows = move || {
        let known = state.players.known.get();
        if known.is_empty() {
            return widgets::quiet(state, || "No games of anybody are here yet.".to_owned())
                .into_any();
        }
        let made = here.known.get();
        let rows = known.into_iter().map(|player| {
            let again = made.iter().any(|bot| bot.account.is(&player.account));
            person(state, handles.clone(), player, again).into_any()
        });
        gathered(rows.collect()).into_any()
    };
    Stack::vertical().children((
        head(
            "Make a bot",
            widgets::ghost_button(state, "Get games of somebody", move || {
                chrome::go_to(state, &fetch, Screen::Players);
            }),
        ),
        widgets::quiet(state, || {
            "Ateed reads the games of somebody and learns how they choose their moves, for each \
             speed on its own. The bot plays their openings, makes the mistakes they make and is \
             about as strong as they are. Everything stays on this computer."
                .to_owned()
        }),
        working(state),
        list(rows),
    ))
}

fn working(state: AppState) -> impl IntoView {
    let here = state.likeness;
    let text = move || {
        let name = here
            .making
            .with(|who| who.as_ref().map(|who| who.name.clone()));
        name.map_or_else(String::new, |name| {
            format!(
                "Learning from the games of {name}: {:.0} %",
                here.done.get() * 100.0
            )
        })
    };
    let view = Stack::vertical()
        .children((
            head_of(
                widgets::quiet(state, text),
                widgets::ghost_button(state, "Stop", move || likeness::stop(state)),
            ),
            widgets::progress_bar(state, || Tone::Running, move || here.done.get()),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0));
    widgets::only_when(view, move || here.making.with(Option::is_some))
}

fn person(state: AppState, handles: AppHandles, player: Player, again: bool) -> impl IntoView {
    let Player { account, games, .. } = player;
    let mut about = format!("{} · {}", account.site, logic::counted(games, "game"));
    if games < ENOUGH {
        about += " · more games make a better bot";
    }
    let name = account.name.clone();
    let action = if again { "Make it again" } else { "Make a bot" };
    row(
        name,
        move || about.clone(),
        state,
        vec![
            widgets::ghost_button_when(
                state,
                action,
                move || state.likeness.making.with(Option::is_none),
                move || likeness::make(state, &handles, account.clone()),
            )
            .into_any(),
        ],
    )
}

fn bots(state: AppState, handles: AppHandles) -> impl IntoView {
    let known = state.likeness.known;
    let event = handles.clone();
    let rows = move || {
        let known = known.get();
        if known.is_empty() {
            return widgets::quiet(state, || {
                "None yet. Make one below from the games of anybody, yourself included.".to_owned()
            })
            .into_any();
        }
        let rows = known
            .into_iter()
            .map(|double| bot(state, handles.clone(), double).into_any());
        gathered(rows.collect()).into_any()
    };
    Stack::vertical().children((
        head(
            "Your bots",
            widgets::primary_button_when(
                state,
                "Hold a tournament",
                move || known.with(|all| all.iter().filter(|bot| bot.playable).count() > 1),
                move || {
                    let mut bots = known.get_untracked();
                    bots.retain(|bot| bot.playable);
                    likeness::enter(state, &event, &bots, false);
                },
            ),
        ),
        widgets::quiet(state, || {
            "In a game or a tournament the clock decides how they play: in three minutes as in the \
             blitz games of that person, in ten as in their rapid games. They are in every list of \
             engines, and can play from a bot account on Lichess."
                .to_owned()
        }),
        list(rows),
    ))
}

fn bot(state: AppState, handles: AppHandles, double: Double) -> impl IntoView {
    let question = Confirm::DeleteBot {
        file: double.file.clone(),
        name: double.name().to_owned(),
    };
    let name = double.name().to_owned();
    let face = Memo::new({
        let name = name.clone();
        move |_| likeness::face(state, &name)
    });
    let about = double.about();
    let speeds = double.speeds.iter().map(|known| {
        let (handles, double, known) = (handles.clone(), double.clone(), *known);
        at_speed(state, handles, double, known).into_any()
    });
    let speeds: Vec<AnyView> = speeds.collect();
    let (play, choose, account, event) =
        (handles.clone(), handles.clone(), handles.clone(), handles);
    let (file, learned, opponent, entrant) = (
        double.file.clone(),
        double.clone(),
        double.clone(),
        double.clone(),
    );
    let mut buttons = Vec::new();
    if !double.playable {
        let (handles, account) = (play.clone(), double.account.clone());
        let button = widgets::ghost_button_when(
            state,
            "Make it again",
            move || state.likeness.making.with(Option::is_none),
            move || likeness::make(state, &handles, account.clone()),
        );
        buttons.push(button.into_any());
    } else if speeds.is_empty() {
        let button = widgets::ghost_button(state, "Play against it", move || {
            likeness::play(state, &play, &opponent, None);
        });
        buttons.push(button.into_any());
    }
    if double.playable {
        let button = widgets::ghost_button(state, "Enter in a tournament", move || {
            likeness::enter(state, &event, std::slice::from_ref(&entrant), true);
        });
        buttons.push(button.into_any());
    }
    let button = widgets::ghost_button(state, "Choose a picture", move || {
        likeness::choose_picture(state, &choose, file.clone());
    });
    buttons.push(button.into_any());
    if learned.picture != Picture::Account {
        let button = widgets::ghost_button(state, "Use their picture", move || {
            likeness::use_account_picture(state, &account, &learned);
        });
        buttons.push(button.into_any());
    }
    let delete = widgets::ghost_button(state, "Delete…", move || {
        state.confirm.set(Some(question.clone()));
    });
    buttons.push(delete.into_any());
    let words = Stack::vertical()
        .children((
            Label::new(name).style(|s| s.font_size(16.0).font_bold()),
            widgets::quiet(state, move || about.clone()),
            gathered(speeds),
            widgets::button_row(buttons),
        ))
        .style(|s| {
            s.flex_grow(1.0f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .row_gap(10.0)
        });
    Stack::horizontal()
        .children((widgets::avatar(move || face.get(), 56.0), words))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            s.width_full()
                .min_width(0.0)
                .column_gap(14.0)
                .items_start()
                .padding_top(16.0)
                .border_top(1.0)
                .border_color(theme::rgba(pal.border))
        })
}

/// What a bot knows about one speed, and a game against it there.
fn at_speed(state: AppState, handles: AppHandles, double: Double, known: AtSpeed) -> impl IntoView {
    let label = format!("Play {}", known.speed.label().to_lowercase());
    row(
        known.speed.label().to_owned(),
        move || known.about(),
        state,
        vec![
            widgets::ghost_button(state, label, move || {
                likeness::play(state, &handles, &double, Some(known.speed));
            })
            .style(|s| s.min_width(112.0))
            .into_any(),
        ],
    )
}

/// Rows that change with what is known.
fn list(rows: impl Fn() -> AnyView + 'static) -> impl IntoView {
    Stack::new()
        .children(rows)
        .style(|s| s.width_full().min_width(0.0))
}

fn gathered(rows: Vec<AnyView>) -> impl IntoView {
    Stack::vertical()
        .children(rows)
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
}

fn head(title: &'static str, button: impl IntoView + 'static) -> impl IntoView {
    head_of(widgets::heading(title, 20.0), button)
}

fn head_of(text: impl IntoView + 'static, button: impl IntoView + 'static) -> impl IntoView {
    Stack::horizontal().children((text, button)).style(|s| {
        s.width_full()
            .min_width(0.0)
            .justify_between()
            .items_center()
            .column_gap(12.0)
            .row_gap(8.0)
            .flex_wrap(FlexWrap::Wrap)
    })
}

fn row(
    name: String,
    about: impl Fn() -> String + 'static,
    state: AppState,
    buttons: Vec<AnyView>,
) -> impl IntoView {
    Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    Label::new(name).style(|s| s.font_size(14.0).font_bold()),
                    widgets::quiet(state, about),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(240.0)
                        .min_width(0.0)
                        .row_gap(4.0)
                }),
            widgets::button_row(buttons),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(16.0)
                .row_gap(8.0)
                .items_center()
                .flex_wrap(FlexWrap::Wrap)
        })
}
