//! What all pages share: cards, buttons, lists of choices and dialogs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use floem::event::EventPropagation;
use floem::prelude::*;
use floem::reactive::Runtime;
use floem::style::{BoxShadow, CursorStyle, FocusScope, Style, Transition};
use floem::taffy::style::{Display, FlexWrap, Overflow};
use floem::text::FontWeight;
use floem::ui_events::keyboard::{Key, NamedKey};
use floem::views::SvgClass;
use floem::views::dropdown::Dropdown;
use floem::views::scroll::ScrollClass;
use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::explain::Remark;

use crate::app_core::layout;
use crate::app_core::palette::{GuiPalette, Rgba, Tone};
use mujrim_study::game_export::GameExportFormat;

use super::icons;
use super::likeness::Likeness;
use super::passage::{self, Passage};
use super::state::{AppHandles, AppState};
use super::svg_cache;
use super::theme;

/// The height of a field or a closed list of choices.
pub const FIELD_PX: f64 = 40.0;
const SWITCH_PX: (f64, f64) = (50.0, 28.0);
const KNOB_PX: f64 = 20.0;
const BOX_PX: f64 = 24.0;

pub fn heading(text: impl Into<String>, size: f32) -> impl IntoView {
    Label::new(text.into()).style(move |s| title_face(s).font_size(size).line_height(1.2))
}

/// The letters of titles.
pub fn title_face(style: Style) -> Style {
    style.font_weight(FontWeight::BOLD)
}

/// The name of a page and what it is for.
pub fn page_title(state: AppState, title: &'static str, about: &'static str) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            heading(title, 28.0),
            Label::new(about).style(move |s| {
                s.font_size(14.0)
                    .min_width(0.0)
                    .text_wrap()
                    .color(theme::rgba(pal().text_secondary))
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
}

/// Colors a button's text and its icons, which do not inherit a text color.
pub fn content_color(style: Style, color: Color) -> Style {
    style.color(color).class(SvgClass, move |s| s.color(color))
}

/// Which control a style is for, and the state it is in.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Look {
    Key(Face),
    Tab(bool),
    Entry(bool),
    Option(bool),
    Quiet(bool),
}

/// The styles of the controls in the colours they were last asked for.
#[derive(Default)]
struct Looks {
    pal: Option<GuiPalette>,
    made: HashMap<Look, Style>,
}

thread_local! {
    static LOOKS: RefCell<Looks> = RefCell::default();
}

/// Adds the style of a control, which is made once for each set of colours. Hundreds of controls
/// share these styles, and Floem works out a shared style only once.
fn look(style: Style, pal: GuiPalette, what: Look, make: impl FnOnce(Style) -> Style) -> Style {
    let known = LOOKS.with_borrow_mut(|looks| {
        if looks.pal != Some(pal) {
            looks.pal = Some(pal);
            looks.made.clear();
        }
        looks.made.get(&what).cloned()
    });
    let made = known.unwrap_or_else(|| {
        // It outlives the view that asks for it first, so it must not belong to its effect.
        let made = Runtime::with_effect(None, || make(Style::new()));
        LOOKS.with_borrow_mut(|looks| looks.made.insert(what, made.clone()));
        made
    });
    style.apply(made)
}

/// What a button is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Plain,
    /// The one main action of a page.
    Main,
    /// Gives something up.
    Danger,
    /// It has nothing to do at the moment.
    Resting,
}

/// A button like the key of a keyboard: its face stands on a side that is seen under it, and
/// pressing it pushes the face down. The room it takes does not change.
pub fn key(style: Style, pal: GuiPalette, face: Face) -> Style {
    look(style, pal, Look::Key(face), |s| key_look(s, pal, face))
}

fn key_look(style: Style, pal: GuiPalette, face: Face) -> Style {
    let (fill, hover, edge, sole, ink) = match face {
        Face::Plain => (
            pal.panel,
            pal.panel_hover(),
            pal.border,
            pal.sole,
            pal.text_primary,
        ),
        Face::Main => (
            pal.main,
            pal.main_hover(),
            pal.main,
            GuiPalette::sole_of(pal.main),
            GuiPalette::ON_ACCENT,
        ),
        Face::Danger => {
            let color = pal.tone(Tone::Failed);
            (
                pal.panel,
                pal.panel_hover(),
                pal.panel.mix(color, 0.27),
                GuiPalette::sole_of(color).mix(pal.sole, 0.35),
                pal.as_text(color),
            )
        }
        Face::Resting => (pal.well, pal.well, pal.line(), pal.bg, pal.text_secondary),
    };
    raised(
        content_color(style, theme::rgba(ink)),
        edge,
        sole,
        theme::KEY_DEPTH,
    )
    .padding_horiz(14.0)
    .padding_vert(8.0)
    .font_size(14.0)
    .font_weight(FontWeight::SEMI_BOLD)
    .background(theme::rgba(fill))
    .hover(|s| {
        let s = s.background(theme::rgba(hover));
        match face {
            Face::Plain => s.border_color(theme::rgba(pal.edge())),
            Face::Main => s.border_color(theme::rgba(hover)),
            Face::Danger => s.border_color(theme::rgba(pal.tone(Tone::Failed))),
            Face::Resting => s,
        }
    })
    .apply_if(face == Face::Resting, |s| s.pointer_events_none())
}

/// The side of something raised, `height` pixels high.
fn side_of(sole: Rgba, height: f64) -> BoxShadow {
    // An offset moves an edge of a shadow by half as much.
    BoxShadow::new()
        .color(theme::rgba(sole))
        .bottom_offset(2.0 * height)
}

/// The outline of a key, the side it stands on, and its way down.
fn raised(style: Style, edge: Rgba, sole: Rgba, depth: f64) -> Style {
    let side = move |height| side_of(sole, height);
    style
        .min_width(0.0)
        .items_center()
        .justify_center()
        .margin_bottom(depth)
        .border(1.0)
        .border_color(theme::rgba(edge))
        .border_radius(theme::RADIUS_KEY)
        .apply_box_shadows(vec![side(depth)])
        .active(move |s| s.translate_y(depth).apply_box_shadows(vec![side(0.0)]))
        .transition(
            floem::style::Background,
            Transition::ease_in_out(theme::HOVER),
        )
        .transition(
            floem::style::TranslateY,
            Transition::ease_in_out(theme::PRESS),
        )
        .transition(
            floem::style::BoxShadowProp,
            Transition::ease_in_out(theme::PRESS),
        )
}

/// A key among others of which one is chosen: the pages of a dialog, the sides of a choice. The
/// chosen one is sunk in and framed in the accent.
pub fn tab(style: Style, pal: GuiPalette, chosen: bool) -> Style {
    look(style, pal, Look::Tab(chosen), |s| tab_look(s, pal, chosen))
}

