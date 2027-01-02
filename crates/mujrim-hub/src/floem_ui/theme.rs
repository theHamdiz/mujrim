//! Palette conversion at the Floem view boundary.

use std::time::Duration;

use floem::peniko::Gradient;
use floem::prelude::*;
use floem::style::{
    Background, BoxShadow, CursorColor, CursorStyle, SelectionColor, Style, Transition,
};
use floem::views::scroll::{ScrollCustomStyle, ScrollHandleClass};
use floem::views::{
    ButtonClass, LabelClass, LabelCustomStyle, PlaceholderTextClass, TextAreaClass, TextInputClass,
};

use crate::app_core::palette::{GuiPalette, Rgba, Theme, Tone};

pub const UI_FAMILY: &str = "Onest";
pub const TYPE_BODY: f32 = 13.0;
pub const TYPE_TITLE: f32 = 15.0;
pub const SPACE_SM: f32 = 8.0;
pub const SPACE_MD: f32 = 12.0;
pub const SPACE_LG: f32 = 18.0;
/// Corners get tighter towards the inside: dialogs and cards, then buttons and fields, then rows.
pub const RADIUS_CARD: f32 = 16.0;
pub const RADIUS_KEY: f32 = 11.0;
pub const RADIUS_ROW: f32 = 7.0;
/// How far a button stands out, and how fast it goes down.
pub const KEY_DEPTH: f64 = 4.0;
pub const PRESS: Duration = Duration::from_millis(90);
/// The change of a colour under the pointer.
pub const HOVER: Duration = Duration::from_millis(140);
/// What appears: dialogs, pages, lists.
pub const APPEAR: Duration = Duration::from_millis(200);
/// How long a bar or a number moves to its new value.
pub const GLIDE: Duration = Duration::from_millis(450);

pub fn rgba(color: Rgba) -> Color {
    let [r, g, b, a] = color.to_u8();
    Color::from_rgba8(r, g, b, a)
}

/// The ground of a whole page. A picture behind the app is seen through it.
pub fn page(theme: Theme) -> Color {
    surface(theme, 0.0)
}

/// What stands at the edge of a page: the navigation, side panels, bars.
pub fn sheet(theme: Theme) -> Color {
    surface(theme, 0.45)
}

/// A card on a page.
pub fn card(theme: Theme) -> Color {
    surface(theme, 0.62)
}

fn surface(theme: Theme, density: f32) -> Color {
    let whole = rgba(palette(theme).bg);
    if theme.over_picture {
        whole.with_alpha(density)
    } else {
        whole
    }
}

pub fn palette(theme: Theme) -> GuiPalette {
    theme.gui_palette()
}

/// `color` as text that can be read on every surface of the theme.
pub fn text(pal: &GuiPalette, color: Rgba) -> Color {
    rgba(pal.as_text(color))
}

/// The color of a state, bright enough to be read as text.
pub fn tone(pal: &GuiPalette, tone: Tone) -> Color {
    text(pal, pal.tone(tone))
}

/// What every view of the window starts from.
pub fn window_style(style: Style, pal: GuiPalette) -> Style {
    let text = rgba(pal.text_primary);
    let faint = rgba(pal.text_secondary);
    let edge = rgba(pal.border);
    style
        .color(text)
        .font_size(14.0)
        .line_height(1.2)
        .class(LabelClass, move |s| {
            s.custom(|s: LabelCustomStyle| s.selection_color(rgba(pal.accent).with_alpha(0.35)))
        })
        .class(ButtonClass, move |s| {
            s.color(text)
                .background(rgba(pal.panel))
                .border(1.0)
                .border_color(edge)
                .border_radius(5.0)
                .padding(5.0)
                .items_center()
                .justify_center()
                .cursor(CursorStyle::Pointer)
                .transition(Background, Transition::linear(HOVER))
                .hover(|s| s.background(rgba(pal.panel_hover())))
                .active(|s| s.background(rgba(pal.panel_hover())))
                .focus_visible(|s| s.outline(2.0).outline_color(rgba(pal.accent)))
        })
        .class(TextInputClass, move |s| field(s, pal))
        .class(TextAreaClass, move |s| field(s, pal).line_height(1.4))
        .custom_style_class(|s: ScrollCustomStyle| {
            s.handle_border_radius(4.0)
                .handle_rounded(cfg!(target_os = "macos"))
        })
        .class(PlaceholderTextClass, move |s| s.color(faint))
        .class(ScrollHandleClass, move |s| {
            s.background(rgba(pal.edge()))
                .hover(|s| s.background(faint))
                .active(|s| s.background(faint))
                .transition(Background, Transition::ease_in_out(HOVER))
        })
}

/// What text is typed into.
fn field(style: Style, pal: GuiPalette) -> Style {
    let cut = move |s| sunken(s, &pal);
    cut(style)
        .color(rgba(pal.text_primary))
        .font_size(14.0)
        .border(1.0)
        .border_radius(RADIUS_KEY)
        .padding_horiz(12.0)
        .padding_vert(5.0)
        .cursor(CursorStyle::Text)
        .set(SelectionColor, rgba(pal.accent).with_alpha(0.35))
        .set(CursorColor, rgba(pal.accent))
        .hover(move |s| cut(s).border_color(rgba(pal.border)))
        .focus(move |s| {
            cut(s)
                .outline(2.0)
                .outline_color(rgba(pal.accent))
                .hover(cut)
        })
}

/// The look of what is sunk into its surroundings: a shadow under the upper edge and a light on the
/// lower one.
pub fn sunken(style: Style, pal: &GuiPalette) -> Style {
    let light = if pal.is_light() { 190 } else { 11 };
    hollow(style, pal, pal.well, 4.0)
        .border_color(rgba(pal.rim()))
        .apply_box_shadows(vec![
            BoxShadow::new()
                .color(Color::from_rgba8(255, 255, 255, light))
                .bottom_offset(2.0),
        ])
}

/// Fills `style` with `color`, under a shadow that falls `reach` pixels down from the upper edge.
pub fn hollow(style: Style, pal: &GuiPalette, color: Rgba, reach: f64) -> Style {
    // On light surfaces a softer shadow looks as deep.
    let depth = if pal.is_light() { 0.5 } else { 0.85 };
    let shadow = color.mix(pal.sole, depth);
    style.background(
        Gradient::new_linear((0.0, 0.0), (0.0, reach)).with_stops([rgba(shadow), rgba(color)]),
    )
}

/// What lies over the window while a dialog is open.
pub fn overlay_scrim(pal: &GuiPalette) -> Color {
    Color::from_rgba8(0, 0, 0, if pal.is_light() { 110 } else { 184 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_goes_down_before_its_action_can_be_seen() {
        const { assert!(PRESS.as_millis() < HOVER.as_millis()) };
        const { assert!(APPEAR.as_millis() <= 250) };
    }
}
