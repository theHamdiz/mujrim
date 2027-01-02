//! The first page of the app. It asks where the person plays and says what their games teach.

use floem::prelude::*;

use crate::app_core::logic::grouped;
use crate::app_core::palette::Tone;
use crate::app_core::players::{Account, Amount};
use crate::app_core::upkeep::{Every, Learned, LooksAt, Progress};

use super::super::state::{AppHandles, AppState};
use super::super::{actions, modals, players, theme, upkeep, widgets};

const WIDTH_PX: f64 = 620.0;
/// More than this is no help.
const LESSONS: usize = 3;

pub fn dialog(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.upkeep;
    let asked = RwSignal::new(false);
    let busy = move || here.doing.with(Option::is_some);
    let named = Memo::new(move |_| players::own_accounts(state));
    let form = Stack::vertical()
        .children((
            modals::account_rows(state),
            amount_row(state),
            looks_at_row(state),
            keep_up_row(state),
            widgets::quiet(state, || {
                "Only usernames, never passwords. Your games, puzzles and studies stay on this \
                 computer. All of this is in Options, under You."
                    .to_owned()
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0));
    let taught = handles.clone();
    let look = move || {
        asked.set(true);
        state.persist_settings();
        upkeep::look_at_own(state, &handles);
    };
    let (again, close) = (look.clone(), move || upkeep::close_welcome(state));
    let results = { move || results(state, &taught, &named.get()) };
    let done = move || asked.get() && !busy();
    // The engines may take long, and what the games say without them is known before.
    let read = move || {
        let looks = |doing: &Progress| doing.looked.is_some();
        asked.get() && here.doing.with(|doing| doing.as_ref().is_none_or(looks))
    };
    let content = Stack::vertical()
        .children((
            widgets::heading("Welcome to Mujrim", 26.0),
            widgets::wrapping_label(
                move || {
                    if asked.get() && !read() {
                        "First all of your games arrive, as fast as the sites send them."
                    } else if busy() {
                        "This is what your games say. Engines now look for the moves that lost. \
                         That goes on beside everything else, and after the next start too."
                    } else if asked.get() {
                        "From now on this is on the front page, and follows what you play."
                    } else {
                        "Where do you play? Mujrim reads your public games, finds what costs you \
                         points, and picks the puzzles and lines that help."
                    }
                    .to_owned()
                },
                move || theme::palette(state.theme()),
            ),
            widgets::only_when(form, move || !asked.get()),
            widgets::only_when(working(state), busy),
            widgets::only_when(
                Stack::new()
                    .children(results)
                    .style(|s| s.width_full().min_width(0.0)),
                read,
            ),
            widgets::only_when(
                widgets::quiet(state, move || here.notice.get()),
                move || done() && here.notice.with(|text| !text.is_empty()),
            ),
            widgets::button_row(vec![
                widgets::only_when(
                    widgets::primary_button_when(
                        state,
                        "Look at my games",
                        move || named.with(|named| !named.is_empty()),
                        look,
                    ),
                    move || !asked.get(),
                )
                .into_any(),
                widgets::only_when(widgets::ghost_button(state, "Not now", close), move || {
                    !asked.get()
                })
                .into_any(),
                widgets::only_when(widgets::primary_button(state, "Start", close), read).into_any(),
                widgets::only_when(
                    widgets::ghost_button(state, "Try again", again),
                    move || done() && here.notice.with(|text| !text.is_empty()),
                )
                .into_any(),
                widgets::only_when(
                    widgets::ghost_button(state, "Go on without waiting", close),
                    move || busy() && !read(),
                )
                .into_any(),
            ])
            .into_any(),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0));
    widgets::overlay_frame(state, here.welcome, close, content, WIDTH_PX)
}

/// How often new games are looked for.
pub fn keep_up_row(state: AppState) -> impl IntoView {
    widgets::picker_row(
        state,
        "Look for new games",
        move || state.settings.with(|settings| settings.upkeep.every),
        Every::ALL,
        move |every| {
            actions::update_settings(state, |settings| settings.upkeep.every = every);
        },
    )
}

/// How many of the own games are wanted from each site.
pub fn amount_row(state: AppState) -> impl IntoView {
    widgets::picker_row(
        state,
        "Your games from each site",
        move || state.settings.with(|settings| settings.upkeep.amount),
        Amount::ALL,
        move |amount| {
            actions::update_settings(state, |settings| settings.upkeep.amount = amount);
        },
    )
}

pub fn looks_at_row(state: AppState) -> impl IntoView {
    widgets::picker_row(
        state,
        "Engines look at",
        move || state.settings.with(|settings| settings.upkeep.looks_at),
        LooksAt::ALL,
        move |games| {
            actions::update_settings(state, |settings| settings.upkeep.looks_at = games);
        },
    )
}

/// What goes on: how far each account is, then how far the engines are, and a way to end it.
pub fn working(state: AppState) -> impl IntoView {
    let doing = state.upkeep.doing;
    let accounts = Memo::new(move |_| {
        let named = |doing: &Progress| {
            let accounts = doing.accounts.iter();
            accounts.map(|(account, _)| account.clone()).collect()
        };
        doing.with(|doing| doing.as_ref().map_or_else(Vec::new, named))
    });
    let arrivals = Stack::vertical()
        .children(move || {
            let accounts = accounts.get().into_iter().enumerate();
            let rows = accounts.map(|(place, account)| arrival(state, place, &account).into_any());
            rows.collect::<Vec<_>>()
        })
        .style(|s| s.width_full().min_width(0.0).row_gap(6.0));
    let looked = move || doing.with(|doing| doing.as_ref().and_then(|doing| doing.looked));
    let looks = Stack::vertical()
        .children((
            widgets::quiet(state, move || {
                let (done, of) = looked().unwrap_or_default();
                let left = doing.with(|doing| doing.as_ref()?.left.clone());
                let left = left.map_or_else(String::new, |left| format!(", {left}"));
                let (done, of) = (grouped(done as u64), grouped(of as u64));
                format!("Engines have looked at {done} of {of} games{left}")
            }),
            widgets::progress_bar(
                state,
                || Tone::Running,
                move || {
                    let (done, of) = looked().unwrap_or_default();
                    done as f32 / of.max(1) as f32
                },
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(6.0));
    Stack::vertical()
        .children((
            arrivals,
            widgets::only_when(looks, move || looked().is_some_and(|(_, of)| of > 0)),
            widgets::ghost_button(state, "Stop", move || upkeep::stop(state)),
        ))
        .style(|s| s.width_full().min_width(0.0).items_start().row_gap(12.0))
}

/// "Lichess · ada" and how far its games are.
fn arrival(state: AppState, place: usize, account: &Account) -> impl IntoView + use<> {
    let name = format!("{} · {}", account.site, account.name);
    let text = move || {
        state.upkeep.doing.with(|doing| {
            let arrival = doing.as_ref().and_then(|doing| doing.accounts.get(place));
            arrival.map_or_else(String::new, |(_, arrival)| arrival.to_string())
        })
    };
    Stack::horizontal()
        .children((
            Label::new(name).style(|s| {
                s.flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .font_size(14.0)
                    .text_ellipsis()
            }),
            Label::new(text).style(move |s| {
                let pal = theme::palette(state.theme());
                s.flex_shrink(0.0f32)
                    .font_size(13.0)
                    .color(theme::rgba(pal.text_secondary))
            }),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .items_center()
                .column_gap(12.0)
        })
}

fn results(state: AppState, handles: &AppHandles, own: &[Account]) -> impl IntoView + use<> {
    let learned = state.upkeep.learned.get();
    let of = |account: &Account| learned.iter().find(|one| one.account.is(account));
    let parts = own.iter().filter_map(of);
    let parts = parts.map(|one| lessons(state, handles, one, LESSONS).into_any());
    Stack::vertical()
        .children(parts.collect::<Vec<_>>())
        .style(|s| s.width_full().min_width(0.0).row_gap(18.0))
}

/// What the games of one account teach, each with its exercise.
pub fn lessons(
    state: AppState,
    handles: &AppHandles,
    learned: &Learned,
    most: usize,
) -> impl IntoView + use<> {
    let news = upkeep::news_text(learned);
    let mut rows = vec![
        Stack::vertical()
            .children((
                Label::new(learned.account.name.clone()).style(|s| s.font_size(15.0).font_bold()),
                widgets::quiet(state, move || news.clone()),
            ))
            .style(|s| s.row_gap(2.0))
            .into_any(),
    ];
    if learned.lessons.is_empty() {
        let text = "Too few games to say what to work on. It looks again as you play.";
        rows.push(widgets::quiet(state, || text.to_owned()).into_any());
    }
    for lesson in learned.lessons.iter().take(most) {
        let why = lesson.why.clone();
        let words = Stack::vertical()
            .children((
                widgets::wrapping_label(
                    {
                        let todo = lesson.todo.clone();
                        move || todo.clone()
                    },
                    move || theme::palette(state.theme()),
                )
                .style(|s| s.font_size(14.0)),
                widgets::quiet(state, move || why.clone()),
            ))
            .style(|s| {
                s.flex_grow(1.0f32)
                    .flex_basis(240.0)
                    .min_width(0.0)
                    .row_gap(2.0)
            });
        let mut row = vec![words.into_any()];
        row.extend(upkeep::exercise(state, handles, lesson).map(IntoView::into_any));
        rows.push(
            Stack::horizontal()
                .children(row)
                .style(move |s| {
                    let pal = theme::palette(state.theme());
                    s.width_full()
                        .min_width(0.0)
                        .padding_horiz(14.0)
                        .padding_vert(10.0)
                        .column_gap(12.0)
                        .row_gap(8.0)
                        .items_center()
                        .flex_wrap(floem::taffy::style::FlexWrap::Wrap)
                        .border_radius(theme::RADIUS_ROW)
                        .background(theme::rgba(pal.well))
                })
                .into_any(),
        );
    }
    Stack::vertical()
        .children(rows)
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}