fn tab_look(style: Style, pal: GuiPalette, chosen: bool) -> Style {
    socket(style, pal, chosen, pal.text_secondary)
        .padding_horiz(11.0)
        .padding_vert(6.0)
        .font_size(12.0)
}

fn socket(style: Style, pal: GuiPalette, chosen: bool, ink: Rgba) -> Style {
    let (edge, sole, ink) = if chosen {
        (pal.accent, pal.chosen_sole(), pal.text_primary)
    } else {
        (pal.border, pal.sole, ink)
    };
    let style = raised(content_color(style, theme::rgba(ink)), edge, sole, 3.0)
        .font_weight(FontWeight::SEMI_BOLD);
    if chosen {
        let sunk = move |s| theme::hollow(s, &pal, pal.well, 7.0);
        sunk(style).hover(sunk)
    } else {
        style.background(theme::rgba(pal.panel)).hover(move |s| {
            content_color(s, theme::rgba(pal.text_primary))
                .background(theme::rgba(pal.panel_hover()))
                .border_color(theme::rgba(pal.edge()))
        })
    }
}

/// A place in a list of places: the navigation, the pages of Options.
pub fn entry(style: Style, pal: GuiPalette, chosen: bool) -> Style {
    look(style, pal, Look::Entry(chosen), |s| {
        entry_look(s, pal, chosen)
    })
}

fn entry_look(style: Style, pal: GuiPalette, chosen: bool) -> Style {
    socket(style, pal, chosen, pal.text_primary)
        .width_full()
        .height(38.0)
        .justify_start()
        .padding_horiz(12.0)
        .font_size(14.0)
}

/// A row of a list of which one is chosen. The chosen one is sunk in, with a bar at its side.
pub fn option(style: Style, pal: GuiPalette, chosen: bool) -> Style {
    look(style, pal, Look::Option(chosen), |s| {
        option_look(s, pal, chosen)
    })
}

fn option_look(style: Style, pal: GuiPalette, chosen: bool) -> Style {
    let style = style
        .width_full()
        .min_width(0.0)
        .justify_start()
        .items_center()
        .border(0.0)
        .border_left(3.0)
        .border_radius(theme::RADIUS_ROW)
        .padding_left(9.0)
        .padding_right(10.0)
        .padding_vert(8.0)
        .font_size(14.0);
    if chosen {
        let sunk = move |s| theme::hollow(s, &pal, pal.well, 7.0);
        sunk(content_color(style, theme::rgba(pal.text_primary)))
            .border_color(theme::rgba(pal.accent))
            .hover(sunk)
    } else {
        content_color(style, theme::rgba(pal.text_body()))
            .border_color(Color::TRANSPARENT)
            .background(Color::TRANSPARENT)
            .hover(move |s| {
                content_color(s, theme::rgba(pal.text_primary)).background(theme::rgba(pal.panel))
            })
            .transition(
                floem::style::Background,
                Transition::ease_in_out(theme::HOVER),
            )
    }
}

/// Fill and text of something flat that can be chosen: a row of a list or of the navigation.
pub fn choice(style: Style, pal: GuiPalette, chosen: bool, idle: Color) -> Style {
    let filled = theme::rgba(pal.chosen());
    let fill = if chosen { filled } else { idle };
    content_color(style, theme::rgba(pal.text_primary))
        .background(fill)
        // The chosen one keeps its colour under the pointer, so that it still reads as chosen.
        .hover(move |s| {
            s.background(if chosen {
                filled
            } else {
                theme::rgba(pal.panel_hover())
            })
        })
        .transition(
            floem::style::Background,
            Transition::ease_in_out(theme::HOVER),
        )
}

/// A card that can be chosen, where the main button of the page must stand out more.
pub fn quiet_choice(style: Style, pal: GuiPalette, chosen: bool) -> Style {
    look(style, pal, Look::Quiet(chosen), |s| {
        quiet_choice_look(s, pal, chosen)
    })
}

fn quiet_choice_look(style: Style, pal: GuiPalette, chosen: bool) -> Style {
    socket(style, pal, chosen, pal.text_primary).font_weight(FontWeight::NORMAL)
}

/// Names a button that shows only an icon, for screen readers and tests.
pub fn named(button: impl IntoView + 'static, name: impl Into<String>) -> impl IntoView {
    let name = name.into();
    button
        .debug_name(format!("Button: \"{name}\""))
        .accessible_label(name)
}

pub fn section_label(
    text: &'static str,
    pal: impl Fn() -> GuiPalette + Copy + 'static,
) -> impl IntoView {
    Label::new(text).style(move |s| {
        title_face(s)
            .font_size(17.0)
            .min_width(0.0)
            .width_full()
            .text_ellipsis()
            .color(theme::rgba(pal().text_primary))
    })
}

pub fn card(state: AppState, child: impl IntoView + 'static) -> impl IntoView {
    child.style(move |s| {
        let pal = theme::palette(state.theme());
        s.width_full()
            .min_width(0.0)
            .padding(theme::SPACE_LG)
            .row_gap(theme::SPACE_MD)
            .border_radius(theme::RADIUS_CARD)
            .background(theme::card(state.theme()))
            .border(1.0)
            .border_color(theme::rgba(pal.line()))
            .overflow_x(Overflow::Clip)
    })
}

pub fn glass_card(state: AppState, child: impl IntoView + 'static) -> impl IntoView {
    child.style(move |s| {
        let pal = theme::palette(state.theme());
        s.padding(18.0)
            .row_gap(10.0)
            .border_radius(theme::RADIUS_CARD)
            .background(theme::card(state.theme()))
            .border(1.0)
            .border_color(theme::rgba(pal.line()))
            .min_width(0.0)
    })
}

/// The colour a player has, as a small stone.
pub fn side_stone(state: AppState, white: bool) -> impl IntoView {
    let name = if white { "White" } else { "Black" };
    Empty::new()
        .style(move |s| {
            let pal = theme::palette(state.theme());
            s.size(16.0, 16.0)
                .flex_shrink(0.0f32)
                .border_radius(5.0)
                .border(1.5)
                .border_color(theme::rgba(pal.text_secondary))
                .background(if white {
                    Color::from_rgb8(246, 244, 238)
                } else {
                    Color::from_rgb8(28, 26, 25)
                })
        })
        .accessible_label(name)
}

/// The picture of a player. It takes no room where there is none.
pub fn avatar(one: impl Fn() -> Option<Likeness> + Copy + 'static, px: f64) -> impl IntoView {
    const SOMEBODY: &str = include_str!("../../assets/somebody.svg");
    Canvas::new(move |cx, size| {
        let place = size.to_rect();
        match one() {
            Some(Likeness::Personality(one)) => svg_cache::draw(cx, one.picture(), place),
            Some(Likeness::Portrait(one)) => {
                svg_cache::draw_texture(cx, one.for_side(size.width), place);
            }
            Some(Likeness::Somebody) => svg_cache::draw(cx, SOMEBODY, place),
            None => {}
        }
    })
    .style(move |s| {
        s.size(px, px)
            .flex_shrink(0.0f32)
            .apply_if(one().is_none(), |s| s.display(Display::None))
    })
}

