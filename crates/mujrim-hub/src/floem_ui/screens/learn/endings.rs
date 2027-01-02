//! Endings: the list, and the one that is being played out.

use floem::prelude::*;
use mujrim_study::endings::{Ending, Goal, Group, HOLD, all};

use crate::app_core::endings::Record;
use crate::app_core::logic::counted;
use crate::app_core::palette::Tone;

use super::super::super::endings;
use super::super::super::icons;
use super::super::super::state::{AppHandles, AppState};
use super::super::super::theme;
use super::super::super::widgets::{self, only_when};
use super::super::workspace;

const ROW_PX: f64 = 52.0;

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::new()
        .children(move || match state.endings.open.get() {
            Some(ending) => playing(state, handles.clone(), ending).into_any(),
            None => list(state, handles.clone()).into_any(),
        })
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32))
}

fn problem(state: AppState) -> impl IntoView {
    only_when(
        widgets::wrapping_label(
            move || state.endings.problem.get(),
            move || theme::palette(state.theme()),
        ),
        move || state.endings.problem.with(|text| !text.is_empty()),
    )
}

fn list(state: AppState, handles: AppHandles) -> impl IntoView {
    let reached = move || {
        state.endings.records.with(|records| {
            let known = records.values().filter(|record| record.reached > 0);
            format!("{} of {} reached.", known.count(), all().len())
        })
    };
    let mut parts = vec![
        super::title(|| "Endings".to_owned()).into_any(),
        widgets::quiet(state, move || {
            format!("Play them out against an engine. {}", reached())
        })
        .into_any(),
        problem(state).into_any(),
    ];
    for group in Group::ALL {
        let rows = all()
            .iter()
            .filter(|ending| ending.group == group)
            .map(|ending| row(state, handles.clone(), ending));
        parts.push(
            widgets::section_label(group.label(), move || theme::palette(state.theme())).into_any(),
        );
        parts.push(
            Stack::vertical()
                .children(rows.collect::<Vec<_>>())
                .style(|s| s.width_full().min_width(0.0))
                .into_any(),
        );
    }
    super::column(parts)
}

fn row(state: AppState, handles: AppHandles, ending: &'static Ending) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let record = move || state.endings.record(ending);
    let tick = Svg::new(icons::CHECK).style(move |s| {
        let color = if record().reached > 0 {
            theme::rgba(pal().tone(Tone::Done))
        } else {
            Color::TRANSPARENT
        };
        s.size(16.0, 16.0).flex_shrink(0.0f32).color(color)
    });
    let words = Stack::vertical()
        .children((
            Label::new(ending.name).style(|s| s.font_bold().text_ellipsis()),
            widgets::quiet(state, move || {
                let aim = if ending.goal == Goal::Hold {
                    "Draw"
                } else {
                    "Win"
                };
                match record() {
                    Record { tried: 0, .. } => aim.to_owned(),
                    record => format!("{aim} · {}", record.text()),
                }
            }),
        ))
        .style(|s| {
            s.flex_grow(1.0f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .row_gap(2.0)
        });
    Button::new()
        .children(
            Stack::horizontal()
                .children((words, tick))
                .style(|s| s.width_full().min_width(0.0).items_center().column_gap(8.0)),
        )
        .on_click(move |_| endings::open(state, &handles, ending))
        .style(move |s| widgets::list_row(s, pal(), ROW_PX))
}

fn playing(state: AppState, handles: AppHandles, ending: &'static Ending) -> impl IntoView {
    let reached = state.endings.reached;
    let over = move || reached.with(Option::is_some);
    let made = move || state.board.move_log.with(Vec::len).div_ceil(2);
    let news = move || match (reached.get(), ending.goal) {
        (Some(true), Goal::Hold) => "Held. That is a draw.".to_owned(),
        (Some(true), _) => format!("Won in {}.", counted(made(), "move")),
        (Some(false), Goal::Hold) => "Lost. Try again.".to_owned(),
        (Some(false), _) => "The win is gone. Try again.".to_owned(),
        (None, _) if made() == 0 => match ending.side() {
            types::Color::White => "White to move.".to_owned(),
            types::Color::Black => "Black to move.".to_owned(),
        },
        (None, Goal::Hold) => format!("{} of {HOLD} moves.", made()),
        (None, _) => format!("{}.", counted(made(), "move")),
    };
    let (again, back) = (handles.clone(), handles.clone());
    let next = all()
        .iter()
        .skip_while(|one| one.id != ending.id)
        .nth(1)
        .map(|next| {
            let handles = handles.clone();
            only_when(
                widgets::primary_button(state, "Next ending", move || {
                    endings::open(state, &handles, next);
                }),
                move || reached.get() == Some(true),
            )
            .into_any()
        });
    let mut buttons = next.into_iter().collect::<Vec<_>>();
    buttons.extend([
        widgets::ghost_button(state, "Start again", move || endings::again(state, &again))
            .into_any(),
        widgets::ghost_button_when(
            state,
            "Take back",
            move || made() > 0,
            move || endings::take_back(state, &back),
        )
        .into_any(),
        widgets::ghost_button(state, "All endings", move || endings::leave(state)).into_any(),
    ]);
    super::column(vec![
        super::title(|| ending.name.to_owned()).into_any(),
        widgets::quiet(state, || ending.goal.text().to_owned()).into_any(),
        widgets::card(
            state,
            widgets::wrapping_label(
                || ending.rule.to_owned(),
                move || theme::palette(state.theme()),
            )
            .style(|s| s.font_size(15.0).line_height(1.5)),
        )
        .into_any(),
        Label::new(news)
            .style(move |s| {
                let pal = theme::palette(state.theme());
                let color = match reached.get() {
                    Some(true) => pal.as_text(pal.tone(Tone::Done)),
                    Some(false) => pal.as_text(pal.tone(Tone::Failed)),
                    None => pal.text_primary,
                };
                widgets::title_face(s)
                    .font_size(16.0)
                    .color(theme::rgba(color))
            })
            .into_any(),
        problem(state).into_any(),
        widgets::button_row(buttons).into_any(),
        only_when(
            widgets::quiet(state, move || state.endings.record(ending).text()),
            over,
        )
        .into_any(),
        workspace::move_list(state, handles).into_any(),
    ])
}
