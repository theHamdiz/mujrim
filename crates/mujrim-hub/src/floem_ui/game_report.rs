//! What the review of a game found, on two pages: the report, and its moves.

use floem::prelude::*;
use floem::reactive::Effect;
use floem::style::{FlexWrap, Style};
use floem::taffy::style::Display;
use floem::text::FontWeight;
use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::board_marks::{ArrowRole, MarkColor, arrows_from_uci_pv};
use mujrim_study::principles::Breach;

use crate::app_core::feature::Feature;
use crate::app_core::logic;
use crate::app_core::report::{self, LeadsTo, Lesson, PhaseReport, Tally};
use crate::app_core::review::{JudgedMove, accuracy};
use crate::app_core::score::score_text;
use crate::app_core::settings::{ReviewTab, Screen};
use crate::app_core::speech;

use super::actions;
use super::passage;
use super::state::{AppHandles, AppState};
use super::theme;
use super::widgets::{self, only_when};

const COACH_SEAL_PX: f64 = 38.0;
const ROW_SEAL_PX: f64 = 20.0;
/// The middle column of the table, between the numbers of White and Black.
const NAMES_PX: f64 = 132.0;

pub fn is_judged(state: AppState) -> bool {
    state.reviews.verdicts.with(|verdicts| !verdicts.is_empty())
}

/// The page that is shown. Without verdicts there is nothing to report.
pub fn shows(state: AppState, tab: ReviewTab) -> bool {
    let now = state.settings.with(|settings| settings.review_tab);
    is_judged(state) && now == tab || !is_judged(state) && tab == ReviewTab::Moves
}

pub fn tabs(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let keys = ReviewTab::ALL.map(|tab| {
        Button::new()
            .children(tab.to_string())
            .on_click(move |_| {
                actions::update_settings(state, |settings| settings.review_tab = tab);
            })
            .style(move |s| {
                widgets::tab(s, pal(), shows(state, tab))
                    .height(34.0)
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .justify_center()
            })
    });
    Stack::horizontal()
        .children(keys)
        .style(|s| s.width_full().min_width(0.0).column_gap(6.0))
}

/// The half move on the board, counted from 1.
fn ply(state: AppState) -> usize {
    state
        .board
        .review_ply
        .get()
        .unwrap_or_else(|| state.board.move_log.with(Vec::len))
}

/// "12. Nf3" or "12… Nf3" for a half move.
fn numbered(state: AppState, ply: usize, verdict: &JudgedMove) -> String {
    let number = state
        .board
        .initial_fen
        .with(|fen| logic::move_number(fen, ply - 1));
    let dots = if verdict.by_white { "." } else { "…" };
    format!("{number}{dots} {}", verdict.san)
}

/// What is said about one move.
#[derive(Clone, PartialEq)]
struct Said {
    annotation: MoveAnnotation,
    title: String,
    words: String,
    /// What it leads to, and what the better move would have.
    leads: LeadsTo,
    /// What the move does on the board.
    deed: String,
    /// The move the engine wanted.
    better: String,
    score: String,
    /// Whether another move was really better.
    missed: bool,
    broken: Option<Breach>,
}

impl Said {
    fn about(state: AppState) -> Option<Self> {
        let ply = ply(state);
        let index = ply.checked_sub(1)?;
        state.reviews.verdicts.with(|verdicts| {
            let verdict = verdicts.get(index)?;
            let annotation = verdict.annotation;
            let title = numbered(state, ply, verdict);
            Some(Self {
                annotation,
                title: format!("{title} · {}", annotation.label()),
                words: report::words(verdict),
                leads: state
                    .shows(Feature::Outcome)
                    .then(|| {
                        let review = state.reviews.review;
                        review.with(|review| report::leads_to(verdicts, &review.evaluations, index))
                    })
                    .flatten()
                    .unwrap_or_default(),
                better: verdict.better.clone(),
                deed: state
                    .shows(Feature::LastMove)
                    .then(|| report::deed(verdicts, index))
                    .flatten()
                    .unwrap_or_default(),
                score: score_text(verdict.after),
                missed: report::was_missed(verdict),
                broken: verdict
                    .broken
                    .clone()
                    .filter(|_| state.shows(Feature::Principles)),
            })
        })
    }

