//! The page of the options that changes the look of the board, beside a board that shows it.

use floem::context::PaintCx;
use floem::kurbo::{Circle, Point, Rect, RoundedRect, Size};
use floem::prelude::*;
use floem::style::{FlexWrap, Style};

use crate::app_core::backdrop::Place;
use crate::app_core::board_art;
use crate::app_core::board_look::{
    BOARD_PERCENT, BoardFrame, BoardLook, CheckMark, DESIGNS, GROUND_PERCENT, Ground, Hue,
    Material, MoveHints, MoveMark, PIECE_PERCENT, PiecesShown, Shade, SquareColors, grain,
};
use crate::app_core::palette::BoardTheme;
use crate::app_core::settings::CoordPosition;

use super::modals::{group, options_height, page as column, piece_picker, swatch, switch};
use super::state::{AppHandles, AppState};
use super::{actions, backdrop, board_paint, svg_cache, theme, widgets};

const SAMPLE_PX: f64 = 260.0;
/// A window narrower than this has no room for it.
const SAMPLE_FROM_PX: f64 = 860.0;

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    let sample = Canvas::new({
        let handles = handles.clone();
        move |cx, size| {
            state.settings.with(|settings| {
                board_paint::paint_sample(cx, size, settings, state.theme(), &handles)
            });
        }
    })
    .style(|s| s.size(SAMPLE_PX, SAMPLE_PX).flex_shrink(0.0f32));
    let usual = widgets::ghost_button(state, "Back to the usual look", move || {
        actions::update_settings(state, |settings| settings.board = BoardLook::default());
    })
    .style(move |s| {
        let same = state
            .settings
            .with(|settings| settings.board == BoardLook::default());
        s.width_full()
            .apply_if(same, |s| s.display(floem::style::Display::None))
    });
    let controls = Scroll::new(parts(state, &handles)).style(move |s| {
        widgets::scroll_gutter(s)
            .flex_grow(1.0f32)
            .flex_basis(0.0)
            .min_width(0.0)
            .height(options_height(state) - 12.0)
    });
    Stack::horizontal()
        .children((
            controls,
            Stack::vertical().children((sample, usual)).style(move |s| {
                let narrow = state.window_size.get().width < SAMPLE_FROM_PX;
                s.width(SAMPLE_PX)
                    .flex_shrink(0.0f32)
                    .row_gap(14.0)
                    .apply_if(narrow, |s| s.display(floem::style::Display::None))
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).column_gap(18.0))
}

/// Keys for one property of the board.
fn keys<T: Copy + PartialEq + std::fmt::Display + 'static>(
    state: AppState,
    label: &'static str,
    items: &'static [T],
    read: fn(&BoardLook) -> T,
    write: fn(&mut BoardLook, T),
) -> impl IntoView {
    widgets::segments_below(
        state,
        label,
        move || state.settings.with(|settings| read(&settings.board)),
        items.iter().copied(),
        move |value| actions::update_settings(state, |settings| write(&mut settings.board, value)),
    )
}

/// A size in percent, in steps of five.
fn percent(
    state: AppState,
    label: &'static str,
    (least, most): (i32, i32),
    read: fn(&BoardLook) -> i32,
    write: fn(&mut BoardLook, i32),
) -> impl IntoView {
    widgets::stepper_row_by(
        state,
        label,
        |now| format!("{now} %"),
        move || state.settings.with(|settings| read(&settings.board)),
        move |value| actions::update_settings(state, |settings| write(&mut settings.board, value)),
        |now, up| if up { now + 5 } else { now - 5 },
        least,
        most,
    )
}

fn parts(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    column((
        group(state, "Ready boards"),
        design_picker(state),
        squares(state, handles),
        pieces(state, handles),
        letters(state),
        marks(state),
    ))
}

