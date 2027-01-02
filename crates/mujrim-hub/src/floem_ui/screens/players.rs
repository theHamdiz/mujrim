//! Opponents: whose games are here, and how to beat them.

use floem::prelude::*;
use floem::taffy::style::FlexWrap;
use mujrim_study::opening::START_FEN;
use mujrim_study::puzzles::Theme;
use mujrim_study::scouting::{Advice, Record};
use mujrim_study::weak_spots::{Example, Slip};
use updater::games::Site;

use crate::app_core::logic::{board_at_ply, counted};
use crate::app_core::palette::{GuiPalette, Tone};
use crate::app_core::players::{Account, Amount, Moment, Study, line_text, percent};

use super::super::board;
use super::super::confirm::Confirm;
use super::super::curves::{Chart, Series, line_chart};
use super::super::develop::Curve;
use super::super::players::{self, LOOKED_AT, Page};
use super::super::state::{AppHandles, AppState};
use super::super::{likeness, passage, theme, upkeep, widgets};
use super::develop::{self, figure, page};

/// How many lines, tactics and games a part shows.
const SHOWN: usize = 6;
const PICTURE_PX: f64 = 152.0;

fn palette(state: AppState) -> impl Fn() -> GuiPalette + Copy + 'static {
    move || theme::palette(state.theme())
}

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.players;
    let detail = {
        let handles = handles.clone();
        move || match here.shown.get() {
            Some(account) => about(state, handles.clone(), account).into_any(),
            None => nobody(state).into_any(),
        }
    };
    page(
        state,
        Stack::vertical().children((
            widgets::page_title(
                state,
                "Opponents",
                "Enter a name on Lichess or Chess.com, and see how to beat them.",
            ),
            Stack::horizontal()
                .children((
                    Stack::vertical()
                        .children((
                            widgets::card(state, form(state, handles.clone())),
                            widgets::card(state, list(state, handles)),
                        ))
                        .style(|s| s.width(300.0).flex_shrink(0.0f32).row_gap(16.0)),
                    Stack::new()
                        .children(detail)
                        .style(|s| s.flex_grow(3.0f32).flex_basis(480.0).min_width(0.0)),
                ))
                .style(|s| {
                    s.width_full()
                        .column_gap(16.0)
                        .row_gap(16.0)
                        .items_start()
                        .flex_wrap(FlexWrap::Wrap)
                }),
        )),
    )
}

fn column(parts: Vec<floem::AnyView>) -> Stack {
    Stack::vertical()
        .children(parts)
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0).items_start())
}

/// The field for a name. Enter fetches the games.
pub fn name_field(state: AppState, handles: AppHandles, then: impl Fn() + 'static) -> TextInput {
    widgets::text_field(state.players.name)
        .placeholder("Name of a player")
        .on_enter(move |_| {
            then();
            players::fetch_typed(state, &handles);
        })
}

/// Where they play.
pub fn site_keys(state: AppState) -> impl IntoView {
    let here = state.players;
    let pal = palette(state);
    let keys = Site::ALL.map(|site| {
        Button::new()
            .children(site.label())
            .on_click(move |_| here.site.set(site))
            .style(move |s| widgets::tab(s, pal(), here.site.get() == site))
    });
    Stack::horizontal()
        .children(keys)
        .style(|s| s.column_gap(6.0).flex_shrink(0.0f32))
}

fn form(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.players;
    let idle = move || here.fetching.with(Option::is_none);
    let fetch = handles.clone();
    column(vec![
        widgets::section_label("Get their games", palette(state)).into_any(),
        site_keys(state).into_any(),
        name_field(state, handles, || ())
            .accessible_label("Name of a player")
            .into_any(),
        widgets::picker(
            state,
            move || here.amount.get(),
            Amount::ALL,
            move |amount| here.amount.set(amount),
        )
        .style(|s| s.width_full().min_width(0.0))
        .into_any(),
        widgets::only_when(
            widgets::primary_button(state, "Get games", move || {
                players::fetch_typed(state, &fetch);
            }),
            idle,
        )
        .into_any(),
        widgets::only_when(
            Stack::horizontal()
                .children((
                    Label::new(move || {
                        let arrived = counted(here.arrived.get(), "game");
                        format!("{arrived} arrived")
                    })
                    .style(|s| s.flex_grow(1.0f32).font_size(14.0)),
                    widgets::ghost_button(state, "Stop", move || players::stop_fetch(state)),
                ))
                .style(|s| s.width_full().items_center().column_gap(12.0)),
            move || !idle(),
        )
        .into_any(),
        widgets::only_when(
            widgets::quiet(state, move || here.notice.get()),
            move || here.notice.with(|text| !text.is_empty()),
        )
        .into_any(),
    ])
}

