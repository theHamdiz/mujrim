//! The openings: courses, gambits and every other one by name, and one of them at a time.

use floem::prelude::*;
use mujrim_study::gambit::{self, Gambit};
use mujrim_study::lessons::Lesson;
use mujrim_study::names;
use mujrim_study::opening::PrepSide;

use crate::app_core::openings::{self as known, Offered, Shown};
use crate::app_core::{layout, logic};

use super::super::super::actions;
use super::super::super::openings;
use super::super::super::state::{AppHandles, AppState};
use super::super::super::theme;
use super::super::super::widgets::{self, Rows, only_when};
use super::super::workspace;
use super::courses;

const ROW_PX: f64 = 56.0;

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::new()
        .children(move || match state.openings.open.get() {
            Some(lesson) => match mujrim_study::courses::find_line(&lesson.id) {
                Some((course, line)) => {
                    courses::line(state, handles.clone(), course, line).into_any()
                }
                None => opening(state, handles.clone(), lesson).into_any(),
            },
            None => match state.courses.open.get() {
                Some(course) => courses::course(state, handles.clone(), course).into_any(),
                None => overview(state, handles.clone()).into_any(),
            },
        })
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32))
}

fn overview(state: AppState, handles: AppHandles) -> impl IntoView {
    let shown = state.openings.shown;
    super::column(vec![
        widgets::segments_row(
            state,
            "Show",
            move || shown.get(),
            Shown::ALL,
            move |chosen| shown.set(chosen),
        )
        .into_any(),
        Stack::new()
            .children(move || match shown.get() {
                Shown::Courses => courses::list(state, handles.clone()).into_any(),
                Shown::Gambits => gambits(state, handles.clone()).into_any(),
                Shown::Every => every(state, handles.clone()).into_any(),
            })
            .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32))
            .into_any(),
    ])
}

fn search(state: AppState) -> impl IntoView {
    widgets::text_field(state.openings.query)
        .placeholder("Name or code, such as Sicilian or B20")
        .accessible_label("Search the openings")
}

fn gambits(state: AppState, handles: AppHandles) -> impl IntoView {
    let offered = state.openings.offered;
    let rows = Memo::new(move |_| {
        let words = state.openings.query.get();
        Rows::from(known::gambits(offered.get(), &words))
    });
    let count = move || rows.with(|rows| rows.len());
    super::column(vec![
        widgets::segments_row(
            state,
            "Offered by",
            move || offered.get(),
            Offered::ALL,
            move |chosen| offered.set(chosen),
        )
        .into_any(),
        search(state).into_any(),
        widgets::quiet(state, move || match count() {
            0 => "No gambit has this name or code.".to_owned(),
            count => format!(
                "{}, the most played first.",
                logic::counted(count, "gambit")
            ),
        })
        .into_any(),
        rows_of(
            state,
            handles,
            move || rows.get(),
            |gambit: &&'static Gambit| gambit.name,
            |gambit| {
                let games = match gambit.games {
                    0 => "rarely played".to_owned(),
                    games => logic::counted(games as usize, "game"),
                };
                format!("{} · {} · {games}", gambit.eco, gambit.offered_by)
            },
        )
        .style(move |s| s.apply_if(count() == 0, |s| s.hide()))
        .into_any(),
    ])
}

fn every(state: AppState, handles: AppHandles) -> impl IntoView {
    let rows = Memo::new(move |_| Rows::from(known::named(&state.openings.query.get())));
    let count = move || rows.with(|rows| rows.len());
    super::column(vec![
        search(state).into_any(),
        widgets::quiet(state, move || {
            let whole = state.openings.query.with(|words| words.trim().is_empty());
            match count() {
                0 => "No opening has this name or code.".to_owned(),
                count if whole => format!(
                    "{}, the most played first. Each opens with its variations.",
                    logic::counted(count, "opening")
                ),
                count => format!("{} found.", logic::counted(count, "opening")),
            }
        })
        .into_any(),
        rows_of(
            state,
            handles,
            move || rows.get(),
            |name| name,
            variations_text,
        )
        .style(move |s| s.apply_if(count() == 0, |s| s.hide()))
        .into_any(),
    ])
}