    /// What the better move leads to.
    fn instead(&self) -> String {
        if self.leads.better.is_empty() {
            return String::new();
        }
        format!("With {} instead: {}", self.better, self.leads.better)
    }

    /// Everything, for reading aloud.
    fn aloud(&self) -> String {
        let broken = self.broken.as_ref().map(|broken| {
            let principle = broken.principle;
            format!(
                "{}. {} {}",
                principle.title(),
                broken.text,
                principle.lesson()
            )
        });
        let parts = [
            &self.annotation.label().to_owned(),
            &self.words,
            &self.leads.played,
            &self.instead(),
            &self.deed,
        ];
        let parts: Vec<&str> = parts
            .into_iter()
            .map(String::as_str)
            .filter(|part| !part.is_empty())
            .chain(broken.as_deref())
            .collect();
        parts.join(". ")
    }
}

/// What a coach says about the move on the board.
pub fn coach(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let now = Memo::new(move |_| Said::about(state));
    Effect::new(move |_| {
        let aloud = state.settings.with(|settings| settings.explain_speak);
        let shown = aloud && state.screen.get() == Screen::Review;
        match now.get().filter(|_| shown) {
            Some(said) => actions::speak(state, &said.aloud()),
            None => speech::hush(),
        }
    });
    let some = move || now.with(Option::is_some);
    let text = move |part: fn(&Said) -> &String| {
        now.with(|now| now.as_ref().map(part).cloned().unwrap_or_default())
    };
    let seal = move || now.with(|now| now.as_ref().map(|now| now.annotation));
    let title = move || {
        if some() {
            text(|now| &now.title)
        } else {
            "The start of the game".to_owned()
        }
    };
    let words = move || {
        if some() {
            text(|now| &now.words)
        } else {
            "Step through the moves to hear about each one.".to_owned()
        }
    };
    let deed = move || text(|now| &now.deed);
    let leads = move || text(|now| &now.leads.played);
    let instead = move || now.with(|now| now.as_ref().map(Said::instead).unwrap_or_default());
    let handles = handles.clone();
    let better = widgets::ghost_button(state, "Show the better move", move || {
        show_better(state, &handles);
    });
    let top = Stack::horizontal()
        .children((
            Label::new(title).style(|s| {
                s.font_size(14.0)
                    .font_bold()
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .text_ellipsis()
            }),
            Label::new(move || text(|now| &now.score)).style(move |s| {
                s.font_size(13.0)
                    .font_family(state.numbers_font())
                    .flex_shrink(0.0f32)
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center());
    Stack::horizontal()
        .children((
            widgets::seal(seal, COACH_SEAL_PX),
            Stack::vertical()
                .children((
                    top,
                    said(state, words),
                    only_when(said(state, leads), move || !leads().is_empty()),
                    only_when(said(state, instead), move || !instead().is_empty()),
                    only_when(widgets::quiet(state, deed), move || !deed().is_empty()),
                    principle(state, now),
                    only_when(better, move || {
                        now.with(|now| now.as_ref().is_some_and(|now| now.missed))
                    }),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .min_width(0.0)
                        .row_gap(6.0)
                }),
        ))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            s.width_full()
                .min_width(0.0)
                .min_height(92.0)
                .padding(12.0)
                .column_gap(12.0)
                .border(1.0)
                .border_radius(theme::RADIUS_CARD)
                .border_color(theme::rgba(pal.line()))
                .background(theme::rgba(pal.panel))
        })
}

fn said(state: AppState, text: impl Fn() -> String + 'static) -> impl IntoView {
    Label::new(text).style(move |s| {
        let pal = theme::palette(state.theme());
        s.font_size(13.0)
            .width_full()
            .min_width(0.0)
            .text_wrap()
            .color(theme::rgba(pal.text_body()))
    })
}

/// The principle that the move broke: its name, how it was broken, and what to do next time.
fn principle(state: AppState, now: Memo<Option<Said>>) -> impl IntoView {
    let broken = move || now.with(|now| now.as_ref().and_then(|now| now.broken.clone()));
    let text = move |part: fn(Breach) -> String| broken().map(part).unwrap_or_default();
    let title = Label::new(move || text(|it| it.principle.title().to_owned())).style(|s| {
        s.font_size(13.0)
            .font_bold()
            .width_full()
            .min_width(0.0)
            .text_wrap()
    });
    let inside = Stack::vertical()
        .children((
            widgets::quiet(state, || "Principle".to_owned()),
            title,
            said(state, move || text(|it| it.text)),
            widgets::quiet(state, move || text(|it| it.principle.lesson().to_owned())),
        ))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            s.width_full()
                .min_width(0.0)
                .row_gap(3.0)
                .padding_vert(8.0)
                .padding_horiz(10.0)
                .border_left(3.0)
                .border_color(theme::rgba(pal.accent))
                .border_radius(theme::RADIUS_ROW)
                .background(theme::rgba(pal.panel_hover()))
        });
    only_when(inside, move || broken().is_some())
}