fn list(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.players;
    let pal = palette(state);
    let rows = move || {
        let known = here.known.get();
        let own = players::own_accounts(state);
        let missing = own
            .iter()
            .filter(|own| !known.iter().any(|player| player.account.is(own)));
        let missing = missing
            .map(|account| {
                let account = account.clone();
                let handles = handles.clone();
                let name = format!("Get the games of {}", account.name);
                widgets::ghost_button(state, name, move || {
                    players::fetch(state, &handles, account.clone());
                })
                .into_any()
            })
            .collect::<Vec<_>>();
        let listed = known.into_iter().map(|player| {
            let account = player.account;
            let you = if own.iter().any(|own| own.is(&account)) {
                " · you"
            } else {
                ""
            };
            let detail = format!("{} · {}{you}", account.site, counted(player.games, "game"));
            let (handles, chosen) = (handles.clone(), account.clone());
            let name = account.name.clone();
            Button::new()
                .children(
                    Stack::vertical()
                        .children((
                            Label::new(name).style(|s| s.font_bold().text_ellipsis()),
                            Label::new(detail).style(|s| s.font_size(12.0).text_ellipsis()),
                        ))
                        .style(|s| s.width_full().min_width(0.0).row_gap(3.0)),
                )
                .on_click(move |_| players::show(state, &handles, account.clone()))
                .style(move |s| {
                    let chosen = here.shown.with(|shown| shown.as_ref() == Some(&chosen));
                    widgets::option(s, pal(), chosen)
                })
                .into_any()
        });
        let mut rows = listed.collect::<Vec<_>>();
        if rows.is_empty() {
            let text = "Nobody yet. Players stay here once their games have arrived.";
            rows.push(widgets::quiet(state, || text.to_owned()).into_any());
        }
        rows.extend(missing);
        Stack::vertical()
            .children(rows)
            .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
    };
    column(vec![
        widgets::section_label("Players", pal).into_any(),
        Stack::new()
            .children(rows)
            .style(|s| s.width_full().min_width(0.0))
            .into_any(),
    ])
}

fn nobody(state: AppState) -> impl IntoView {
    widgets::card(
        state,
        column(vec![
            widgets::heading("Prepare for somebody", 20.0).into_any(),
            widgets::quiet(state, || {
                "Their public games show which openings they get wrong, which tactics they miss, \
                 how they get mated and which trades they handle badly. Your own games work too: \
                 enter your names in Options, under You."
                    .to_owned()
            })
            .into_any(),
        ]),
    )
}