/// The badge of a verdict. It takes no room where there is none.
pub fn seal(
    verdict: impl Fn() -> Option<MoveAnnotation> + Copy + 'static,
    px: f64,
) -> impl IntoView {
    let picture = move || verdict().map(mujrim_study::seal::seal);
    Canvas::new(move |cx, size| {
        if let Some(svg) = picture() {
            svg_cache::draw(cx, svg, size.to_rect());
        }
    })
    .style(move |s| {
        s.size(px, px)
            .flex_shrink(0.0f32)
            .apply_if(picture().is_none(), |s| s.display(Display::None))
    })
}

pub fn primary_button(
    state: AppState,
    label: &'static str,
    action: impl Fn() + 'static,
) -> impl IntoView {
    primary_button_when(state, label, || true, action)
}

pub fn primary_button_when(
    state: AppState,
    label: &'static str,
    enabled: impl Fn() -> bool + Copy + 'static,
    action: impl Fn() + 'static,
) -> impl IntoView {
    Button::new()
        .children(label)
        .on_click(move |_| {
            if enabled() {
                action();
            }
        })
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let face = if enabled() { Face::Main } else { Face::Resting };
            key(s, pal, face).padding_horiz(16.0)
        })
}

pub fn ghost_button(
    state: AppState,
    label: impl Into<String>,
    action: impl Fn() + 'static,
) -> impl IntoView {
    Button::new()
        .children(label.into())
        .on_click(move |_| action())
        .style(move |s| {
            let pal = theme::palette(state.theme());
            key(s, pal, Face::Plain).flex_shrink(0.0f32)
        })
}

/// A plain button that rests while `enabled` is false.
pub fn ghost_button_when(
    state: AppState,
    label: &'static str,
    enabled: impl Fn() -> bool + Copy + 'static,
    action: impl Fn() + 'static,
) -> impl IntoView {
    Button::new()
        .children(label)
        .on_click(move |_| {
            if enabled() {
                action();
            }
        })
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let face = if enabled() {
                Face::Plain
            } else {
                Face::Resting
            };
            key(s, pal, face)
        })
}

/// A square button with an icon and no words. `name` is read aloud and shown as a hint.
pub fn icon_button(
    state: AppState,
    icon: &'static str,
    name: &'static str,
    action: impl Fn() + 'static,
) -> impl IntoView {
    icon_button_with(state, icon, name, action, |s, _| s)
}

/// An [`icon_button`] that looks different at times.
pub fn icon_button_with(
    state: AppState,
    icon: &'static str,
    name: &'static str,
    action: impl Fn() + 'static,
    look: impl Fn(Style, GuiPalette) -> Style + 'static,
) -> impl IntoView {
    let button = Button::new()
        .children(Svg::new(icon).style(|s| s.size(16, 16)))
        .on_click(move |_| action())
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let s = key(s, pal, Face::Plain)
                .size(36.0, 32.0)
                .padding(0.0)
                .flex_shrink(0.0f32);
            look(s, pal)
        });
    Tooltip::new(named(button, name), move || hint(state, name))
}

/// The words that appear beside something the pointer rests on.
pub fn hint(state: AppState, text: &'static str) -> impl IntoView {
    Label::new(text).style(move |s| {
        let pal = theme::palette(state.theme());
        s.padding_horiz(10.0)
            .padding_vert(6.0)
            .font_size(13.0)
            .font_weight(FontWeight::MEDIUM)
            .border(1.0)
            .border_radius(theme::RADIUS_ROW)
            .border_color(theme::rgba(pal.border))
            .background(theme::rgba(pal.bg))
            .color(theme::rgba(pal.text_body()))
    })
}

/// The answer that gives something up.
pub fn danger_button(
    state: AppState,
    label: &'static str,
    action: impl Fn() + 'static,
) -> impl IntoView {
    primary_button(state, label, action).style(move |s| {
        let pal = theme::palette(state.theme());
        key(s, pal, Face::Danger).padding_horiz(18.0)
    })
}

/// How far something is that takes time.
pub fn progress_bar(
    state: AppState,
    tone: impl Fn() -> Tone + 'static,
    fraction: impl Fn() -> f32 + 'static,
) -> impl IntoView {
    let fraction = passage::follows(state, theme::GLIDE, move || {
        f64::from(fraction().clamp(0.0, 1.0))
    });
    Stack::new()
        .children(Empty::new().style(move |s| {
            let tone = theme::palette(state.theme()).tone(tone());
            s.width((fraction() * 100.0).pct())
                .height(9.0)
                .border_radius(3.0)
                .background(theme::rgba(tone))
                .apply_box_shadows(vec![side_of(GuiPalette::sole_of(tone), 2.0)])
        }))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            theme::sunken(s, &pal)
                .width_full()
                .height(17.0)
                .flex_shrink(0.0f32)
                .padding(2.0)
                .border(1.0)
                .border_radius(6.0)
        })
}