/// The principles that were broken in the game and how often. A press goes to the next such move.
pub fn principles(
    state: AppState,
    handles: &AppHandles,
    title: impl IntoView + 'static,
) -> impl IntoView {
    let lessons = Memo::new(move |_| state.reviews.verdicts.with(|all| report::lessons(all)));
    let handles = handles.clone();
    let rows = Stack::new()
        .children(move || {
            let rows = lessons.with(|lessons| {
                lessons
                    .iter()
                    .map(|lesson| lesson_row(state, handles.clone(), *lesson))
                    .collect::<Vec<_>>()
            });
            column(rows, 4.0).into_any()
        })
        .style(|s| s.width_full().min_width(0.0));
    let all = Stack::vertical()
        .children((title, rows))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0));
    only_when(all, move || {
        state.shows(Feature::Principles) && lessons.with(|lessons| !lessons.is_empty())
    })
}

fn lesson_row(state: AppState, handles: AppHandles, lesson: Lesson) -> impl IntoView {
    let principle = lesson.principle;
    let sides = [("White", lesson.white), ("Black", lesson.black)];
    let counts: Vec<String> = sides
        .iter()
        .filter(|(_, count)| *count > 0)
        .map(|(side, count)| format!("{side} {count}"))
        .collect();
    let counts = counts.join(" · ");
    let top = Stack::horizontal()
        .children((
            Label::new(principle.title()).style(|s| {
                s.font_size(13.0)
                    .font_bold()
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .text_ellipsis()
            }),
            Label::new(counts).style(move |s| {
                let pal = theme::palette(state.theme());
                s.font_size(12.0)
                    .flex_shrink(0.0f32)
                    .color(theme::rgba(pal.text_secondary))
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center());
    let inside = Stack::vertical()
        .children((
            top,
            widgets::quiet(state, move || principle.lesson().to_owned()),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(3.0));
    Button::new()
        .children(inside)
        .on_click(move |_| {
            let shown = state.board.shown_ply();
            let next = state
                .reviews
                .verdicts
                .with_untracked(|verdicts| report::next_breach(verdicts, principle, shown));
            if let Some(ply) = next {
                actions::view_ply(state, &handles, ply);
            }
        })
        .style(move |s| {
            let pal = theme::palette(state.theme());
            widgets::key(s, pal, widgets::Face::Plain)
                .width_full()
                .min_width(0.0)
                .justify_start()
                .padding_vert(8.0)
                .padding_horiz(10.0)
        })
}

/// Goes back to where the move was played and points at the one that was better.
fn show_better(state: AppState, handles: &AppHandles) {
    let Some(index) = state.board.shown_ply().checked_sub(1) else {
        return;
    };
    let better = state.reviews.verdicts.with_untracked(|verdicts| {
        let verdict = verdicts.get(index)?;
        Some((verdict.fen.clone(), verdict.better_uci.clone()))
    });
    let Some((fen, better)) = better else { return };
    actions::view_ply(state, handles, index);
    let role = ArrowRole::EngineBest;
    let arrows =
        arrows_from_uci_pv(&fen, &[better], MarkColor::Green, role, 1, None).unwrap_or_default();
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            game.refresh_move_overlays(None, &arrows);
        }
    });
}

/// How both sides played: accuracy, rating, each kind of move and each part of the game.
pub fn table(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let tallies = Memo::new(move |_| state.reviews.verdicts.with(|all| report::tally(all)));
    let phases = Memo::new(move |_| state.reviews.verdicts.with(|all| report::phases(all)));
    let handles = handles.clone();
    let kinds = Stack::new().children(move || {
        let rows = tallies.with(|tallies| {
            tallies
                .iter()
                .map(|tally| tally_row(state, handles.clone(), *tally))
                .collect::<Vec<_>>()
        });
        column(rows, 2.0).into_any()
    });
    let parts = Stack::new().children(move || {
        let rows = phases.with(|phases| {
            phases
                .iter()
                .map(|part| phase_row(state, *part))
                .collect::<Vec<_>>()
        });
        column(rows, 2.0).into_any()
    });
    let wide = |s: Style| s.width_full().min_width(0.0);
    let rule = move || {
        Empty::new().style(move |s| {
            let pal = theme::palette(state.theme());
            s.width_full()
                .height(1.0)
                .background(theme::rgba(pal.edge()))
        })
    };
    Stack::vertical()
        .children((
            Stack::horizontal()
                .children((side(state, true), side(state, false)))
                .style(move |s| wide(s).column_gap(12.0)),
            rule(),
            kinds.style(wide),
            rule(),
            parts.style(wide),
        ))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            wide(s)
                .padding(12.0)
                .row_gap(10.0)
                .border(1.0)
                .border_radius(theme::RADIUS_CARD)
                .border_color(theme::rgba(pal.line()))
                .background(theme::rgba(pal.panel))
        })
}