fn about(state: AppState, handles: AppHandles, account: Account) -> impl IntoView {
    let here = state.players;
    let (again, gone, watched) = (account.clone(), account.clone(), account.clone());
    let (fetch, bots, learned) = (handles.clone(), handles.clone(), account.clone());
    let has_bot = {
        let account = account.clone();
        move || {
            let known = state.likeness.known;
            known.with(|all| all.iter().any(|bot| bot.account.is(&account)))
        }
    };
    let head = Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    widgets::heading(account.name.clone(), 24.0),
                    widgets::quiet(state, move || {
                        let site = account.site.label();
                        match here.left_out.get() {
                            0 => site.to_owned(),
                            1 => format!("{site} · 1 game is not used: a variant, or no moves"),
                            out => {
                                format!("{site} · {out} games are not used: variants, or no moves")
                            }
                        }
                    }),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(160.0)
                        .min_width(0.0)
                        .row_gap(2.0)
                }),
            widgets::button_row(vec![
                widgets::ghost_button_when(
                    state,
                    "Get new games",
                    move || here.fetching.with(Option::is_none),
                    move || players::fetch(state, &fetch, again.clone()),
                )
                .into_any(),
                widgets::ghost_button(
                    state,
                    if has_bot() {
                        "Show the bot"
                    } else {
                        "Make a bot"
                    },
                    move || {
                        likeness::open_for(state, &bots, learned.clone());
                    },
                )
                .into_any(),
                widgets::ghost_button(state, "Remove…", move || {
                    state.confirm.set(Some(Confirm::ForgetPlayer(gone.clone())));
                })
                .into_any(),
            ]),
        ))
        .style(|s| {
            s.width_full()
                .items_center()
                .column_gap(12.0)
                .row_gap(8.0)
                .flex_wrap(FlexWrap::Wrap)
        });
    let speeds = handles.clone();
    let parts = move || {
        let study = here.study.get();
        if study.games.is_empty() {
            let text = if here.reading.get() {
                "Reading the games."
            } else {
                "None of the games can be used. Variants and games without moves are left out."
            };
            return widgets::quiet(state, || text.to_owned()).into_any();
        }
        figures(state, &study).into_any()
    };
    let shown = {
        let handles = handles.clone();
        move || {
            let study = here.study.get();
            if study.games.is_empty() {
                return Empty::new().into_any();
            }
            match here.page.get() {
                Page::Plan if Whose::shown(state).own => {
                    lessons(state, &handles, &study).into_any()
                }
                Page::Plan => plan(state, &study).into_any(),
                Page::Openings => openings(state, handles.clone()).into_any(),
                Page::Tactics => tactics(state, &handles, &study).into_any(),
                Page::Losses => losses(state, handles.clone()).into_any(),
                Page::Results => results(state, &handles, &study).into_any(),
            }
        }
    };
    let pal = palette(state);
    let tabs = Page::ALL.map(|page| {
        Button::new()
            .children(page.to_string())
            .on_click(move |_| here.page.set(page))
            .style(move |s| widgets::tab(s, pal(), here.page.get() == page))
    });
    Stack::vertical()
        .children((
            widgets::card(
                state,
                column(vec![
                    head.into_any(),
                    Stack::new()
                        .children(parts)
                        .style(|s| s.width_full().min_width(0.0))
                        .into_any(),
                    speed_keys(state, speeds).into_any(),
                    watch_row(state, handles.clone(), watched).into_any(),
                ]),
            ),
            Stack::horizontal().children(tabs).style(|s| {
                s.width_full()
                    .column_gap(6.0)
                    .row_gap(6.0)
                    .flex_wrap(FlexWrap::Wrap)
            }),
            passage::arrives(
                state,
                move || here.page.get(),
                Stack::new()
                    .children(shown)
                    .style(|s| s.width_full().min_width(0.0)),
            )
            .style(|s| s.width_full().min_width(0.0)),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
}

/// The own games are kept up with anyway.
fn watch_row(state: AppState, handles: AppHandles, account: Account) -> impl IntoView {
    let here = state.players;
    let own = {
        let account = account.clone();
        move || players::is_own(state, &account)
    };
    let watches = {
        let account = account.clone();
        move || {
            here.known.with(|known| {
                let mut known = known.iter();
                known.any(|player| player.watched && player.account.is(&account))
            })
        }
    };
    widgets::only_when(
        widgets::toggle_row(
            state,
            "Watch: get new games by itself",
            watches,
            move |on| {
                players::watch(state, &handles, account.clone(), on);
            },
        ),
        move || !own(),
    )
}

fn speed_keys(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.players;
    let pal = palette(state);
    let speeds = Memo::new(move |_| here.speeds());
    Stack::new()
        .children(move || {
            let speeds = speeds.get();
            if speeds.len() < 2 {
                return Empty::new().into_any();
            }
            let all = std::iter::once(None).chain(speeds.into_iter().map(Some));
            let keys = all.map(|speed| {
                let handles = handles.clone();
                Button::new()
                    .children(speed.map_or("All speeds", |speed| speed.label()))
                    .on_click(move |_| players::choose_speed(state, &handles, speed))
                    .style(move |s| widgets::tab(s, pal(), here.speed.get() == speed).height(31.0))
                    .into_any()
            });
            widgets::button_row(keys.collect()).into_any()
        })
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .apply_if(speeds.with(|speeds| speeds.len() < 2), |s| s.hide())
        })
}

fn score(record: Record) -> String {
    record.score().map_or_else(|| "–".to_owned(), percent)
}

fn record_text(record: Record) -> String {
    format!(
        "{} won, {} drawn, {} lost",
        record.wins, record.draws, record.losses
    )
}