fn squares(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    column((
        group(state, "Squares"),
        color_picker(state),
        own_colors(state),
        keys(
            state,
            "Material",
            Material::ALL,
            |look| look.material,
            |look, value| look.material = value,
        ),
        keys(
            state,
            "Seen through the squares",
            Ground::ALL,
            |look| look.ground,
            |look, value| look.ground = value,
        ),
        widgets::only_when(
            percent(
                state,
                "How much of it",
                GROUND_PERCENT,
                |look| look.ground_percent,
                |look, value| look.ground_percent = value,
            ),
            move || ground(state) != Ground::Solid,
        ),
        widgets::only_when(
            backdrop::own_picture(state, handles, Place::Board),
            move || ground(state) == Ground::Own,
        ),
        keys(
            state,
            "Frame",
            BoardFrame::ALL,
            |look| look.frame,
            |look, value| look.frame = value,
        ),
        switch(
            state,
            "Round corners",
            |settings| settings.board.round_corners,
            |settings, value| settings.board.round_corners = value,
        ),
        percent(
            state,
            "Size of the board",
            BOARD_PERCENT,
            |look| look.board_percent,
            |look, value| look.board_percent = value,
        ),
    ))
}

fn pieces(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    column((
        group(state, "Pieces"),
        piece_picker(state, handles),
        percent(
            state,
            "Size of the pieces",
            PIECE_PERCENT,
            |look| look.piece_percent,
            |look, value| look.piece_percent = value,
        ),
        keys(
            state,
            "Blindfold training",
            PiecesShown::ALL,
            |look| look.pieces,
            |look, value| look.pieces = value,
        ),
    ))
}

fn letters(state: AppState) -> impl IntoView {
    column((
        group(state, "Letters and numbers"),
        switch(
            state,
            "Show them",
            |settings| settings.show_coords,
            |settings, value| settings.show_coords = value,
        ),
        widgets::segments_below(
            state,
            "Where they stand",
            move || state.settings.with(|settings| settings.coord_position),
            CoordPosition::ALL,
            move |value| {
                actions::update_settings(state, |settings| settings.coord_position = value);
            },
        ),
    ))
}

fn marks(state: AppState) -> impl IntoView {
    column((
        group(state, "Marks"),
        switch(
            state,
            "Mark the last move",
            |settings| settings.show_last_move,
            |settings, value| settings.show_last_move = value,
        ),
        keys(
            state,
            "How it is marked",
            MoveMark::ALL,
            |look| look.last_move,
            |look, value| look.last_move = value,
        ),
        hues(
            state,
            "Its colour",
            |look| look.last_move_hue,
            |look, value| look.last_move_hue = value,
        ),
        switch(
            state,
            "Show where a piece can go",
            |settings| settings.show_legal_moves,
            |settings, value| settings.show_legal_moves = value,
        ),
        keys(
            state,
            "Shown as",
            MoveHints::ALL,
            |look| look.hints,
            |look, value| look.hints = value,
        ),
        keys(
            state,
            "A king in check",
            CheckMark::ALL,
            |look| look.check,
            |look, value| look.check = value,
        ),
        hues(
            state,
            "Premoves",
            |look| look.premove_hue,
            |look, value| look.premove_hue = value,
        ),
    ))
}

fn ground(state: AppState) -> Ground {
    state.settings.with(|settings| settings.board.ground)
}

/// Sixteen squares of a board in `look`, with its frame.
fn paint_corner(cx: &mut PaintCx<'_>, size: Size, look: BoardLook, theme: BoardTheme) {
    let colors = look.colors(theme);
    let wide = look.frame.px() / 3.0;
    let round = RoundedRect::from_rect(size.to_rect(), 5.0);
    cx.clip(&round);
    cx.fill(
        &size.to_rect(),
        theme::rgba(look.frame_colors(theme).0),
        0.0,
    );
    let cell = ((size.width.max(size.height) - wide) / 4.0).ceil();
    let corner = Point::new(wide, wide);
    for place in 0..16u32 {
        let (row, col) = (f64::from(place / 4), f64::from(place % 4));
        let light = (place / 4 + place % 4).is_multiple_of(2);
        let at = corner + (col * cell, row * cell);
        let square = Rect::from_origin_size(at, Size::new(cell, cell));
        let seen = square.intersect(size.to_rect());
        if seen.area() <= 0.0 {
            continue;
        }
        let fill = if light { colors.light } else { colors.dark };
        cx.fill(&seen, theme::rgba(fill), 0.0);
        if let Some(grain) = grain(look.material, light) {
            svg_cache::draw(cx, grain, square);
        }
    }
    let whole = Rect::from_origin_size(corner, Size::new(cell * 8.0, cell * 8.0));
    if let Some(picture) = board_art::made(look.material, cell * 8.0) {
        svg_cache::draw_texture(cx, &picture, whole);
    }
    cx.clear_clip();
}