fn column(rows: Vec<impl IntoView + 'static>, gap: f64) -> impl IntoView {
    Stack::vertical()
        .children(rows)
        .style(move |s| s.width_full().min_width(0.0).row_gap(gap))
}

fn side(state: AppState, white: bool) -> impl IntoView {
    let name = move || {
        state.board.info.with(|info| match (info, white) {
            (Some(info), true) => info.white.clone(),
            (Some(info), false) => info.black.clone(),
            (None, true) => "White".to_owned(),
            (None, false) => "Black".to_owned(),
        })
    };
    let verdicts = state.reviews.verdicts;
    let percent = move || verdicts.with(|verdicts| accuracy(verdicts, white));
    let counted = passage::follows(state, theme::GLIDE, move || percent().unwrap_or(0.0));
    let value = move || {
        if percent().is_some() {
            format!("{:.0} %", counted())
        } else {
            "–".to_owned()
        }
    };
    let rating = move || {
        verdicts
            .with(|verdicts| report::rating(verdicts, white))
            .map_or_else(String::new, |rating| format!("Played like {rating}"))
    };
    Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    widgets::side_stone(state, white),
                    Label::new(name).style(|s| {
                        s.font_size(13.0)
                            .min_width(0.0)
                            .flex_grow(1.0f32)
                            .flex_basis(0.0)
                            .text_ellipsis()
                    }),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(6.0).items_center()),
            Label::new(value).style(|s| widgets::title_face(s).font_size(26.0)),
            widgets::quiet(state, || "accuracy".to_owned()),
            only_when(
                Label::new(rating).style(|s| s.font_size(13.0).font_bold()),
                move || state.shows(Feature::GameRating) && !rating().is_empty(),
            ),
        ))
        .style(|s| {
            s.flex_grow(1.0f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .row_gap(2.0)
        })
}