fn figures(state: AppState, study: &Study) -> impl IntoView + use<> {
    let report = &study.report;
    let mut figures = vec![
        figure(state, "games", report.all.games().to_string()).into_any(),
        figure(state, "score", score(report.all)).into_any(),
        figure(state, "with White", score(report.white)).into_any(),
        figure(state, "with Black", score(report.black)).into_any(),
    ];
    let busiest = report.speeds.iter().max_by_key(|one| one.record.games());
    if let Some(rating) = busiest.and_then(|one| one.ratings.last()) {
        figures.push(figure(state, "rating", rating.to_string()).into_any());
    }
    develop::figures(figures)
}

/// Whose games are shown, which decides how the page speaks of them.
#[derive(Clone, Copy)]
struct Whose {
    own: bool,
}

impl Whose {
    fn shown(state: AppState) -> Self {
        let shown = state.players.shown.get();
        Self {
            own: shown.is_some_and(|account| players::is_own(state, &account)),
        }
    }

    const fn say(self, theirs: &'static str, yours: &'static str) -> &'static str {
        if self.own { yours } else { theirs }
    }
}

/// A card with a title and what stands under it.
fn part(
    state: AppState,
    title: &'static str,
    about: &'static str,
    content: Vec<floem::AnyView>,
) -> floem::AnyView {
    let mut parts = vec![widgets::section_label(title, palette(state)).into_any()];
    if !about.is_empty() {
        parts.push(widgets::quiet(state, || about.to_owned()).into_any());
    }
    parts.extend(content);
    widgets::card(state, column(parts)).into_any()
}

fn cards(parts: Vec<floem::AnyView>) -> impl IntoView {
    Stack::vertical()
        .children(parts)
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
}

fn strong(text: impl Into<String>) -> impl IntoView {
    Label::new(text.into()).style(|s| {
        s.width_full()
            .min_width(0.0)
            .font_size(15.0)
            .font_bold()
            .text_wrap()
    })
}

/// What is known about one thing, and the steps from there.
fn entry(
    state: AppState,
    title: String,
    lines: Vec<String>,
    buttons: Vec<floem::AnyView>,
) -> impl IntoView {
    let mut parts = vec![strong(title).into_any()];
    let lines = lines.into_iter().filter(|line| !line.is_empty());
    parts.extend(lines.map(|line| widgets::quiet(state, move || line.clone()).into_any()));
    if !buttons.is_empty() {
        parts.push(
            widgets::button_row(buttons)
                .style(|s| s.padding_top(6.0))
                .into_any(),
        );
    }
    Stack::vertical().children(parts).style(|s| {
        s.flex_grow(1.0f32)
            .flex_basis(220.0)
            .min_width(0.0)
            .row_gap(4.0)
    })
}

/// An entry beside a small board, with a line above it.
fn pictured(
    state: AppState,
    picture: impl IntoView + 'static,
    words: impl IntoView + 'static,
) -> floem::AnyView {
    let pal = palette(state);
    Stack::horizontal()
        .children((
            picture.style(|s| {
                s.size(PICTURE_PX, PICTURE_PX)
                    .flex_shrink(0.0f32)
                    .border_radius(theme::RADIUS_ROW)
            }),
            words,
        ))
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(16.0)
                .row_gap(10.0)
                .items_start()
                .flex_wrap(FlexWrap::Wrap)
                .padding_top(14.0)
                .border_top(1.0)
                .border_color(theme::rgba(pal().line()))
        })
        .into_any()
}

fn plan(state: AppState, study: &Study) -> impl IntoView + use<> {
    let steps = study.plan();
    let steps = steps
        .into_iter()
        .map(|step| (step.todo, step.why, Vec::new()))
        .collect();
    numbered(state, study, Whose { own: false }, steps)
}

/// What to work on, with the exercise for it.
fn lessons(state: AppState, handles: &AppHandles, study: &Study) -> impl IntoView + use<> {
    let lessons = study.lessons();
    let steps = lessons
        .into_iter()
        .map(|lesson| {
            let button = upkeep::exercise(state, handles, &lesson).map(IntoView::into_any);
            (lesson.todo, lesson.why, button.into_iter().collect())
        })
        .collect();
    numbered(state, study, Whose { own: true }, steps)
}