/// Boards that are set up with one press.
fn design_picker(state: AppState) -> impl IntoView {
    let cards = DESIGNS.iter().map(move |design| {
        let picture = Canvas::new(move |cx, size| {
            state.settings.with(|settings| {
                let mut look = settings.board;
                design.apply(&mut look);
                paint_corner(cx, size, look, settings.theme_now());
            });
        })
        .style(|s| s.width_full().height(74.0));
        Button::new()
            .children(
                Stack::vertical()
                    .children((picture, Label::new(design.name)))
                    .style(|s| s.width_full().row_gap(6.0).items_center()),
            )
            .on_click(move |_| {
                actions::update_settings(state, |settings| design.apply(&mut settings.board));
            })
            .style(move |s| {
                let now = state.settings.with(|settings| design.is(&settings.board));
                swatch(s, theme::palette(state.theme()), now)
                    .flex_grow(1.0f32)
                    .flex_basis(104.0)
                    .max_width(150.0)
                    .font_size(12.0)
            })
    });
    Stack::horizontal()
        .children(cards.collect::<Vec<_>>())
        .style(wrapping)
}

fn color_picker(state: AppState) -> impl IntoView {
    let choices = SquareColors::ALL.iter().map(move |colors| {
        let colors = *colors;
        let picture = Canvas::new(move |cx, size| {
            state.settings.with(|settings| {
                let look = BoardLook {
                    colors,
                    ..settings.board
                };
                let shown = look.colors(settings.theme_now());
                let cell = (size.width / 2.0).floor();
                cx.clip(&RoundedRect::from_rect(size.to_rect(), 4.0));
                for (place, light) in [true, false, false, true].into_iter().enumerate() {
                    let corner = Point::new(cell * (place % 2) as f64, cell * (place / 2) as f64);
                    let square = Rect::from_origin_size(corner, Size::new(cell, cell));
                    let fill = if light { shown.light } else { shown.dark };
                    cx.fill(&square, theme::rgba(fill), 0.0);
                    if let Some(grain) = grain(look.material, light) {
                        svg_cache::draw(cx, grain, square);
                    }
                }
                if let Some(picture) = board_art::made(look.material, cell * 8.0) {
                    let whole = Size::new(cell * 8.0, cell * 8.0);
                    svg_cache::draw_texture(cx, &picture, whole.to_rect());
                }
                cx.clear_clip();
            });
        })
        .style(|s| s.size(44.0, 44.0));
        Button::new()
            .children(
                Stack::vertical()
                    .children((picture, Label::new(colors.to_string())))
                    .style(|s| s.row_gap(4.0).items_center()),
            )
            .on_click(move |_| {
                actions::update_settings(state, |settings| match colors {
                    SquareColors::Own => settings.board.start_own(settings.theme_now()),
                    named => settings.board.colors = named,
                });
            })
            .style(move |s| {
                let now = state.settings.with(|settings| settings.board.colors);
                swatch(s, theme::palette(state.theme()), now == colors)
                    .width(74.0)
                    .padding_horiz(2.0)
                    .font_size(11.0)
            })
    });
    Stack::horizontal()
        .children(choices.collect::<Vec<_>>())
        .style(wrapping)
}

fn wrapping(s: Style) -> Style {
    s.width_full()
        .min_width(0.0)
        .column_gap(8.0)
        .row_gap(8.0)
        .flex_wrap(FlexWrap::Wrap)
}