/// Opens saved games, and saves the one on the board.
pub fn game_io_bar(state: AppState, handles: AppHandles) -> impl IntoView {
    let import = ghost_button(state, "Import", {
        let handles = handles.clone();
        move || super::files::import_games(state, &handles)
    });
    Stack::vertical()
        .children((
            import.style(|s| s.width_full()),
            save_as(state, move |format| {
                super::actions::export_board(state, &handles, format)
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

/// Saves the games of an event.
pub fn results_export_bar(state: AppState, handles: AppHandles) -> impl IntoView {
    save_as(state, move |format| {
        super::actions::export_results(state, &handles, format)
    })
}

/// One button for each file format, all of one width.
fn save_as(state: AppState, save: impl Fn(GameExportFormat) + 'static) -> impl IntoView {
    let save = Rc::new(save);
    let buttons = [
        ("PGN", GameExportFormat::Pgn),
        ("JSON", GameExportFormat::Json),
        ("EPD", GameExportFormat::Epd),
        ("Binpack", GameExportFormat::Binpack),
    ]
    .map(|(label, format)| {
        let save = Rc::clone(&save);
        ghost_button(state, label, move || save(format)).style(|s| {
            s.flex_grow(1.0f32)
                .flex_basis(0.0)
                .min_width(58.0)
                .padding_horiz(4.0)
        })
    });
    Stack::horizontal().children(Vec::from(buttons)).style(|s| {
        s.width_full()
            .min_width(0.0)
            .column_gap(6.0)
            .row_gap(6.0)
            .flex_wrap(FlexWrap::Wrap)
    })
}

/// Single-line text input that gives up the keyboard on Escape.
pub fn text_field(text: RwSignal<String>) -> TextInput {
    let field = TextInput::new_rw(text).style(|s| s.width_full().min_width(0.0).height(FIELD_PX));
    let id = field.view_id();
    field.on_event(listener::KeyDown, move |_, event: &KeyEvent| {
        if event.key == Key::Named(NamedKey::Escape) {
            id.clear_focus();
        }
        // A dialog around the field closes on the same press.
        keep_arrows(event)
    })
}

/// Arrows that a text has no use for end there. The board beside it would step to another move
/// and take along what is being written about this one.
fn keep_arrows(event: &KeyEvent) -> EventPropagation {
    let is_arrow = matches!(
        event.key,
        Key::Named(
            NamedKey::ArrowLeft | NamedKey::ArrowRight | NamedKey::ArrowUp | NamedKey::ArrowDown
        )
    );
    if is_arrow {
        EventPropagation::Stop
    } else {
        EventPropagation::Continue
    }
}

/// A text field that shows a dot for every letter.
pub fn password_field(
    state: AppState,
    text: RwSignal<String>,
    on_enter: impl Fn() + 'static,
) -> impl IntoView {
    let dots = Label::new(move || "•".repeat(text.with(|text| text.chars().count())));
    Stack::new()
        .children((
            text_field(text)
                .on_enter(move |_| on_enter())
                .accessible_label("Password")
                .style(|s| s.size_full().color(Color::TRANSPARENT)),
            dots.style(move |s| {
                let pal = theme::palette(state.theme());
                s.absolute()
                    .inset_left(12.0)
                    .height_full()
                    .items_center()
                    .font_size(18.0)
                    .color(theme::rgba(pal.text_primary))
                    .pointer_events_none()
            }),
        ))
        .style(|s| s.width_full().height(FIELD_PX))
}

/// A single line that shows what `shown` says and hands every change to `write`.
pub fn field_of(shown: Memo<String>, write: impl Fn(String) + 'static) -> TextInput {
    let field = TextInput::new(move || shown.get())
        .on_change(write)
        .style(|s| s.width_full().min_width(0.0).height(FIELD_PX));
    let id = field.view_id();
    field.on_event(listener::KeyDown, move |_, event: &KeyEvent| {
        if event.key == Key::Named(NamedKey::Escape) {
            id.clear_focus();
        }
        keep_arrows(event)
    })
}

/// The same for a text of several lines. It grows with what is written.
pub fn area_of(shown: Memo<String>, write: impl Fn(String) + 'static) -> TextArea {
    TextArea::new(move || shown.get())
        .on_change(write)
        .rows(3)
        .style(|s| s.width_full().min_width(0.0))
        .on_event(listener::KeyDown, |_, event: &KeyEvent| keep_arrows(event))
}

/// A text with its name at the left.
pub fn text_row(state: AppState, label: &'static str, text: RwSignal<String>) -> impl IntoView {
    labelled(state, label, text_field(text).accessible_label(label))
}

/// A field with its name at the left.
pub fn labelled(
    state: AppState,
    label: &'static str,
    field: impl IntoView + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::horizontal()
        .children((
            row_label(label, pal),
            Stack::new()
                .children((field,))
                .style(|s| s.flex_grow(1.6f32).flex_basis(0.0).min_width(0.0)),
        ))
        .style(|s| {
            s.width_full()
                .column_gap(12.0)
                .items_center()
                .min_width(0.0)
        })
}

/// Keeps the content of a scroll view clear of its bars.
pub fn scroll_gutter(style: Style) -> Style {
    style
        .scrollbar_width(layout::SCROLL_BAR_PX)
        .padding_right(layout::SCROLL_BAR_PX)
        .padding_bottom(layout::SCROLL_BAR_PX)
}

/// Viewport-capped scroller. Height belongs on the scroll view, not the list body.
pub fn capped_scroll(child: impl IntoView + 'static, max_height: f64) -> impl IntoView {
    Scroll::new(child).style(move |s| {
        scroll_gutter(s)
            .width_full()
            .min_width(0.0)
            .min_height(0.0)
            .max_height(max_height)
    })
}

/// Scroller that fills leftover column space (dock panes, sidebar standings).
pub fn filling_scroll(child: impl IntoView + 'static) -> impl IntoView {
    Scroll::new(child).style(|s| {
        scroll_gutter(s)
            .width_full()
            .min_width(0.0)
            .min_height(0.0)
            .flex_grow(1.0f32)
    })
}

/// A field with the chosen entry, which opens the list of all. The list lies over the page, under
/// the field or over it, wherever there is more room, and scrolls when it is longer than that.
pub fn picker<T>(
    state: AppState,
    active: impl Fn() -> T + 'static,
    items: impl IntoIterator<Item = T> + 'static,
    on_accept: impl Fn(T) + 'static,
) -> impl IntoView
where
    T: Clone + PartialEq + std::fmt::Display + std::fmt::Debug + 'static,
{
    let open = RwSignal::new(false);
    let field = move |item: T| {
        Stack::horizontal()
            .children((
                Label::new(item).style(|s| s.flex_grow(1.0f32).min_width(0.0).text_ellipsis()),
                Stack::new().children(move || {
                    Svg::new(icons::chevron(open.get()))
                        .style(|s| s.size(14, 14))
                        .into_any()
                }),
            ))
            .style(|s| s.size_full().items_center().column_gap(8.0))
            .into_any()
    };
    let entry = move |item: &T| {
        Label::new(item)
            .style(move |s| {
                let pal = theme::palette(state.theme());
                option(s, pal, false)
                    .text_wrap()
                    .selected(move |s| option(s, pal, true))
            })
            .into_any()
    };
    Dropdown::custom(active, field, items, entry)
        .on_accept(on_accept)
        .on_open(move |opened| open.set(opened))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let edge = theme::rgba(if open.get() { pal.accent } else { pal.border });
            let still = move |s| theme::sunken(s, &pal).border_color(edge);
            still(content_color(s, theme::rgba(pal.text_primary)))
                .width_full()
                .min_width(0.0)
                .height(FIELD_PX)
                .padding_horiz(12.0)
                .font_size(14.0)
                .border_radius(theme::RADIUS_KEY)
                .border(1.0)
                .cursor(CursorStyle::Pointer)
                .keyboard_navigable()
                .hover(still)
                .active(still)
                .focus_visible(move |s| s.outline(2.0).outline_color(theme::rgba(pal.accent)))
                .class(ScrollClass, move |s| {
                    scroll_gutter(s)
                        .max_height(layout::PICKER_SCROLL_PX)
                        .margin_vert(4.0)
                        .padding(5.0)
                        .border_radius(theme::RADIUS_KEY)
                        .background(theme::rgba(pal.bg))
                        .border(1.0)
                        .border_color(theme::rgba(pal.border))
                })
        })
}

/// What a setting is called, left of its control.
fn row_label(text: &'static str, pal: impl Fn() -> GuiPalette + Copy + 'static) -> impl IntoView {
    Label::new(text).style(move |s| {
        s.flex_grow(1.0f32)
            .flex_basis(0.0)
            .min_width(0.0)
            .font_size(14.0)
            .text_wrap()
            .color(theme::rgba(pal().text_body()))
    })
}

pub fn picker_row<T>(
    state: AppState,
    label: &'static str,
    active: impl Fn() -> T + Copy + 'static,
    items: impl IntoIterator<Item = T> + 'static,
    on_accept: impl Fn(T) + 'static,
) -> impl IntoView
where
    T: Clone + PartialEq + std::fmt::Display + std::fmt::Debug + 'static,
{
    let pal = move || theme::palette(state.theme());
    Stack::horizontal()
        .children((
            row_label(label, pal),
            picker(state, active, items, on_accept)
                .style(|s| s.flex_grow(1.6f32).flex_basis(0.0).min_width(0.0)),
        ))
        .style(|s| {
            s.width_full()
                .column_gap(12.0)
                .items_center()
                .min_width(0.0)
        })
}

/// A few choices as keys side by side, for what a list would only hide.
pub fn segments_row<T>(
    state: AppState,
    label: &'static str,
    active: impl Fn() -> T + Copy + 'static,
    items: impl IntoIterator<Item = T>,
    on_accept: impl Fn(T) + 'static,
) -> impl IntoView
where
    T: Clone + PartialEq + std::fmt::Display + 'static,
{
    let pal = move || theme::palette(state.theme());
    let keys = segment_keys(state, active, items, on_accept);
    Stack::horizontal()
        .children((
            row_label(label, pal).style(|s| s.flex_shrink(0.0f32).flex_basis(floem::unit::Auto)),
            Stack::horizontal().children(keys).style(|s| {
                s.min_width(0.0)
                    .justify_end()
                    .column_gap(6.0)
                    .row_gap(6.0)
                    .flex_wrap(FlexWrap::Wrap)
            }),
        ))
        .style(|s| {
            s.width_full()
                .column_gap(12.0)
                .items_center()
                .min_width(0.0)
        })
}

/// The same for many choices or a narrow place: the keys stand under the name.
pub fn segments_below<T>(
    state: AppState,
    label: &'static str,
    active: impl Fn() -> T + Copy + 'static,
    items: impl IntoIterator<Item = T>,
    on_accept: impl Fn(T) + 'static,
) -> impl IntoView
where
    T: Clone + PartialEq + std::fmt::Display + 'static,
{
    let keys = segment_keys(state, active, items, on_accept);
    below(state, label, Stack::horizontal().children(keys))
}

/// A name with what belongs to it underneath.
pub fn below(state: AppState, label: &'static str, keys: Stack) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            row_label(label, pal).style(|s| s.flex_grow(0.0f32).flex_basis(floem::unit::Auto)),
            keys.style(|s| {
                s.width_full()
                    .min_width(0.0)
                    .column_gap(6.0)
                    .row_gap(6.0)
                    .flex_wrap(FlexWrap::Wrap)
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(6.0))
}

fn segment_keys<T>(
    state: AppState,
    active: impl Fn() -> T + Copy + 'static,
    items: impl IntoIterator<Item = T>,
    on_accept: impl Fn(T) + 'static,
) -> Vec<Button>
where
    T: Clone + PartialEq + std::fmt::Display + 'static,
{
    let pal = move || theme::palette(state.theme());
    let on_accept = Rc::new(on_accept);
    items
        .into_iter()
        .map(|item| {
            let on_accept = Rc::clone(&on_accept);
            let own = item.clone();
            Button::new()
                .children(item.to_string())
                .on_click(move |_| on_accept(item.clone()))
                .style(move |s| {
                    tab(s, pal(), active() == own)
                        .height(31.0)
                        .flex_shrink(0.0f32)
                })
        })
        .collect()
}

fn step_button(state: AppState, label: &'static str, action: impl Fn() + 'static) -> impl IntoView {
    ghost_button(state, label, action).style(|s| {
        s.size(36.0, 36.0)
            .padding(0.0)
            .flex_shrink(0.0f32)
            .font_size(16.0)
    })
}

/// A number with a button for less and one for more.
pub fn stepper_row(
    state: AppState,
    label: &'static str,
    unit: &'static str,
    value: impl Fn() -> i32 + Copy + 'static,
    on_change: impl Fn(i32) + Clone + 'static,
    min: i32,
    max: i32,
) -> impl IntoView {
    let next = move |now: i32, up: bool| if up { now + 1 } else { now - 1 };
    let shown = move |now: i32| match unit {
        "" => now.to_string(),
        unit => format!("{now} {unit}"),
    };
    stepper_row_by(state, label, shown, value, on_change, next, min, max)
}

/// An amount of memory, which engines take in powers of two.
pub fn memory_row(
    state: AppState,
    label: &'static str,
    value: impl Fn() -> i32 + Copy + 'static,
    on_change: impl Fn(i32) + Clone + 'static,
    max: i32,
) -> impl IntoView {
    let shown = |now: i32| match now {
        now if now >= 1024 => format!("{} GB", now / 1024),
        now => format!("{now} MB"),
    };
    stepper_row_by(state, label, shown, value, on_change, next_memory, 1, max)
}

/// The power of two after or before `now`.
fn next_memory(now: i32, up: bool) -> i32 {
    let now = now.clamp(1, 1 << 29) as u32;
    let next = if up {
        (now + 1).next_power_of_two()
    } else {
        now.next_power_of_two() / 2
    };
    next.max(1) as i32
}

#[expect(clippy::too_many_arguments)]
pub fn stepper_row_by(
    state: AppState,
    label: &'static str,
    shown: impl Fn(i32) -> String + 'static,
    value: impl Fn() -> i32 + Copy + 'static,
    on_change: impl Fn(i32) + Clone + 'static,
    next: impl Fn(i32, bool) -> i32 + Copy + 'static,
    min: i32,
    max: i32,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let step = |sign, up| {
        let on_change = on_change.clone();
        step_button(state, sign, move || {
            on_change(next(value(), up).clamp(min, max));
        })
    };
    let controls = Stack::horizontal()
        .children((
            step("−", false),
            Label::new(move || shown(value())).style(move |s| {
                theme::sunken(s, &pal())
                    .min_width(80.0)
                    .padding_horiz(8.0)
                    .height(FIELD_PX)
                    .flex_shrink(0.0f32)
                    .items_center()
                    .justify_center()
                    .font_size(14.0)
                    .font_family(state.numbers_font())
                    .border(1.0)
                    .border_radius(theme::RADIUS_KEY)
                    .color(theme::rgba(pal().text_primary))
            }),
            step("+", true),
        ))
        .style(|s| s.column_gap(6.0).items_center().flex_shrink(0.0f32));
    Stack::horizontal()
        .children((row_label(label, pal).style(|s| s.min_width(90.0)), controls))
        .style(|s| {
            s.width_full()
                .gap(6.0)
                .items_center()
                .min_width(0.0)
                .flex_wrap(FlexWrap::Wrap)
        })
}

/// Something that is on or off, with a switch at the right.
pub fn toggle_row(
    state: AppState,
    label: impl Into<String>,
    value: impl Fn() -> bool + 'static,
    on_toggle: impl Fn(bool) + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let label = label.into();
    let value: Rc<dyn Fn() -> bool> = Rc::new(value);
    let (shown, now) = (Rc::clone(&value), Rc::clone(&value));
    let knob = Empty::new().style(move |s| {
        let on = shown();
        knob(s, pal(), on, 2.0)
            .size(KNOB_PX, KNOB_PX - 2.0)
            .border_radius(KNOB_PX / 2.0)
            .translate_x(if on { SWITCH_PX.0 - SWITCH_PX.1 } else { 0.0 })
            .transition(
                floem::style::TranslateX,
                Transition::ease_in_out(theme::PRESS),
            )
    });
    let switch = Button::new()
        .children(knob)
        .on_click(move |_| on_toggle(!now()))
        .style(move |s| {
            let pal = pal();
            let on = value();
            let track = move |s| {
                let s = theme::sunken(s, &pal);
                if on {
                    theme::hollow(s, &pal, pal.lit_well(), 4.0)
                        .border_color(theme::rgba(pal.well.mix(pal.accent, 0.38)))
                } else {
                    s
                }
            };
            track(s)
                .width(SWITCH_PX.0)
                .height(SWITCH_PX.1)
                .flex_shrink(0.0f32)
                .padding(3.0)
                .items_start()
                .justify_start()
                .border(1.0)
                .border_radius(SWITCH_PX.1 / 2.0)
                .hover(track)
                .active(track)
        });
    Stack::horizontal()
        .children((row_text(label.clone(), pal), named(switch, label)))
        .style(|s| {
            s.width_full()
                .column_gap(12.0)
                .items_center()
                .min_width(0.0)
        })
}

/// The movable part of a switch and the face of a box to tick.
fn knob(style: Style, pal: GuiPalette, on: bool, depth: f64) -> Style {
    let (face, edge, sole) = if on {
        (pal.main, pal.main, GuiPalette::sole_of(pal.main))
    } else {
        (pal.panel, pal.border, pal.sole)
    };
    style
        .border(1.0)
        .border_color(theme::rgba(edge))
        .background(theme::rgba(face))
        .apply_box_shadows(vec![side_of(sole, depth)])
        .transition(
            floem::style::Background,
            Transition::ease_in_out(theme::HOVER),
        )
}

/// One of several things that can be picked together, with a box to tick at the left.
pub fn check_row(
    state: AppState,
    label: impl Into<String>,
    value: impl Fn() -> bool + 'static,
    on_toggle: impl Fn(bool) + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let label = label.into();
    let value: Rc<dyn Fn() -> bool> = Rc::new(value);
    let (ticked, now) = (Rc::clone(&value), Rc::clone(&value));
    let tick = Svg::new(icons::CHECK).style(move |s| {
        s.size(14.0, 14.0).color(if ticked() {
            theme::rgba(GuiPalette::ON_ACCENT)
        } else {
            Color::TRANSPARENT
        })
    });
    let tick_box = Stack::new().children((tick,)).style(move |s| {
        knob(s, pal(), value(), 3.0)
            .size(BOX_PX, BOX_PX - 3.0)
            .margin_bottom(3.0)
            .flex_shrink(0.0f32)
            .items_center()
            .justify_center()
            .border_radius(theme::RADIUS_ROW)
    });
    named(
        Button::new()
            .children(
                Stack::horizontal()
                    .children((tick_box, row_text(label.clone(), pal)))
                    .style(|s| {
                        s.width_full()
                            .min_width(0.0)
                            .column_gap(10.0)
                            .items_center()
                    }),
            )
            .on_click(move |_| on_toggle(!now()))
            .style(move |s| {
                let hover = theme::rgba(pal().panel);
                s.width_full()
                    .min_width(0.0)
                    .justify_start()
                    .border(0.0)
                    .border_radius(theme::RADIUS_ROW)
                    .padding_horiz(8.0)
                    .padding_vert(5.0)
                    .background(Color::TRANSPARENT)
                    .hover(move |s| s.background(hover))
                    .active(move |s| s.background(hover))
            }),
        label,
    )
}

fn row_text(label: String, pal: impl Fn() -> GuiPalette + Copy + 'static) -> impl IntoView {
    Label::new(label).style(move |s| {
        s.flex_grow(1.0f32)
            .min_width(0.0)
            .font_size(14.0)
            .text_ellipsis()
            .color(theme::rgba(pal().text_body()))
    })
}

pub fn overlay_layer_style(style: floem::style::Style) -> floem::style::Style {
    style
        .size_full()
        .absolute()
        .inset_left(0.0)
        .inset_top(0.0)
        .inset_right(0.0)
        .inset_bottom(0.0)
        .z_index(80)
}

/// A dialog over the window while `open`. It holds the keyboard, and Escape or a press outside
/// calls `on_close`.
pub fn overlay_frame(
    state: AppState,
    open: RwSignal<bool>,
    on_close: impl Fn() + Clone + 'static,
    child: impl IntoView + 'static,
    width: f64,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let on_escape = on_close.clone();
    let passage = Passage::new();
    let there = move || passage::settling(passage.part());
    let content = Stack::new().children((
        child.style(|s| s.width_full().min_width(0.0)),
        passage::cover(state, move || 1.0 - there()),
    ));
    let frame = Stack::new()
        .children((
            Empty::new()
                .style(move |s| {
                    s.size_full().absolute().background(
                        theme::overlay_scrim(&theme::palette(state.theme()))
                            .multiply_alpha(there() as f32),
                    )
                })
                .on_event_stop(listener::PointerDown, move |_, _| on_close()),
            Scroll::new(content.style(move |s| {
                let pad = if state.is_pocket() {
                    14.0
                } else {
                    layout::OVERLAY_PAD
                };
                s.width_full()
                    .min_width(0.0)
                    .padding(pad)
                    .overflow_x(Overflow::Clip)
            }))
            .style(move |s| {
                let pal = pal();
                s.scrollbar_width(layout::SCROLL_BAR_PX)
                    .width(width)
                    .max_width(if state.is_pocket() { 100.0 } else { 92.0 }.pct())
                    .max_height(92.0.pct())
                    .min_width(280.0)
                    .min_height(140.0)
                    .border_radius(theme::RADIUS_CARD)
                    .background(theme::rgba(pal.bg))
                    .border(1.0)
                    .border_color(theme::rgba(pal.border))
                    // It rises into its place.
                    .translate_y((24.0 * (1.0 - there())).round())
            }),
        ))
        .style(move |s| {
            s.size_full()
                .items_center()
                .justify_center()
                .padding_vert(16.0)
                .padding_horiz(if state.is_pocket() { 6.0 } else { 16.0 })
                .keyboard_navigable()
                .focus_scope(FocusScope::new().contain(true).restore_focus(true))
        })
        .on_event(listener::KeyDown, move |_, event: &KeyEvent| {
            if event.key == Key::Named(NamedKey::Escape) {
                on_escape();
            }
            // Nothing behind the dialog hears what is typed in it.
            EventPropagation::Stop
        });
    let id = frame.view_id();
    Effect::new(move |_| {
        if open.get() {
            passage.start(state, theme::APPEAR);
            // A view takes the keyboard only once it is shown.
            Timer::next_frame(move || id.request_focus());
        }
    });
    frame
}

pub fn wrapping_label(
    text: impl Fn() -> String + 'static,
    pal: impl Fn() -> GuiPalette + Copy + 'static,
) -> impl IntoView {
    Label::new(text).style(move |s| {
        s.font_size(theme::TYPE_BODY)
            .min_width(0.0)
            .width_full()
            .text_wrap()
            .color(theme::rgba(pal().text_secondary))
    })
}

/// Small grey text for what explains the rest.
pub fn quiet(state: AppState, text: impl Fn() -> String + 'static) -> impl IntoView {
    wrapping_label(text, move || theme::palette(state.theme())).style(|s| s.font_size(12.0))
}

/// Shows the view only while `shown` holds.
pub fn only_when(
    view: impl IntoView + 'static,
    shown: impl Fn() -> bool + 'static,
) -> impl IntoView {
    view.style(move |s| s.apply_if(!shown(), |s| s.display(Display::None)))
}

/// A view that is made when it is shown for the first time, and then kept. What nobody opens costs
/// neither time at the start nor memory.
pub fn once_shown<V: IntoView + 'static>(
    shown: impl Fn() -> bool + 'static,
    build: impl Fn() -> V + 'static,
) -> Stack {
    let seen = Memo::new(move |before: Option<&bool>| before == Some(&true) || shown());
    Stack::new().children(move || {
        let view = seen.get().then(|| {
            // What the view reads while it is made does not make it again.
            Effect::untrack(&build)
                .style(|s| s.size_full().min_width(0.0).min_height(0.0))
                .into_any()
        });
        view.into_iter().collect::<Vec<_>>()
    })
}

/// A pressable row of a list whose rows are `row_height` apart, with a line under it.
pub fn list_row(style: Style, pal: GuiPalette, row_height: f64) -> Style {
    style
        .width_full()
        .min_width(0.0)
        .height(row_height)
        .padding_horiz(12.0)
        .justify_start()
        .border(0.0)
        .border_bottom(1.0)
        .border_radius(0.0)
        .border_color(theme::rgba(pal.line()))
        .background(Color::TRANSPARENT)
        .color(theme::rgba(pal.text_body()))
        .hover(|s| {
            s.background(theme::rgba(pal.panel))
                .color(theme::rgba(pal.text_primary))
        })
        .transition(
            floem::style::Background,
            Transition::ease_in_out(theme::HOVER),
        )
}

/// Buttons side by side, on more lines where they do not fit.
pub fn button_row(buttons: Vec<floem::AnyView>) -> impl IntoView {
    Stack::horizontal().children(buttons).style(|s| {
        s.column_gap(8.0)
            .row_gap(8.0)
            .items_center()
            .flex_wrap(FlexWrap::Wrap)
    })
}

/// A part of a panel that opens and closes with its title.
pub fn disclosure(
    state: AppState,
    title: &'static str,
    open: RwSignal<bool>,
    child: impl IntoView + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            named(
                Button::new()
                    .children(
                        Stack::horizontal()
                            .children((
                                Label::new(title).style(|s| s.flex_grow(1.0f32)),
                                Stack::new().children(move || {
                                    Svg::new(icons::chevron(open.get()))
                                        .style(|s| s.size(14, 14))
                                        .into_any()
                                }),
                            ))
                            .style(|s| s.width_full().items_center()),
                    )
                    .on_click(move |_| open.update(|open| *open = !*open)),
                title,
            )
            .style(move |s| {
                key(s, pal(), Face::Plain)
                    .justify_start()
                    .width_full()
                    .height(36.0)
            }),
            child.style(move |s| s.apply_if(!open.get(), |s| s.display(Display::None))),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

pub fn body_copy(
    text: impl Into<String>,
    pal: impl Fn() -> GuiPalette + Copy + 'static,
) -> impl IntoView {
    let text = text.into();
    wrapping_label(move || text.clone(), pal)
}

/// A heading with what is said under it.
pub type Told = (&'static str, Vec<Remark>);

/// Chess in plain words. A press on a sentence shows its squares on the board.
pub fn explanation_card(
    state: AppState,
    told: impl Fn() -> Vec<Told> + Copy + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let part = move |(title, remarks): Told| {
        let rows = remarks.into_iter().map(move |remark| {
            let squares = remark.squares;
            Button::new()
                .children(body_copy(remark.text, pal))
                .on_click(move |_| super::actions::highlight_explain(state, squares.clone()))
                .style(move |s| {
                    let pal = pal();
                    s.width_full()
                        .min_width(0.0)
                        .justify_start()
                        .border(0.0)
                        .border_radius(theme::RADIUS_ROW)
                        .padding_vert(4.0)
                        .padding_horiz(8.0)
                        .background(floem::peniko::Color::TRANSPARENT)
                        .hover(|s| s.background(theme::rgba(pal.panel_hover())))
                })
                .into_any()
        });
        let title = section_label(title, pal).style(|s| s.padding_horiz(8.0));
        Stack::vertical()
            .children(
                std::iter::once(title.into_any())
                    .chain(rows)
                    .collect::<Vec<_>>(),
            )
            .style(|s| s.width_full().min_width(0.0).row_gap(2.0))
    };
    card(
        state,
        Stack::vertical()
            .children((
                Stack::new()
                    .children(move || {
                        Stack::vertical()
                            .children(told().into_iter().map(part).collect::<Vec<_>>())
                            .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
                            .into_any()
                    })
                    .style(|s| s.width_full().min_width(0.0)),
                ghost_button(state, "Read aloud", move || {
                    let lines = told().into_iter().flat_map(|(_, remarks)| remarks);
                    let text: Vec<String> = lines.map(|remark| remark.text).collect();
                    super::actions::speak(state, &text.join("\n"));
                }),
            ))
            .style(|s| s.row_gap(theme::SPACE_SM).width_full().min_width(0.0)),
    )
}

/// The rows of a [`long_list`]. Copies share them.
#[derive(Debug, PartialEq)]
pub struct Rows<T>(Rc<Vec<T>>);

impl<T> Clone for Rows<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T> Default for Rows<T> {
    fn default() -> Self {
        Self::from(Vec::new())
    }
}

impl<T> From<Vec<T>> for Rows<T> {
    fn from(rows: Vec<T>) -> Self {
        Self(Rc::new(rows))
    }
}

impl<T> std::ops::Deref for Rows<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T: Clone> VirtualVector<T> for Rows<T> {
    fn total_len(&self) -> usize {
        self.0.len()
    }

    fn slice(&self, range: std::ops::Range<usize>) -> impl Iterator<Item = T> {
        self.0[range].iter().cloned()
    }
}

/// A list of any length in a scroll view of its own. Only the rows in sight are built.
pub fn long_list<T, K, V>(
    rows: impl Fn() -> Rows<T> + 'static,
    key: impl Fn(&T) -> K + 'static,
    row_height: f64,
    view: impl Fn(T) -> V + 'static,
) -> Scroll
where
    T: Clone + 'static,
    K: Eq + std::hash::Hash + 'static,
    V: IntoView + 'static,
{
    long_list_at(rows, key, row_height, view, || None)
}

/// A [`long_list`] that brings the row `follow` names into sight.
pub fn long_list_at<T, K, V>(
    rows: impl Fn() -> Rows<T> + 'static,
    key: impl Fn(&T) -> K + 'static,
    row_height: f64,
    view: impl Fn(T) -> V + 'static,
    follow: impl Fn() -> Option<usize> + 'static,
) -> Scroll
where
    T: Clone + 'static,
    K: Eq + std::hash::Hash + 'static,
    V: IntoView + 'static,
{
    // A list that grows or shrinks shows its item again.
    let height = RwSignal::new(0.0);
    let list = VirtualStack::full(rows, key, move |row| {
        view(row)
            .into_view()
            .style(move |s| s.width_full().min_width(0.0).height(row_height))
    })
    .item_size_fixed(move || row_height)
    .scroll_to_item(move || {
        height.track();
        follow()
    })
    .style(|s| s.flex_col().width_full().min_width(0.0));
    Scroll::new(list)
        .style(|s| scroll_gutter(s).width_full().min_width(0.0).min_height(0.0))
        .on_event_cont(
            listener::LayoutChanged,
            move |_, layout: &floem::event::LayoutChanged| {
                let now = layout.new_box.height();
                if now != height.get_untracked() {
                    height.set(now);
                }
            },
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_of_one_kind_share_their_style() {
        use crate::app_core::palette::{BoardTheme, Theme};

        let made = std::cell::Cell::new(0);
        let ask = |pal| {
            look(Style::new(), pal, Look::Tab(true), |style| {
                made.set(made.get() + 1);
                style
            })
        };
        let [dark, light] = [false, true].map(|light| {
            let theme = Theme {
                colors: BoardTheme::Classic,
                light,
                over_picture: false,
            };
            theme.gui_palette()
        });
        ask(dark);
        ask(dark);
        assert_eq!(made.get(), 1);
        ask(light);
        assert_eq!(made.get(), 2, "other colours are another style");
    }
    use floem::AnyView;
    use floem::headless::{HeadlessHarness, TestRoot};
    use floem::style::TextColor;
    use floem::ui_events::keyboard::{Code, Modifiers};

    #[test]
    fn icons_follow_the_color_of_their_button() {
        let root = TestRoot::new();
        let icon = Svg::new(icons::PLUS).style(|s| s.size(12, 12));
        let icon_id = icon.view_id();
        let button = Button::new().children(icon).style(|s| {
            content_color(s, css::RED)
                .size(40, 40)
                .hover(|s| content_color(s, css::BLUE))
        });
        let mut harness = HeadlessHarness::new_with_size(root, button, 100.0, 100.0);
        harness.rebuild();
        let color = || icon_id.combined_style().get(TextColor);
        assert_eq!(color(), Some(css::RED));

        harness.pointer_move(20.0, 20.0);
        harness.rebuild();
        assert_eq!(color(), Some(css::BLUE));
    }

    #[test]
    fn memory_goes_in_powers_of_two() {
        assert_eq!(next_memory(64, true), 128);
        assert_eq!(next_memory(64, false), 32);
        assert_eq!(next_memory(100, true), 128);
        assert_eq!(next_memory(100, false), 64);
        assert_eq!(next_memory(1, false), 1);
    }

    #[test]
    fn escape_leaves_a_text_field() {
        let root = TestRoot::new();
        let text = RwSignal::new(String::new());
        let field = text_field(text).style(|s| s.size(80, 30));
        let mut harness = HeadlessHarness::new_with_size(root, field, 100.0, 100.0);
        harness.rebuild();
        harness.click(20.0, 15.0);
        harness.key_press(Key::Character("a".into()), Code::KeyA, Modifiers::empty());
        harness.key_press(
            Key::Named(NamedKey::Escape),
            Code::Escape,
            Modifiers::empty(),
        );
        harness.key_press(Key::Character("b".into()), Code::KeyB, Modifiers::empty());
        assert_eq!(text.get_untracked(), "a");
    }

    #[test]
    fn arrows_in_a_text_do_not_reach_the_board() {
        let words = RwSignal::new("ab".to_owned());
        let fields: [&dyn Fn() -> AnyView; 3] = [
            &|| text_field(words).into_any(),
            &|| field_of(Memo::new(move |_| words.get()), |_| ()).into_any(),
            &|| area_of(Memo::new(move |_| words.get()), |_| ()).into_any(),
        ];
        for field in fields {
            // A view belongs to the root that was there when it was made.
            let root = TestRoot::new();
            let field = field();
            let heard = RwSignal::new(0);
            let around = Stack::new()
                .children((field.style(|s| s.size(80, 60)),))
                .on_event_cont(listener::KeyDown, move |_, _| heard.update(|all| *all += 1));
            let mut harness = HeadlessHarness::new_with_size(root, around, 100.0, 100.0);
            harness.rebuild();
            harness.click(20.0, 15.0);
            for (key, code) in [
                (NamedKey::ArrowLeft, Code::ArrowLeft),
                (NamedKey::ArrowRight, Code::ArrowRight),
                (NamedKey::ArrowUp, Code::ArrowUp),
                (NamedKey::ArrowDown, Code::ArrowDown),
            ] {
                for _ in 0..4 {
                    harness.key_press(Key::Named(key), code, Modifiers::empty());
                }
            }
            assert_eq!(heard.get_untracked(), 0);
            harness.key_press(Key::Named(NamedKey::F5), Code::F5, Modifiers::empty());
            assert_eq!(heard.get_untracked(), 1, "other keys go on");
        }
    }

    #[test]
    fn lists_stay_clear_of_the_scroll_bar() {
        let root = TestRoot::new();
        let list = Empty::new().style(|s| s.width_full().height(500.0));
        let list_id = list.view_id();
        let mut harness =
            HeadlessHarness::new_with_size(root, capped_scroll(list, 90.0), 100.0, 100.0);
        harness.rebuild();
        assert_eq!(
            list_id.size().map(|size| size.width),
            Some(100.0 - layout::SCROLL_BAR_PX)
        );
    }
}