/// The code of an opening and what goes on from it.
fn variations_text(name: &&'static str) -> String {
    let eco = names::main_line(name).map_or("", |named| named.eco);
    match names::variations(name).count() {
        0 => eco.to_owned(),
        count => format!("{eco} · {}", logic::counted(count, "variation")),
    }
}

/// A list of openings, which grows with the page. Pressing one opens it.
fn rows_of<T: Clone + 'static>(
    state: AppState,
    handles: AppHandles,
    rows: impl Fn() -> Rows<T> + 'static,
    name: impl Fn(&T) -> &'static str + Copy + 'static,
    detail: impl Fn(&T) -> String + 'static,
) -> floem::views::Scroll {
    widgets::long_list(rows, name, ROW_PX, move |row| {
        let (handles, name) = (handles.clone(), name(&row));
        opening_row(state, name.to_owned(), detail(&row), move || {
            openings::start_lesson(state, &handles, name);
        })
    })
    .style(|s| {
        s.flex_grow(1.0f32)
            .flex_basis(layout::LIST_SCROLL_PX)
            .min_height(layout::LIST_SCROLL_PX)
    })
}

fn opening_row(
    state: AppState,
    name: String,
    detail: String,
    open: impl Fn() + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Button::new()
        .children(
            Stack::vertical()
                .children((
                    Label::new(name).style(|s| {
                        s.font_size(14.0)
                            .font_bold()
                            .min_width(0.0)
                            .width_full()
                            .text_ellipsis()
                    }),
                    Label::new(detail).style(move |s| {
                        s.font_size(12.0)
                            .min_width(0.0)
                            .width_full()
                            .text_ellipsis()
                            .color(theme::rgba(pal().text_secondary))
                    }),
                ))
                .style(|s| s.row_gap(2.0).width_full().min_width(0.0)),
        )
        .on_click(move |_| open())
        .style(move |s| widgets::list_row(s, pal(), ROW_PX))
}

/// What a variation adds to the name of its opening.
fn added<'a>(name: &'a str, opening: &str) -> &'a str {
    let rest = name.strip_prefix(opening).unwrap_or(name);
    rest.trim_start_matches([':', ',', ' '])
}