/// Fields for a person's own two colours, there once they are chosen.
fn own_colors(state: AppState) -> impl IntoView {
    let own = move || {
        state
            .settings
            .with(|settings| settings.board.colors == SquareColors::Own)
    };
    let clear = move || {
        state
            .settings
            .with(|settings| settings.board.is_clear(settings.theme_now()))
    };
    let fields = Stack::vertical()
        .children((
            shade_row(
                state,
                "Light squares",
                |look| look.own_light,
                |look, shade| look.own_light = shade,
            ),
            shade_row(
                state,
                "Dark squares",
                |look| look.own_dark,
                |look, shade| look.own_dark = shade,
            ),
            widgets::only_when(
                widgets::quiet(state, || {
                    "These two colours are hard to tell apart.".to_owned()
                }),
                move || !clear(),
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0));
    widgets::only_when(fields, own)
}

fn shade_row(
    state: AppState,
    label: &'static str,
    read: fn(&BoardLook) -> Shade,
    write: fn(&mut BoardLook, Shade),
) -> impl IntoView {
    let now = Memo::new(move |_| state.settings.with(|settings| read(&settings.board)));
    let text = RwSignal::new(now.get_untracked().to_string());
    Effect::new(move |_| {
        let now = now.get();
        if Shade::parse(&text.get_untracked()) != Some(now) {
            text.set(now.to_string());
        }
    });
    Effect::new(move |_| {
        if let Some(shade) = Shade::parse(&text.get())
            && shade != now.get_untracked()
        {
            actions::update_settings(state, |settings| write(&mut settings.board, shade));
        }
    });
    let chip = Empty::new().style(move |s| {
        let pal = theme::palette(state.theme());
        s.size(34.0, 34.0)
            .flex_shrink(0.0f32)
            .border(1.0)
            .border_radius(theme::RADIUS_KEY)
            .border_color(theme::rgba(pal.border))
            .background(theme::rgba(now.get().color()))
    });
    let field = widgets::text_field(text)
        .placeholder("#8ca2ad")
        .accessible_label(label)
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .font_family(state.numbers_font())
        });
    let wrong = widgets::only_when(
        widgets::quiet(state, || {
            "A colour is six digits from 0 to f, as in #8ca2ad.".to_owned()
        }),
        move || Shade::parse(&text.get()).is_none(),
    );
    let row = Stack::horizontal()
        .children((
            chip,
            field.style(|s| s.flex_grow(1.0f32).flex_basis(0.0).min_width(0.0)),
        ))
        .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center());
    Stack::vertical()
        .children((widgets::labelled(state, label, row), wrong))
        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
}

/// A row of colours to choose from.
fn hues(
    state: AppState,
    label: &'static str,
    read: fn(&BoardLook) -> Hue,
    write: fn(&mut BoardLook, Hue),
) -> impl IntoView {
    let choices = Hue::ALL.iter().map(move |hue| {
        let hue = *hue;
        let dot = Canvas::new(move |cx, size| {
            let pal = theme::palette(state.theme());
            let middle = size.to_rect().center();
            let fill = hue.color().unwrap_or(pal.panel);
            cx.fill(&Circle::new(middle, 8.0), theme::rgba(fill), 0.0);
            if hue.color().is_none() {
                // The usual colour is no colour of its own: a crossed circle.
                let ink: Color = theme::rgba(pal.text_secondary);
                let line = floem::kurbo::Stroke::new(1.5);
                cx.stroke(&Circle::new(middle, 7.5), ink, &line);
                let slash = floem::kurbo::Line::new(middle - (5.0, -5.0), middle + (5.0, -5.0));
                cx.stroke(&slash, ink, &line);
            }
        })
        .style(|s| s.size(18.0, 18.0));
        let button = Button::new()
            .children(dot)
            .on_click(move |_| {
                actions::update_settings(state, |settings| write(&mut settings.board, hue));
            })
            .style(move |s| {
                let now = state.settings.with(|settings| read(&settings.board));
                widgets::tab(s, theme::palette(state.theme()), now == hue)
                    .size(38.0, 31.0)
                    .padding(0.0)
            });
        widgets::named(button, hue.to_string()).into_any()
    });
    let choices = Stack::horizontal().children(choices.collect::<Vec<_>>());
    widgets::below(state, label, choices)
}