/// One line of the table: White's number, the name, Black's number.
fn line(
    white: impl IntoView + 'static,
    name: impl IntoView + 'static,
    black: impl IntoView + 'static,
) -> impl IntoView {
    let half = |s: Style| s.flex_grow(1.0f32).flex_basis(0.0).min_width(0.0);
    Stack::horizontal()
        .children((
            Stack::new()
                .children((white,))
                .style(move |s| half(s).justify_start()),
            Stack::new().children((name,)).style(|s| {
                s.width(NAMES_PX)
                    .flex_shrink(0.0f32)
                    .items_center()
                    .column_gap(8.0)
            }),
            Stack::new()
                .children((black,))
                .style(move |s| half(s).justify_end()),
        ))
        .style(|s| s.width_full().min_width(0.0).height(28.0).items_center())
}

fn tally_row(state: AppState, handles: AppHandles, tally: Tally) -> impl IntoView {
    let annotation = tally.annotation;
    let count = |number: usize, white: bool| {
        let handles = handles.clone();
        Button::new()
            .children(number.to_string())
            .on_click(move |_| {
                let shown = state.board.shown_ply();
                let place = state
                    .reviews
                    .verdicts
                    .with_untracked(|verdicts| report::next_of(verdicts, annotation, white, shown));
                if let Some(ply) = place {
                    actions::view_ply(state, &handles, ply);
                }
            })
            .style(move |s| {
                let pal = theme::palette(state.theme());
                let ink = if number == 0 {
                    pal.text_secondary
                } else {
                    pal.as_text(pal.text_primary)
                };
                s.set_disabled(number == 0)
                    .min_width(36.0)
                    .height(26.0)
                    .justify_center()
                    .padding(0.0)
                    .border(0.0)
                    .border_radius(theme::RADIUS_ROW)
                    .font_size(14.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .background(Color::TRANSPARENT)
                    .color(theme::rgba(ink))
                    .hover(|s| s.background(theme::rgba(pal.panel_hover())))
                    .disabled(|s| s.background(Color::TRANSPARENT))
            })
    };
    let (white, black) = (count(tally.white, true), count(tally.black, false));
    let name = Stack::horizontal()
        .children((
            Stack::new()
                .children((widgets::seal(move || Some(annotation), ROW_SEAL_PX),))
                .style(|s| s.width(ROW_SEAL_PX).flex_shrink(0.0f32)),
            Label::new(annotation.label()).style(|s| s.font_size(13.0)),
        ))
        .style(|s| s.items_center().column_gap(8.0));
    line(white, name, black)
}

fn phase_row(state: AppState, part: PhaseReport) -> impl IntoView {
    let value = |percent: Option<f64>| {
        let text = percent.map_or_else(|| "–".to_owned(), |percent| format!("{percent:.0} %"));
        Label::new(text).style(|s| s.font_size(13.0).font_weight(FontWeight::SEMI_BOLD))
    };
    line(
        value(part.white),
        widgets::quiet(state, move || part.phase.label().to_owned()),
        value(part.black),
    )
}

/// The review of a board that has no room beside it: only what is asked for.
pub fn page(state: AppState, tab: ReviewTab, parts: Vec<floem::AnyView>) -> impl IntoView {
    Stack::vertical().children(parts).style(move |s| {
        s.width_full()
            .min_width(0.0)
            .row_gap(12.0)
            .flex_wrap(FlexWrap::NoWrap)
            .apply_if(tab == ReviewTab::Moves, |s| s.flex_grow(1.0f32))
            .apply_if(!shows(state, tab), |s| s.display(Display::None))
    })
}