/// Steps with what they rest on, and below them what stands out in the games.
fn numbered(
    state: AppState,
    study: &Study,
    whose: Whose,
    steps: Vec<(String, String, Vec<floem::AnyView>)>,
) -> impl IntoView + use<> {
    let pal = palette(state);
    let mut content = Vec::new();
    for (number, (todo, why, buttons)) in steps.into_iter().enumerate() {
        let number = Label::new(format!("{}", number + 1)).style(move |s| {
            let pal = pal();
            s.size(30.0, 30.0)
                .flex_shrink(0.0f32)
                .items_center()
                .justify_center()
                .border_radius(9.0)
                .font_size(15.0)
                .font_bold()
                .color(theme::rgba(pal.text_primary))
                .background(theme::rgba(pal.well))
        });
        content.push(
            Stack::horizontal()
                .children((number, entry(state, todo, vec![why], buttons)))
                .style(|s| s.width_full().min_width(0.0).column_gap(14.0).items_start())
                .into_any(),
        );
    }
    if content.is_empty() {
        let text = "Too few games to say. Get more of them, or look at all speeds.";
        content.push(widgets::quiet(state, || text.to_owned()).into_any());
    }
    let findings = study.report.findings.iter().map(|one| {
        let good = one.good;
        let text = one.text.clone();
        Stack::horizontal()
            .children((
                Empty::new().style(move |s| {
                    // What they do well is bad news for who plays them.
                    let tone = if good == whose.own {
                        Tone::Done
                    } else {
                        Tone::Failed
                    };
                    s.size(8.0, 8.0)
                        .margin_top(6.0)
                        .flex_shrink(0.0f32)
                        .border_radius(4.0)
                        .background(theme::rgba(pal().tone(tone)))
                }),
                widgets::wrapping_label(move || text.clone(), pal)
                    .style(|s| s.flex_grow(1.0f32).flex_basis(0.0).font_size(14.0)),
            ))
            .style(|s| s.width_full().min_width(0.0).column_gap(10.0).items_start())
            .into_any()
    });
    let findings = findings.collect::<Vec<_>>();
    let mut parts = vec![part(
        state,
        whose.say("How to beat them", "What to work on"),
        "",
        content,
    )];
    if !findings.is_empty() {
        let about = whose.say(
            "Green helps you, red is what they do well.",
            "Green goes well, red costs you points.",
        );
        parts.push(part(state, "What stands out", about, findings));
    }
    cards(parts)
}

