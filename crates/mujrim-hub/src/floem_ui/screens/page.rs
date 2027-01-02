//! What the pages beside the boards of Learn and Repertoire are made of.

use floem::prelude::*;
use floem::taffy::style::FlexWrap;
use mujrim_study::reading::Part;

use super::super::state::AppState;
use super::super::theme;
use super::super::widgets;

/// The choice of a page.
pub fn tabs<T: Copy + PartialEq + std::fmt::Display + 'static>(
    state: AppState,
    all: &[T],
    shown: impl Fn() -> T + Copy + 'static,
    open: impl Fn(T) + Clone + 'static,
) -> Stack {
    // Three or four of them stand in one line.
    let share = if all.len() == 4 { 22.0 } else { 30.0 };
    let keys = all.iter().map(|tab| {
        let (tab, open) = (*tab, open.clone());
        widgets::ghost_button(state, tab.to_string(), move || open(tab))
            .style(move |s| {
                let pal = theme::palette(state.theme());
                widgets::tab(s, pal, shown() == tab)
                    .flex_grow(1.0f32)
                    .flex_basis(share.pct())
                    .padding_horiz(4.0)
            })
            .into_any()
    });
    Stack::horizontal()
        .children(keys.collect::<Vec<_>>())
        .style(|s| {
            s.width_full()
                .column_gap(4.0)
                .row_gap(4.0)
                .flex_wrap(FlexWrap::Wrap)
        })
}

/// The parts of a page, one under the other.
pub fn column(children: Vec<floem::AnyView>) -> impl IntoView {
    Stack::vertical().children(children).style(|s| {
        s.width_full()
            .min_width(0.0)
            .flex_grow(1.0f32)
            .row_gap(12.0)
    })
}

/// The heading of a page or of what is open on it.
pub fn title(text: impl Fn() -> String + 'static) -> impl IntoView {
    Label::new(text).style(|s| {
        widgets::title_face(s)
            .font_size(20.0)
            .min_width(0.0)
            .width_full()
            .text_wrap()
    })
}

/// A field with its name above it.
pub fn field(
    state: AppState,
    name: &'static str,
    text: RwSignal<String>,
    example: &'static str,
) -> impl IntoView {
    Stack::vertical()
        .children((
            widgets::quiet(state, move || name.to_owned()),
            widgets::text_field(text)
                .placeholder(example)
                .accessible_label(name),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
}

/// Something of a list: its name, what is to know about it, and what can be done with it.
pub fn entry(
    state: AppState,
    name: String,
    detail: String,
    buttons: Vec<floem::AnyView>,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            Label::new(name).style(|s| {
                s.font_size(14.0)
                    .font_bold()
                    .min_width(0.0)
                    .width_full()
                    .text_wrap()
            }),
            widgets::quiet(state, move || detail.clone()),
            widgets::button_row(buttons),
        ))
        .style(move |s| {
            let pal = pal();
            s.width_full()
                .min_width(0.0)
                .row_gap(8.0)
                .padding(12.0)
                .border_radius(8.0)
                .border(1.0)
                .border_color(theme::rgba(pal.border))
                .background(theme::card(state.theme()))
        })
}

/// The moves of a tree as a book prints them. A press on one goes `to` its place.
pub fn reading(
    state: AppState,
    parts: impl Fn() -> Vec<Part> + 'static,
    to: impl Fn(Vec<usize>) + Clone + 'static,
) -> impl IntoView {
    Stack::new()
        .children(move || block(state, parts(), &to))
        .style(|s| s.width_full().min_width(0.0))
}

fn block(state: AppState, parts: Vec<Part>, to: &(impl Fn(Vec<usize>) + Clone + 'static)) -> Stack {
    let pal = move || theme::palette(state.theme());
    let (mut rows, mut line) = (Vec::new(), Vec::new());
    let close = |line: &mut Vec<floem::AnyView>, rows: &mut Vec<floem::AnyView>| {
        if !line.is_empty() {
            let moves = Stack::horizontal().children(std::mem::take(line));
            rows.push(
                moves
                    .style(|s| {
                        s.width_full()
                            .min_width(0.0)
                            .column_gap(2.0)
                            .row_gap(2.0)
                            .flex_wrap(FlexWrap::Wrap)
                    })
                    .into_any(),
            );
        }
    };
    for part in parts {
        match part {
            Part::Move { path, text } => {
                let (here, to) = (path.clone(), to.clone());
                let key = Button::new()
                    .children(text)
                    .on_click(move |_| to(path.clone()))
                    .style(move |s| {
                        let shown = state.board.study_path.with(|shown| *shown == here);
                        widgets::choice(s, pal(), shown, Color::TRANSPARENT)
                            .padding_horiz(5.0)
                            .padding_vert(3.0)
                            .border(0.0)
                            .border_radius(6.0)
                            .font_size(14.0)
                            .font_bold()
                    });
                line.push(key.into_any());
            }
            Part::Words(words) => {
                close(&mut line, &mut rows);
                rows.push(
                    Label::new(words)
                        .style(move |s| {
                            s.width_full()
                                .min_width(0.0)
                                .text_wrap()
                                .padding_horiz(5.0)
                                .font_size(14.0)
                                .line_height(1.45)
                                .color(theme::rgba(pal().text_body()))
                        })
                        .into_any(),
                );
            }
            Part::Side(side) => {
                close(&mut line, &mut rows);
                rows.push(
                    block(state, side, to)
                        .style(move |s| {
                            s.margin_left(6.0)
                                .padding_left(6.0)
                                .border_left(2.0)
                                .border_color(theme::rgba(pal().border))
                        })
                        .into_any(),
                );
            }
        }
    }
    close(&mut line, &mut rows);
    Stack::vertical()
        .children(rows)
        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
}

/// One view for each of a few things. Without any there is no gap.
pub fn rows<T: 'static>(
    all: impl Fn() -> Vec<T> + Copy + 'static,
    row: impl Fn(T) -> floem::AnyView + 'static,
) -> impl IntoView {
    widgets::only_when(
        Stack::vertical()
            .children(move || all().into_iter().map(&row).collect::<Vec<_>>())
            .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
        move || !all().is_empty(),
    )
}