/// The code of an opening, who offers a pawn in it, and how it goes.
fn facts(lesson: &Lesson) -> String {
    let gambit = gambit::all().iter().find(|one| one.name == lesson.name);
    let offer = gambit.map(|gambit| match gambit.offered_by {
        PrepSide::White => "White offers".to_owned(),
        PrepSide::Black => "Black offers".to_owned(),
    });
    let parts = [
        Some(lesson.eco.clone()),
        offer,
        known::standing(&lesson.name),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// One opening with its moves, what can be done with it, and its variations.
fn opening(state: AppState, handles: AppHandles, lesson: Lesson) -> impl IntoView {
    let explaining = RwSignal::new(false);
    let left = Memo::new(move |_| openings::left_the_line(state));
    let facts = facts(&lesson);
    let goes_on = lesson.moves.len() > lesson.key_ply;
    let has_about = !lesson.about.is_empty();
    let above = names::parent(&lesson.name).map(str::to_owned);
    let variations = names::branches(&lesson.name)
        .map(|named| named.name)
        .collect::<Vec<_>>();
    let action = |run: fn(AppState, &AppHandles)| {
        let handles = handles.clone();
        move || run(state, &handles)
    };
    let mut ways_back = vec![
        widgets::ghost_button(state, "All openings", action(openings::leave_lesson)).into_any(),
    ];
    if let Some(above) = above {
        let handles = handles.clone();
        ways_back.push(
            widgets::ghost_button(state, above.clone(), move || {
                openings::start_lesson(state, &handles, &above);
            })
            .into_any(),
        );
    }
    let (count, rows) = (variations.len(), Rows::from(variations));
    let (name, opening) = (lesson.name.clone(), lesson.name.clone());
    super::column(vec![
        widgets::button_row(ways_back).into_any(),
        super::title(move || name.clone()).into_any(),
        widgets::quiet(state, move || facts.clone()).into_any(),
        only_when(
            widgets::wrapping_label(
                move || lesson.about.clone(),
                move || theme::palette(state.theme()),
            ),
            move || has_about,
        )
        .into_any(),
        only_when(
            Stack::vertical()
                .children((
                    widgets::quiet(state, || "This is not part of the opening.".to_owned()),
                    widgets::ghost_button(
                        state,
                        "Back to the line",
                        action(openings::return_to_line),
                    ),
                ))
                .style(|s| s.items_start().row_gap(8.0)),
            move || left.get(),
        )
        .into_any(),
        workspace::move_list(state, handles.clone()).into_any(),
        workspace::ply_nav(state, handles.clone()).into_any(),
        only_when(
            widgets::quiet(state, || {
                "After the opening come the moves that are played most on Lichess.".to_owned()
            }),
            move || goes_on,
        )
        .into_any(),
        widgets::button_row(vec![
            widgets::primary_button(state, "Practise this line", action(openings::practise_line))
                .into_any(),
            widgets::ghost_button(state, "Add to my lines", action(openings::keep_line)).into_any(),
            widgets::ghost_button(state, "What is played here", action(openings::explore))
                .into_any(),
            widgets::ghost_button(
                state,
                "Analyse this position",
                action(actions::explore_position),
            )
            .into_any(),
        ])
        .into_any(),
        widgets::quiet(state, || {
            "The line goes as far as the board shows it. You play the side at the bottom."
                .to_owned()
        })
        .into_any(),
        only_when(
            widgets::section_label("Variations", move || theme::palette(state.theme())),
            move || count > 0,
        )
        .into_any(),
        widgets::long_list(move || rows.clone(), |name: &&'static str| *name, ROW_PX, {
            let handles = handles.clone();
            move |name: &'static str| {
                let handles = handles.clone();
                let detail = variations_text(&name);
                let added = added(name, &opening).to_owned();
                opening_row(state, added, detail, move || {
                    openings::start_lesson(state, &handles, name);
                })
            }
        })
        .style(move |s| {
            s.height((count as f64 * ROW_PX).min(layout::LIST_SCROLL_PX))
                .flex_shrink(0.0f32)
                .apply_if(count == 0, |s| s.hide())
        })
        .into_any(),
        workspace::plain_words(state, explaining).into_any(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::settings::Screen;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn a_variation_is_called_by_what_it_adds() {
        for (name, opening, added_name) in [
            (
                "Sicilian Defense: Najdorf Variation",
                "Sicilian Defense",
                "Najdorf Variation",
            ),
            ("King's Gambit Accepted", "King's Gambit", "Accepted"),
            (
                "Vienna Gambit, with Max Lange Defense",
                "Vienna Gambit",
                "with Max Lange Defense",
            ),
        ] {
            assert_eq!(added(name, opening), added_name);
        }
    }

    #[test]
    fn gambits_have_a_list_of_their_own() {
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("Gambits");
        assert!(app.shows("Queen's Gambit") && app.shows("King's Gambit"));
        app.state.openings.offered.set(Offered::Black);
        app.settle();
        let first = crate::app_core::openings::gambits(Offered::Black, "")[0].name;
        assert!(app.shows(first) && !app.texts().iter().any(|text| text == "Queen's Gambit"));
        app.state.openings.query.set("stafford".to_owned());
        app.settle();
        app.click("Petrov's Defense: Stafford Gambit");
        assert!(
            app.shows("Black gives the e-pawn for quick development"),
            "{:?}",
            app.texts()
        );
        assert!(app.texts().iter().any(|text| text.contains("Black offers")));
        let board = app.board(Screen::Repertoire);
        assert_eq!(board.shown_ply(), 6);
        app.click("All openings");
        assert!(app.shows("Petrov's Defense: Stafford Gambit"));
    }

    #[test]
    fn an_opening_leads_to_its_variations_and_back() {
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("All");
        assert!(app.shows("Sicilian Defense"));
        app.state
            .openings
            .query
            .set("queen's gambit accepted".to_owned());
        app.settle();
        app.click("Queen's Gambit Accepted");
        let open = |app: &TestApp| {
            let open = app.state.openings.open.get_untracked();
            open.map(|lesson| lesson.name).expect("an opening")
        };
        assert_eq!(open(&app), "Queen's Gambit Accepted");
        app.click("Queen's Gambit");
        assert_eq!(open(&app), "Queen's Gambit");
    }
}