fn openings(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.players;
    let side = widgets::segments_row(
        state,
        "You play",
        move || {
            if here.with_white.get() {
                "White"
            } else {
                "Black"
            }
        },
        ["White", "Black"],
        move |side| here.with_white.set(side == "White"),
    );
    let content = move || {
        let study = here.study.get();
        let white = here.with_white.get();
        let whose = Whose::shown(state);
        // The first lists are for those who have White against the player.
        let place = usize::from(white == whose.own);
        // Against oneself a line counts only where the other side really did better.
        let worth = |line: &&Advice| !whose.own || line.record.score() > Some(0.5);
        let lines = study.lines[place].iter().filter(worth).take(SHOWN);
        let mut lines = lines
            .map(|line| advised(state, &handles, line, white, whose))
            .collect::<Vec<_>>();
        if lines.is_empty() {
            let text = whose.say(
                "No opening has given them trouble often enough.",
                "No opening has given you trouble often enough.",
            );
            lines.push(widgets::quiet(state, || text.to_owned()).into_any());
        }
        let slips = study.slips[place].iter().take(SHOWN);
        let mut slips = slips
            .map(|slip| weak_move(state, &handles, slip, white, whose))
            .collect::<Vec<_>>();
        if slips.is_empty() {
            let text = whose.say(
                "They make no weak opening move again and again.",
                "You make no weak opening move again and again.",
            );
            slips.push(widgets::quiet(state, || text.to_owned()).into_any());
        }
        cards(vec![
            part(
                state,
                whose.say("Openings to play", "Where you are easy to beat"),
                whose.say(
                    "They do worst against these, and will probably let you play them.",
                    "You do worst here. Learn what to play before somebody finds out.",
                ),
                lines,
            ),
            part(
                state,
                whose.say("Weak moves they repeat", "Weak moves you repeat"),
                whose.say(
                    "Get these positions, and play the answer that does best on Lichess.",
                    "Others score better with another move.",
                ),
                slips,
            ),
        ])
    };
    Stack::vertical()
        .children((
            widgets::card(state, side),
            Stack::new()
                .children(content)
                .style(|s| s.width_full().min_width(0.0)),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
}

/// The steps from a line: see it, learn it, keep it.
fn line_buttons(
    state: AppState,
    handles: &AppHandles,
    name: Option<&'static str>,
    moves: &[String],
    white: bool,
    whose: Whose,
) -> Vec<floem::AnyView> {
    let (show, practise, save) = (handles.clone(), handles.clone(), handles.clone());
    let (shown, practised, saved) = (moves.to_vec(), moves.to_vec(), moves.to_vec());
    let show = widgets::ghost_button(state, "Show", move || {
        players::show_line(state, &show, &shown, white);
    })
    .into_any();
    if whose.own {
        // Nobody should learn by heart what goes badly.
        return vec![show];
    }
    vec![
        show,
        widgets::ghost_button(state, "Practise", move || {
            players::practise_line(state, &practise, &practised, white);
        })
        .into_any(),
        widgets::ghost_button(state, "Add to my lines", move || {
            players::save_line(state, &save, name, saved.clone(), white);
        })
        .into_any(),
    ]
}

/// The board after some moves of a game from the normal start.
fn picture_after(
    state: AppState,
    handles: &AppHandles,
    moves: &[String],
    ply: usize,
    white: bool,
) -> impl IntoView + use<> {
    let position = board_at_ply(START_FEN, moves, ply).ok();
    let last = ply.checked_sub(1).and_then(|last| moves.get(last)).cloned();
    board::picture(state, handles.clone(), position, last, white)
}

fn advised(
    state: AppState,
    handles: &AppHandles,
    line: &Advice,
    white: bool,
    whose: Whose,
) -> floem::AnyView {
    let result = if whose.own {
        format!(
            "The other side scores {}: {}.",
            score(line.record),
            record_text(line.record)
        )
    } else {
        format!(
            "You can expect {}. So far: {}, for the other side.",
            score(line.record),
            record_text(line.record),
        )
    };
    let they = whose.say("They", "You");
    let likely = format!("{they} go into it {} of the time.", percent(line.likely));
    pictured(
        state,
        picture_after(state, handles, &line.moves, line.moves.len(), white),
        entry(
            state,
            line.name.unwrap_or("A line without a name").to_owned(),
            vec![line_text(&line.moves), result, likely],
            line_buttons(state, handles, line.name, &line.moves, white, whose),
        ),
    )
}

fn weak_move(
    state: AppState,
    handles: &AppHandles,
    slip: &Slip,
    white: bool,
    whose: Whose,
) -> floem::AnyView {
    let they = whose.say("They", "You");
    // The answer belongs to the line that is learnt.
    let mut moves = slip.moves.clone();
    moves.extend(slip.reply.clone());
    let often = format!(
        "{they} play it {} of {} times. It scores {} on Lichess, the best move {}.",
        slip.times,
        slip.of,
        percent(slip.scores),
        percent(slip.best),
    );
    let answer = match slip.reply {
        Some(_) if whose.own => format!("What punishes it: {}", last_move(&moves)),
        Some(_) => format!("Answer: {}", last_move(&moves)),
        None => String::new(),
    };
    pictured(
        state,
        picture_after(state, handles, &slip.moves, slip.moves.len(), white),
        entry(
            state,
            line_text(&slip.moves),
            vec![slip.name.unwrap_or_default().to_owned(), often, answer],
            line_buttons(state, handles, slip.name, &moves, white, whose),
        ),
    )
}

/// The last move of a line with its number, as in "4... Nf6".
fn last_move(moves: &[String]) -> String {
    let named = crate::app_core::logic::san_annotated_moves(START_FEN, moves, &[]);
    let Some(last) = named.last() else {
        return String::new();
    };
    let dots = if named.len() % 2 == 0 { "..." } else { "." };
    format!("{}{dots} {last}", named.len().div_ceil(2))
}

fn practise_button(
    state: AppState,
    handles: &AppHandles,
    theme: Option<Theme>,
) -> Option<floem::AnyView> {
    let handles = handles.clone();
    theme.map(|theme| {
        widgets::ghost_button(state, "Practise this", move || {
            players::practise_theme(state, &handles, theme);
        })
        .into_any()
    })
}

/// Something that cost them several games, with the newest of them.
fn costly(
    state: AppState,
    handles: &AppHandles,
    study: &Study,
    title: String,
    plan: &'static str,
    examples: &[Example],
    theme: Option<Theme>,
) -> Option<floem::AnyView> {
    const GAMES: usize = 3;
    let newest = examples.first()?;
    let game = study.games.get(newest.game)?;
    let mut buttons = Vec::new();
    for (number, example) in examples.iter().take(GAMES).enumerate() {
        let (handles, example) = (handles.clone(), *example);
        let name = format!("Game {}", number + 1);
        buttons.push(
            widgets::ghost_button(state, name, move || {
                players::show_game(state, &handles, example.game, example.ply);
            })
            .into_any(),
        );
    }
    buttons.extend(practise_button(state, handles, theme));
    Some(pictured(
        state,
        picture_after(
            state,
            handles,
            &game.moves.to_vec(),
            newest.ply,
            !game.white,
        ),
        entry(state, title, vec![plan.to_owned()], buttons),
    ))
}

fn tactics(state: AppState, handles: &AppHandles, study: &Study) -> impl IntoView + use<> {
    let spots = &study.spots;
    let whose = Whose::shown(state);
    let or_none = |mut rows: Vec<floem::AnyView>, text: &'static str| {
        if rows.is_empty() {
            rows.push(widgets::quiet(state, || text.to_owned()).into_any());
        }
        rows
    };
    let motifs = spots.motifs.iter().take(SHOWN).filter_map(|one| {
        let title = format!(
            "{} · {}",
            one.what.label(),
            counted(one.examples.len(), "game")
        );
        let plan = whose.say(one.what.plan(), one.what.lesson());
        let theme = one.what.theme();
        costly(state, handles, study, title, plan, &one.examples, theme)
    });
    let mates = spots.mates.iter().take(SHOWN).filter_map(|one| {
        let title = format!(
            "{} · {}",
            one.what.label(),
            counted(one.examples.len(), "game")
        );
        let plan = whose.say(one.what.plan(), one.what.lesson());
        let theme = one.what.theme();
        costly(state, handles, study, title, plan, &one.examples, theme)
    });
    let trades = spots.trades.iter().map(|one| {
        let compared = format!(
            "{} score {} in {} with it, and {} in {} without.",
            whose.say("They", "You"),
            score(one.with),
            counted(one.with.games() as usize, "game"),
            score(one.without),
            counted(one.without.games() as usize, "game"),
        );
        let practise = practise_button(state, handles, one.trade.theme());
        entry(
            state,
            match whose.own {
                true if one.they_suffer() => one.trade.lesson(),
                true => "This suits you.",
                false => one.trade.plan(one.they_suffer()),
            }
            .to_owned(),
            vec![one.trade.label().to_owned(), compared],
            practise.into_iter().collect(),
        )
        .into_any()
    });
    let mut mates = mates.collect::<Vec<_>>();
    if spots.mated_uncastled > 0 {
        let games = counted(spots.mated_uncastled, "game");
        let they = whose.say("They", "You");
        let text = format!("{they} were mated in {games} before castling.");
        mates.insert(0, widgets::quiet(state, move || text.clone()).into_any());
    }
    cards(vec![
        part(
            state,
            whose.say("Tactics they fall for", "Tactics you fall for"),
            whose.say(
                "What cost them material in games they lost.",
                "What cost you material in games you lost.",
            ),
            or_none(
                motifs.collect(),
                "No tactic decided more than a few of the games.",
            ),
        ),
        part(
            state,
            whose.say("How they get mated", "How you get mated"),
            "",
            or_none(mates, "None of these games ended in mate."),
        ),
        part(
            state,
            "Trades and endings",
            "Where the results change the most.",
            or_none(
                trades.collect(),
                "The results are much the same after every trade.",
            ),
        ),
    ])
}

fn losses(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.players;
    let idle = move || here.looked_at.with(Option::is_none);
    let (look, keep) = (handles.clone(), handles.clone());
    let lost = move || here.study.with(|study| study.report.all.losses as usize);
    let wanted = move || lost().min(LOOKED_AT);
    let bar = widgets::progress_bar(
        state,
        || Tone::Running,
        move || here.looked_at.get().unwrap_or(0) as f32 / wanted().max(1) as f32,
    );
    let moments = move || {
        let study = here.study.get();
        let found = here.moments.get();
        let rows = found
            .iter()
            .filter_map(|one| moment(state, &handles, &study, one));
        Stack::vertical()
            .children(rows.collect::<Vec<_>>())
            .style(|s| s.width_full().min_width(0.0).row_gap(14.0))
    };
    widgets::card(
        state,
        column(vec![
            widgets::section_label("The moves that lost", palette(state)).into_any(),
            widgets::quiet(state, move || {
                format!(
                    "The engine of Analysis looks for the decisive mistake in the newest {}.",
                    counted(wanted(), "lost game")
                )
            })
            .into_any(),
            widgets::button_row(vec![
                widgets::only_when(
                    widgets::primary_button(state, "Look at the losses", move || {
                        players::look_at_losses(state, &look);
                    }),
                    idle,
                )
                .into_any(),
                widgets::only_when(
                    widgets::ghost_button(state, "Stop", move || players::stop_engine(state)),
                    move || !idle(),
                )
                .into_any(),
                widgets::only_when(
                    widgets::ghost_button(state, "Turn them into puzzles", move || {
                        players::keep_moments(state, &keep);
                    }),
                    move || idle() && here.moments.with(|found| !found.is_empty()),
                )
                .into_any(),
            ])
            .into_any(),
            widgets::only_when(bar, move || !idle()).into_any(),
            Stack::new()
                .children(moments)
                .style(|s| s.width_full().min_width(0.0))
                .into_any(),
        ]),
    )
}

fn moment(
    state: AppState,
    handles: &AppHandles,
    study: &Study,
    moment: &Moment,
) -> Option<floem::AnyView> {
    let game = study.games.get(moment.game)?;
    let (index, ply) = (moment.game, moment.ply + 1);
    let show = handles.clone();
    let cost = format!(
        "It gave away {} of the winning chances.",
        percent(moment.cost)
    );
    let wins = match moment.motif {
        Some(motif) => format!("{}: {}", motif.label(), moment.answer_text),
        None => format!("Best answer: {}", moment.answer_text),
    };
    let better = if moment.better.is_empty() {
        String::new()
    } else {
        format!("Better was {}.", moment.better)
    };
    let button = widgets::ghost_button(state, "Show", move || {
        players::show_game(state, &show, index, ply);
    });
    Some(pictured(
        state,
        picture_after(state, handles, &game.moves.to_vec(), ply, !game.white),
        entry(
            state,
            moment.mistake.clone(),
            vec![cost, better, wins, game.date.replace('.', "-")],
            vec![button.into_any()],
        ),
    ))
}

fn results(state: AppState, handles: &AppHandles, study: &Study) -> impl IntoView + use<> {
    let report = &study.report;
    let mut parts = Vec::new();
    let series = report
        .speeds
        .iter()
        .filter(|one| one.ratings.len() > 1)
        .map(|one| {
            let last = (one.ratings.len() - 1) as f64;
            let points = one.ratings.iter().enumerate();
            Series {
                name: one.speed.label().to_owned(),
                points: points
                    .map(|(at, &rating)| (at as f64 / last * 100.0, f64::from(rating)))
                    .collect(),
            }
        })
        .collect::<Vec<_>>();
    if !series.is_empty() {
        let chart = line_chart(
            state,
            move || Chart {
                series: series.clone(),
                end: 100.0,
                unit: None,
                curve: Curve::Rating,
                log: false,
            },
            200.0,
        );
        parts.push(part(state, "Rating", "", vec![chart.into_any()]));
    }
    let rows = report.openings.iter().take(20).map(|one| {
        let (handles, moves, white) = (handles.clone(), one.moves.clone(), !one.white);
        let detail = format!(
            "As {} · {} · {}",
            if one.white { "White" } else { "Black" },
            score(one.record),
            record_text(one.record),
        );
        let pal = palette(state);
        Button::new()
            .children(
                Stack::vertical()
                    .children((
                        Label::new(one.name).style(|s| s.font_bold().text_ellipsis()),
                        Label::new(detail).style(|s| s.font_size(12.0).text_ellipsis()),
                    ))
                    .style(|s| s.width_full().min_width(0.0).row_gap(3.0)),
            )
            .on_click(move |_| players::show_line(state, &handles, &moves, white))
            .style(move |s| widgets::list_row(s, pal(), 54.0))
            .into_any()
    });
    let rows = Stack::vertical()
        .children(rows.collect::<Vec<_>>())
        .style(|s| s.width_full().min_width(0.0));
    parts.push(part(
        state,
        Whose::shown(state).say("Their openings", "Your openings"),
        "Press one to see it on the board.",
        vec![rows.into_any()],
    ));
    cards(parts)
}
