//! The panel under an event: its tabs, and the edge that changes its height.

use std::time::Duration;

use floem::prelude::*;
use floem::style::Transition;
use floem::taffy::style::{Display, Overflow};

use crate::app_core::layout::{self, EventTab};

use super::icons;
use super::state::AppState;
use super::theme;
use super::widgets;

pub fn bottom_dock(state: AppState, body: impl IntoView + 'static) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let dragging = RwSignal::new(false);
    let drag_origin_y = RwSignal::new(0.0);
    let drag_origin_height = RwSignal::new(layout::DOCK_OPEN_PX);
    Stack::vertical()
        .children((
            dock_split_handle(state, pal, dragging, drag_origin_y, drag_origin_height)
                .style(move |s| s.apply_if(state.is_pocket(), |s| s.display(Display::None))),
            tab_bar(state),
            body.style(|s| {
                s.width_full()
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_height(0.0)
                    .padding_horiz(16.0)
                    .padding_bottom(8.0)
            }),
        ))
        .style(move |s| {
            let pal = pal();
            let height = layout::dock_height(
                state.dock_open.get(),
                layout::clamp_dock_height(
                    state.settings.with(|settings| settings.dock_height_px),
                    state.window_size.get().height,
                ),
            );
            let s = s
                .width_full()
                .height(height)
                .overflow_x(Overflow::Clip)
                .overflow_y(Overflow::Clip)
                .background(theme::sheet(state.theme()))
                .border_top(1.0)
                .border_color(theme::rgba(pal.border));
            if state.is_pocket() && state.dock_open.get() {
                s.height(floem::unit::Auto)
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_height(0.0)
            } else if dragging.get() {
                s
            } else {
                s.transition(
                    floem::style::Height,
                    Transition::ease_in_out(Duration::from_millis(220)),
                )
            }
        })
}

fn dock_split_handle(
    state: AppState,
    pal: impl Fn() -> crate::app_core::palette::GuiPalette + Copy + 'static,
    dragging: RwSignal<bool>,
    drag_origin_y: RwSignal<f64>,
    drag_origin_height: RwSignal<f64>,
) -> impl IntoView {
    Empty::new()
        .style(move |s| {
            let active = dragging.get();
            s.width_full()
                .height(layout::SPLIT_HANDLE_PX)
                .flex_shrink(0.0f32)
                .cursor(floem::style::CursorStyle::RowResize)
                .background(if active {
                    theme::rgba(pal().accent)
                } else {
                    Color::TRANSPARENT
                })
                .hover(|s| {
                    s.background(theme::rgba(pal().accent))
                        .cursor(floem::style::CursorStyle::RowResize)
                })
        })
        .on_event_stop(
            listener::PointerDown,
            move |cx, event: &floem::ui_events::pointer::PointerButtonEvent| {
                if let Some(pointer_id) = event.pointer.pointer_id {
                    cx.request_pointer_capture(pointer_id);
                }
                dragging.set(true);
                drag_origin_y.set(event.state.logical_point().y);
                drag_origin_height.set(layout::clamp_dock_height(
                    state
                        .settings
                        .with_untracked(|settings| settings.dock_height_px),
                    state.window_size.get_untracked().height,
                ));
            },
        )
        .on_event_cont(
            listener::PointerMove,
            move |_, event: &floem::ui_events::pointer::PointerUpdate| {
                if !dragging.get_untracked() {
                    return;
                }
                let window = state.window_size.get_untracked().height;
                let dy = event.current.logical_point().y - drag_origin_y.get_untracked();
                let next = layout::apply_dock_drag(drag_origin_height.get_untracked(), dy, window);
                state
                    .settings
                    .update(|settings| settings.dock_height_px = next);
            },
        )
        .on_event_stop(
            listener::PointerUp,
            move |_, _: &floem::ui_events::pointer::PointerButtonEvent| {
                finish_dock_drag(state, dragging);
            },
        )
        .on_event_stop(listener::LostPointerCapture, move |_, _| {
            finish_dock_drag(state, dragging);
        })
}

fn finish_dock_drag(state: AppState, dragging: RwSignal<bool>) {
    if !dragging.get_untracked() {
        return;
    }
    dragging.set(false);
    state.persist_settings();
}

fn tab_bar(state: AppState) -> impl IntoView {
    Stack::horizontal()
        .children((
            Stack::horizontal()
                .children((
                    dock_tab(state, EventTab::Crosstable, "Crosstable"),
                    dock_tab(state, EventTab::Games, "Games"),
                    dock_tab(state, EventTab::Engine, "Engine"),
                ))
                .style(|s| s.column_gap(4.0).items_center()),
            Button::new()
                .children(Stack::new().children(move || {
                    Svg::new(icons::chevron(state.dock_open.get()))
                        .style(|s| s.size(12, 12))
                        .into_any()
                }))
                .on_click(move |_| {
                    state.dock_open.update(|open| *open = !*open);
                })
                .style(move |s| {
                    let pal = theme::palette(state.theme());
                    widgets::content_color(s, theme::rgba(pal.text_secondary))
                        .padding_horiz(8.0)
                        .padding_vert(2.0)
                        .border(0.0)
                        .font_size(12.0)
                        .background(Color::TRANSPARENT)
                }),
        ))
        .style(|s| {
            s.width_full()
                .height(layout::DOCK_TAB_BAR_PX)
                .padding_horiz(12.0)
                .items_center()
                .justify_between()
        })
}

fn dock_tab(state: AppState, tab: EventTab, label: &'static str) -> impl IntoView {
    Button::new()
        .children(label)
        .on_click(move |_| {
            let (next, open) = layout::next_dock_state(
                state.event_tab.get_untracked(),
                state.dock_open.get_untracked(),
                tab,
            );
            state.event_tab.set(next);
            state.dock_open.set(open);
        })
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let active = state.event_tab.get() == tab && state.dock_open.get();
            widgets::tab(s, pal, active).padding_vert(3.0)
        })
}
