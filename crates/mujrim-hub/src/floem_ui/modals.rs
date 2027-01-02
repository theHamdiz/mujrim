//! The options dialog.

use floem::kurbo::{Point, Rect, RoundedRect, Size};
use floem::prelude::*;
use floem::style::Style;
use floem::taffy::style::{Display, FlexWrap};
use types::Piece;
use updater::syzygy::SyzygyPieceSet;

use crate::app_core::arrows::{ArrowColor, ArrowShape, ArrowSize};
use crate::app_core::audio::SoundTheme;
use crate::app_core::engine::{NO_DEPTH_LIMIT, max_hash_mb, max_threads, next_depth};
use crate::app_core::feature::{Area, Feature};
use crate::app_core::fonts::{self, FontChoice};
use crate::app_core::hub;
use crate::app_core::layout;
use crate::app_core::motion::AnimPace;
use crate::app_core::palette::{BoardTheme, GuiPalette, Theme};
use crate::app_core::pieces::PieceSet;
use crate::app_core::play_clock::PlayTime;
use crate::app_core::settings::{
    AfterMiss, AppSettings, Appearance, CaptureAnimStyle, EvalBarEngineChoice, InterfaceSize,
    OptionsTab, PUZZLE_TRIES, PieceAnimStyle, Screen,
};

use super::actions;
use super::backdrop;
use super::board_options;
use super::board_paint;
use super::confirm::Confirm;
use super::downloads::{Download, EngineHere};
use super::files;
use super::holidays;
use super::music;
use super::passage;
use super::screens::welcome;
use super::state::{AppHandles, AppState};
use super::theme;
use super::widgets;

const OPTIONS_PX: f64 = 940.0;
const OPTIONS_NAV_PX: f64 = 168.0;

pub fn options_modal(state: AppState, handles: AppHandles) -> impl IntoView {
    let close = move || {
        state.show_options.set(false);
        state.persist_settings();
    };
    let pal = move || theme::palette(state.theme());
    let pages = Scroll::new(
        Stack::vertical()
            .children(OptionsTab::ALL.map(|tab| page_entry(state, handles.clone(), tab)))
            .style(move |s| {
                s.gap(4.0)
                    .apply_if(state.is_pocket(), |s| {
                        s.flex_row()
                            .width_full()
                            .flex_wrap(floem::taffy::style::FlexWrap::Wrap)
                            .padding_bottom(4.0)
                    })
                    .apply_if(!state.is_pocket(), |s| s.width_full())
            }),
    )
    .style(move |s| {
        let s = s.scrollbar_width(0.0).flex_shrink(0.0f32);
        if state.is_pocket() {
            s.width_full()
        } else {
            s.width(OPTIONS_NAV_PX).height(options_height(state))
        }
    });
    let page = Stack::new()
        .children(move || {
            let tab = state.options_tab.get();
            // A page follows the settings by itself. Building it again for each change would
            // take the keyboard from its fields.
            Effect::untrack(|| match tab {
                OptionsTab::You => you_page(state).into_any(),
                OptionsTab::Look => look_page(state, handles.clone()).into_any(),
                OptionsTab::Shown => shown_page(state).into_any(),
                OptionsTab::Board => board_options::page(state, handles.clone()).into_any(),
                OptionsTab::Playing => playing_page(state).into_any(),
                OptionsTab::Arrows => arrows_page(state).into_any(),
                OptionsTab::Sound => sound_page(state, handles.clone()).into_any(),
                OptionsTab::Engine => engine_page(state).into_any(),
                OptionsTab::Downloads => downloads_page(state).into_any(),
            })
        })
        .style(|s| s.width_full().min_width(0.0).padding_right(12.0));
    let header = Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    widgets::heading("Options", 24.0),
                    widgets::quiet(state, move || state.options_tab.get().about().to_owned()),
                ))
                .style(|s| s.row_gap(2.0).min_width(0.0).flex_grow(1.0f32)),
            widgets::ghost_button(state, "About Mujrim", move || {
                close();
                state.screen.set(Screen::About);
            }),
            widgets::ghost_button(state, "Close", close),
        ))
        .style(|s| s.width_full().items_center().column_gap(12.0));
    widgets::overlay_frame(
        state,
        state.show_options,
        close,
        Stack::vertical()
            .children((
                header,
                Stack::horizontal()
                    .children((
                        pages,
                        Scroll::new(
                            passage::arrives(state, move || state.options_tab.get(), page)
                                .style(|s| s.width_full().min_width(0.0)),
                        )
                        .style(move |s| {
                            let s = widgets::scroll_gutter(s)
                                .min_width(0.0)
                                .height(options_height(state));
                            if state.is_pocket() {
                                s.width_full()
                            } else {
                                s.flex_grow(1.0f32)
                                    .flex_basis(0.0)
                                    .padding_left(20.0)
                                    .border_left(1.0)
                                    .border_color(theme::rgba(pal().border))
                            }
                        }),
                    ))
                    .style(move |s| {
                        s.width_full()
                            .min_width(0.0)
                            .gap(if state.is_pocket() { 12.0 } else { 20.0 })
                            .apply_if(state.is_pocket(), |s| s.flex_col())
                    }),
            ))
            .style(|s| s.width_full().row_gap(18.0).min_width(0.0)),
        OPTIONS_PX,
    )
}

/// What the page of the options may take of the window.
pub(super) fn options_height(state: AppState) -> f64 {
    let above = if state.is_pocket() { 170.0 } else { 80.0 };
    layout::options_page(state.window_size.get().height, above)
}

fn page_entry(state: AppState, handles: AppHandles, tab: OptionsTab) -> impl IntoView {
    Button::new()
        .children(tab.label())
        .on_click(move |_| {
            state.options_tab.set(tab);
            if tab == OptionsTab::Downloads {
                actions::refresh_updater_status(state, &handles);
            }
        })
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let chosen = state.options_tab.get() == tab;
            if state.is_pocket() {
                widgets::tab(s, pal, chosen)
                    .height(31.0)
                    .flex_shrink(0.0f32)
            } else {
                widgets::entry(s, pal, chosen)
            }
        })
}

/// A switch for one setting.
pub(super) fn switch(
    state: AppState,
    label: &'static str,
    read: fn(&AppSettings) -> bool,
    write: fn(&mut AppSettings, bool),
) -> impl IntoView {
    widgets::toggle_row(
        state,
        label,
        move || state.settings.with(read),
        move |value| actions::update_settings(state, |settings| write(settings, value)),
    )
}

/// Keys for a setting with a few values.
fn segments<T: Clone + PartialEq + std::fmt::Display + 'static>(
    state: AppState,
    label: &'static str,
    items: impl IntoIterator<Item = T>,
    read: fn(&AppSettings) -> T,
    write: fn(&mut AppSettings, T),
) -> impl IntoView {
    widgets::segments_row(
        state,
        label,
        move || state.settings.with(read),
        items,
        move |value| actions::update_settings(state, |settings| write(settings, value)),
    )
}

/// The name of a few settings that belong together.
pub(super) fn group(state: AppState, name: &'static str) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    widgets::section_label(name, pal).style(|s| s.padding_top(10.0))
}

pub(super) fn page(parts: impl floem::view::IntoViewIter + 'static) -> impl IntoView {
    Stack::vertical().children(parts).style(|s| {
        s.row_gap(12.0)
            .width_full()
            .min_width(0.0)
            .padding_bottom(4.0)
    })
}

/// A text of the settings. It is saved when the field or the dialog is left.
fn saved_text(
    state: AppState,
    label: &'static str,
    placeholder: &'static str,
    read: fn(&AppSettings) -> &String,
    write: fn(&mut AppSettings, String),
) -> impl IntoView {
    let text = RwSignal::new(state.settings.with_untracked(|own| read(own).clone()));
    Effect::new(move |_| {
        let now = text.get();
        if state.settings.with_untracked(|own| *read(own) != now) {
            state.settings.update(|own| write(own, now));
        }
    });
    widgets::text_field(text)
        .placeholder(placeholder)
        .on_event_cont(listener::FocusLost, move |_, _| state.persist_settings())
        .accessible_label(label)
}

/// The same with its name at the left.
fn saved_text_row(
    state: AppState,
    label: &'static str,
    read: fn(&AppSettings) -> &String,
    write: fn(&mut AppSettings, String),
) -> impl IntoView {
    let field = saved_text(state, label, "Username", read, write);
    widgets::labelled(state, label, field)
}

fn you_page(state: AppState) -> impl IntoView {
    page((
        group(state, "Your name"),
        saved_text(
            state,
            "Your name",
            "You",
            |settings| &settings.player_name,
            |settings, name| settings.player_name = name,
        ),
        widgets::quiet(state, || {
            "Written into new games against engines and the PGN files saved from them.".to_owned()
        }),
        group(state, "Where you play"),
        account_rows(state),
        widgets::quiet(state, || {
            "Only usernames, never passwords. They stay on this computer.".to_owned()
        }),
        group(state, "Keep up"),
        welcome::keep_up_row(state),
        welcome::amount_row(state),
        welcome::looks_at_row(state),
        widgets::quiet(state, || {
            "Your new games, and those of the opponents you watch. What they say is on the front \
             page, your newest mistakes come back as puzzles, and lost games go into a study. \
             Every game an engine has looked at opens with its review."
                .to_owned()
        }),
    ))
}

/// The names of the person on other sites.
pub fn account_rows(state: AppState) -> impl IntoView {
    Stack::vertical()
        .children((
            saved_text_row(
                state,
                "Lichess",
                |settings| &settings.accounts.lichess,
                |settings, name| settings.accounts.lichess = name.trim().to_owned(),
            ),
            saved_text_row(
                state,
                "Chess.com",
                |settings| &settings.accounts.chess_com,
                |settings, name| settings.accounts.chess_com = name.trim().to_owned(),
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
}

/// A frame around something that can be chosen by its picture.
pub(super) fn swatch(s: Style, pal: GuiPalette, chosen: bool) -> Style {
    let edge = if chosen { pal.accent } else { pal.edge() };
    widgets::content_color(s, theme::rgba(pal.text_primary))
        .flex_col()
        .items_center()
        .justify_center()
        .row_gap(6.0)
        .padding(6.0)
        .border(if chosen { 2.0 } else { 1.0 })
        .border_color(theme::rgba(edge))
        .border_radius(theme::RADIUS_KEY)
        .background(theme::rgba(pal.panel))
        .hover(move |s| s.background(theme::rgba(pal.panel_hover())))
}

/// The page, a card, the main button and the board of a theme.
fn theme_picture(state: AppState, colors: BoardTheme) -> impl IntoView {
    Canvas::new(move |cx, size| {
        let pal = theme::palette(Theme {
            colors,
            ..state.theme()
        });
        let colors = colors.colors();
        let page = RoundedRect::from_rect(size.to_rect(), 6.0);
        cx.fill(&page, theme::rgba(pal.bg), 0.0);
        let cell = (size.height / 4.0).floor();
        for row in 0..4 {
            for col in 0..4 {
                let color = if (row + col) % 2 == 0 {
                    colors.light
                } else {
                    colors.dark
                };
                let corner = Point::new(cell * f64::from(col), cell * f64::from(row));
                let square = Rect::from_origin_size(corner, Size::new(cell, cell));
                cx.fill(&square, theme::rgba(color), 0.0);
            }
        }
        let left = cell * 4.0 + 10.0;
        let bar = |top: f64, width: f64| {
            RoundedRect::new(
                left,
                top,
                left + width * (size.width - left - 10.0),
                top + 8.0,
                4.0,
            )
        };
        cx.fill(&bar(10.0, 1.0), theme::rgba(pal.text_primary), 0.0);
        cx.fill(&bar(24.0, 0.7), theme::rgba(pal.text_secondary), 0.0);
        cx.fill(&bar(size.height - 18.0, 0.55), theme::rgba(pal.main), 0.0);
    })
    .style(|s| s.width_full().height(64.0))
}

fn theme_picker(state: AppState) -> impl IntoView {
    let themes = BoardTheme::ALL.map(|theme| {
        Button::new()
            .children(
                Stack::vertical()
                    .children((theme_picture(state, theme), Label::new(theme.to_string())))
                    .style(|s| s.width_full().row_gap(6.0).items_center()),
            )
            .on_click(move |_| {
                actions::update_settings(state, |settings| {
                    settings.board_theme = theme;
                    settings.wear_own_look();
                });
            })
            .style(move |s| {
                let now = state.settings.with(AppSettings::theme_now);
                swatch(s, theme::palette(state.theme()), now == theme)
                    .flex_grow(1.0f32)
                    .flex_basis(160.0)
                    .max_width(210.0)
                    .font_size(13.0)
            })
    });
    Stack::horizontal().children(themes).style(|s| {
        s.width_full()
            .min_width(0.0)
            .column_gap(8.0)
            .row_gap(8.0)
            .flex_wrap(FlexWrap::Wrap)
    })
}

pub(super) fn piece_picker(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let sets = PieceSet::ALL.map(|set| {
        let handles = handles.clone();
        let picture = Canvas::new(move |cx, size| {
            let knight = (Piece::Knight, types::Color::White);
            board_paint::paint_piece(cx, size, &handles, set, knight, 1.0);
        })
        .style(|s| s.size(44.0, 44.0));
        Button::new()
            .children(
                Stack::vertical()
                    .children((picture, Label::new(set.to_string())))
                    .style(|s| s.row_gap(4.0).items_center()),
            )
            .on_click(move |_| {
                actions::update_settings(state, |settings| settings.piece_set = set);
            })
            .style(move |s| {
                let now = state.settings.with(|settings| settings.piece_set);
                swatch(s, theme::palette(state.theme()), now == set)
                    .width(86.0)
                    .font_size(12.0)
            })
    });
    Stack::horizontal().children(sets).style(|s| {
        s.width_full()
            .min_width(0.0)
            .column_gap(8.0)
            .row_gap(8.0)
            .flex_wrap(FlexWrap::Wrap)
    })
}

fn look_page(state: AppState, handles: AppHandles) -> impl IntoView {
    page((
        group(state, "Theme"),
        segments(
            state,
            "Dark or light",
            Appearance::ALL,
            |settings| settings.appearance,
            |settings, value| settings.appearance = value,
        ),
        theme_picker(state),
        group(state, "Background"),
        backdrop::rows(state, &handles),
        group(state, "Holidays"),
        holidays::rows(state),
        group(state, "Size"),
        segments(
            state,
            "Everything in the window",
            InterfaceSize::ALL,
            |settings| settings.interface_size,
            |settings, value| settings.interface_size = value,
        ),
        group(state, "Fonts"),
        font_row(
            state,
            "Text",
            fonts::for_text,
            |settings| &settings.ui_font,
            |settings, family| settings.ui_font = family,
        ),
        font_row(
            state,
            "Numbers and engine lines",
            fonts::for_numbers,
            |settings| &settings.mono_font,
            |settings, family| settings.mono_font = family,
        ),
        widgets::button_row(vec![
            widgets::ghost_button(state, "Add a font file…", move || {
                files::import_ui_font(state, &handles)
            })
            .into_any(),
        ]),
    ))
}

/// A font to choose. The list grows with the fonts that the person adds.
fn font_row(
    state: AppState,
    label: &'static str,
    offered: fn(&[String]) -> Vec<FontChoice>,
    read: fn(&AppSettings) -> &String,
    write: fn(&mut AppSettings, String),
) -> impl IntoView {
    Stack::new()
        .children(move || {
            widgets::picker_row(
                state,
                label,
                move || FontChoice {
                    family: state.settings.with(|settings| read(settings).clone()),
                },
                state.own_fonts.with(|own| offered(own)),
                move |choice| {
                    actions::update_settings(state, |settings| write(settings, choice.family));
                },
            )
            .into_any()
        })
        .style(|s| s.width_full().min_width(0.0))
}

/// A switch for every part of the app that can be hidden.
fn shown_page(state: AppState) -> impl IntoView {
    let parts = Area::ALL.into_iter().flat_map(|area| {
        let inside = Feature::ALL
            .into_iter()
            .filter(move |part| part.area() == area);
        let switches = inside.map(move |part| {
            widgets::toggle_row(
                state,
                part.label(),
                move || state.shows(part),
                move |shown| {
                    actions::update_settings(state, |settings| settings.show(part, shown));
                },
            )
            .into_any()
        });
        std::iter::once(group(state, area.label()).into_any()).chain(switches)
    });
    page(parts.collect::<Vec<_>>())
}

/// What becomes of a puzzle after a wrong move.
fn puzzle_options(state: AppState) -> impl IntoView {
    page((
        group(state, "Puzzles"),
        segments(
            state,
            "After a wrong move",
            AfterMiss::ALL,
            |settings| settings.after_miss,
            |settings, value| settings.after_miss = value,
        ),
        widgets::only_when(
            widgets::stepper_row(
                state,
                "Tries before the answer",
                "",
                move || state.settings.with(|settings| settings.puzzle_tries),
                move |value| {
                    actions::update_settings(state, |settings| settings.puzzle_tries = value);
                },
                PUZZLE_TRIES.0,
                PUZZLE_TRIES.1,
            ),
            move || {
                state
                    .settings
                    .with(|settings| settings.after_miss == AfterMiss::TryAgain)
            },
        ),
    ))
}

fn motion_options(state: AppState) -> impl IntoView {
    page((
        group(state, "Motion"),
        switch(
            state,
            "Pieces glide to their square",
            |settings| settings.piece_slide,
            |settings, value| settings.piece_slide = value,
        ),
        segments(
            state,
            "Speed",
            AnimPace::ALL,
            |settings| AnimPace::from_setting(settings.anim_speed),
            |settings, value| settings.anim_speed = value.to_setting(),
        ),
        segments(
            state,
            "Way of moving",
            PieceAnimStyle::ALL,
            |settings| settings.piece_anim_style,
            |settings, value| settings.piece_anim_style = value,
        ),
        segments(
            state,
            "Captures",
            CaptureAnimStyle::ALL,
            |settings| settings.capture_anim_style,
            |settings, value| settings.capture_anim_style = value,
        ),
        switch(
            state,
            "Pages and numbers move to their places",
            |settings| settings.ui_motion,
            |settings, value| settings.ui_motion = value,
        ),
        switch(
            state,
            "Captures shake the board",
            |settings| settings.board_shake,
            |settings, value| settings.board_shake = value,
        ),
        switch(
            state,
            "Celebrate strong moves and checkmate",
            |settings| settings.celebrate,
            |settings, value| settings.celebrate = value,
        ),
    ))
}

fn playing_page(state: AppState) -> impl IntoView {
    page((
        group(state, "Making moves"),
        switch(
            state,
            "Always promote to a queen",
            |settings| settings.always_queen,
            |settings, value| settings.always_queen = value,
        ),
        switch(
            state,
            "Turn the board when you play Black",
            |settings| settings.auto_flip_black,
            |settings, value| settings.auto_flip_black = value,
        ),
        switch(
            state,
            "Ask before a blunder counts",
            |settings| settings.warn_of_blunders,
            |settings, value| settings.warn_of_blunders = value,
        ),
        switch(
            state,
            "Signs on moves while engines play and after your games",
            |settings| settings.judge_games,
            |settings, value| settings.judge_games = value,
        ),
        puzzle_options(state),
        group(state, "Premoves"),
        switch(
            state,
            "Move while the opponent thinks",
            |settings| settings.premoves_enabled,
            |settings, value| settings.premoves_enabled = value,
        ),
        switch(
            state,
            "Several premoves in a row",
            |settings| settings.multi_premoves,
            |settings, value| settings.multi_premoves = value,
        ),
        motion_options(state),
    ))
}

fn arrows_page(state: AppState) -> impl IntoView {
    page((
        group(state, "Shown on the board"),
        switch(
            state,
            "Arrows for the best moves",
            |settings| settings.draw_arrows,
            |settings, value| settings.draw_arrows = value,
        ),
        switch(
            state,
            "An arrow for the last move",
            |settings| settings.last_move_arrow,
            |settings, value| settings.last_move_arrow = value,
        ),
        switch(
            state,
            "The answer an engine expects",
            |settings| settings.ponder_arrow,
            |settings, value| settings.ponder_arrow = value,
        ),
        switch(
            state,
            "Pieces that are in danger",
            |settings| settings.show_threats,
            |settings, value| settings.show_threats = value,
        ),
        group(state, "Your own arrows"),
        widgets::quiet(state, || {
            "Hold the right mouse button and draw from one square to another. A left click \
             removes them."
                .to_owned()
        }),
        segments(
            state,
            "Shape",
            ArrowShape::ALL,
            |settings| settings.arrow_shape,
            |settings, value| settings.arrow_shape = value,
        ),
        segments(
            state,
            "Colour",
            ArrowColor::ALL,
            |settings| settings.arrow_color,
            |settings, value| settings.arrow_color = value,
        ),
        segments(
            state,
            "Width",
            ArrowSize::ALL,
            |settings| settings.arrow_size,
            |settings, value| settings.arrow_size = value,
        ),
    ))
}

fn sound_page(state: AppState, handles: AppHandles) -> impl IntoView {
    page((
        group(state, "Board"),
        widgets::toggle_row(
            state,
            "Sounds of moves",
            move || state.settings.with(|settings| settings.sfx_on),
            {
                let handles = handles.clone();
                move |on| music::switch_sounds(state, &handles, on)
            },
        ),
        widgets::segments_row(
            state,
            "Material",
            move || state.settings.with(|settings| settings.sound_theme),
            SoundTheme::ALL,
            {
                let handles = handles.clone();
                move |theme| {
                    actions::update_settings(state, |settings| settings.sound_theme = theme);
                    if let Some(sound) = handles.sound.borrow_mut().as_mut() {
                        sound.set_sound_theme(theme);
                    }
                }
            },
        ),
        switch(
            state,
            "Read explanations aloud",
            |settings| settings.explain_speak,
            |settings, value| settings.explain_speak = value,
        ),
        group(state, "Music"),
        widgets::toggle_row(state, "Background music", move || state.bgm_on.get(), {
            let handles = handles.clone();
            move |on| music::switch(state, &handles, on)
        }),
        widgets::stepper_row_by(
            state,
            "Volume",
            |volume| format!("{volume} %"),
            move || state.settings.with(|settings| settings.bgm_volume),
            {
                let handles = handles.clone();
                move |value| music::set_volume(state, &handles, value)
            },
            |now, up| if up { now + 5 } else { now - 5 },
            0,
            100,
        ),
        music::choices(state, handles),
    ))
}

fn eval_bar_engine_picker(state: AppState) -> impl IntoView {
    Stack::new().children(move || {
        let items = state
            .installed
            .with(|installed| crate::app_core::logic::eval_bar_engine_choices(installed));
        let known = RwSignal::new(items.clone());
        widgets::picker_row(
            state,
            "Engine that gives the score",
            move || {
                let id = state
                    .settings
                    .with(|settings| settings.eval_bar_engine.clone());
                let choice = known
                    .with_untracked(|known| known.iter().find(|choice| choice.id == id).cloned());
                choice.unwrap_or_else(|| EvalBarEngineChoice {
                    label: crate::app_core::logic::catalog_display_name(&id, &[]),
                    id,
                })
            },
            items,
            move |choice| {
                actions::update_settings(state, |settings| {
                    settings.eval_bar_engine = choice.id;
                });
            },
        )
        .into_any()
    })
}

fn engine_page(state: AppState) -> impl IntoView {
    page((
        group(state, "Games against an engine"),
        engine_rows(state),
        group(state, "Score bar"),
        eval_bar_engine_picker(state),
    ))
}

/// What an engine may use and read, here and on the page of a new game.
pub fn engine_rows(state: AppState) -> impl IntoView {
    let cfg = state.engine_cfg;
    page((
        widgets::stepper_row(
            state,
            "Time for a move",
            "s",
            move || cfg.get().time_per_move,
            move |value| cfg.update(|cfg| cfg.time_per_move = hub::clamp_cfg_time(value)),
            1,
            30,
        )
        .style(move |s| {
            let has_clock = state
                .settings
                .with(|settings| settings.play_time != PlayTime::NoClock);
            s.apply_if(has_clock, |s| s.display(Display::None))
        }),
        widgets::stepper_row_by(
            state,
            "Depth limit",
            |depth| match depth {
                NO_DEPTH_LIMIT => "None".to_owned(),
                depth => depth.to_string(),
            },
            move || cfg.get().max_depth,
            move |value| cfg.update(|cfg| cfg.max_depth = value),
            next_depth,
            1,
            NO_DEPTH_LIMIT,
        ),
        widgets::memory_row(
            state,
            "Memory for its table",
            move || cfg.get().hash_mb,
            move |value| cfg.update(|cfg| cfg.hash_mb = value),
            max_hash_mb(),
        ),
        widgets::stepper_row(
            state,
            "Threads",
            "",
            move || cfg.get().threads,
            move |value| cfg.update(|cfg| cfg.threads = value),
            1,
            max_threads(),
        ),
        widgets::toggle_row(
            state,
            "Think on your time",
            move || cfg.get().ponder,
            move |value| cfg.update(|cfg| cfg.ponder = value),
        ),
        widgets::toggle_row(
            state,
            "Opening book",
            move || cfg.get().use_book,
            move |value| cfg.update(|cfg| cfg.use_book = value),
        ),
    ))
}

fn cancel_button(state: AppState, download: Download) -> floem::AnyView {
    widgets::ghost_button(state, "Cancel the download", move || download.cancel())
        .style(move |s| s.apply_if(!download.running.get(), |s| s.hide()))
        .into_any()
}

/// The engines of other authors, each with what can be done with it.
fn engine_downloads(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let arriving = state.engines_download;
    let row = move |(engine, installed): EngineHere| {
        let about = installed.as_ref().map_or_else(
            || format!("About {} MB, {}", engine.megabytes, engine.licence),
            |known| format!("{} is here", known.release),
        );
        let here = installed.is_some();
        let fetch =
            widgets::ghost_button(state, if here { "Update" } else { "Download" }, move || {
                state.confirm.set(Some(Confirm::DownloadEngine(engine)))
            })
            .style(move |s| s.set_disabled(arriving.running.get()));
        let remove = widgets::ghost_button(state, "Remove", move || {
            state.confirm.set(Some(Confirm::RemoveEngine(engine)));
        })
        .style(move |s| {
            s.set_disabled(arriving.running.get())
                .apply_if(!here, |s| s.hide())
        });
        Stack::horizontal()
            .children((
                Stack::vertical()
                    .children((
                        widgets::wrapping_label(move || engine.name.to_owned(), pal),
                        widgets::quiet(state, move || about.clone()),
                    ))
                    .style(|s| s.flex_grow(1.0).flex_basis(0.0).min_width(0.0).row_gap(2.0)),
                remove,
                fetch,
            ))
            .style(|s| s.width_full().items_center().column_gap(8.0))
    };
    Stack::vertical()
        .children((
            group(state, "Engines"),
            widgets::quiet(state, || {
                "Once here, they can play, analyse and take part in tournaments.".to_owned()
            }),
            Stack::new()
                .keyed_children(
                    move || state.engines_here.get(),
                    |(engine, installed)| {
                        let release = installed.as_ref().map(|known| known.sha256.clone());
                        (engine.name, release)
                    },
                    row,
                )
                .style(|s| s.flex_col().width_full().row_gap(10.0)),
            widgets::only_when(
                widgets::wrapping_label(move || arriving.text.get(), pal),
                move || arriving.text.with(|text| !text.is_empty()),
            ),
            cancel_button(state, arriving),
        ))
        .style(|s| s.row_gap(12.0).width_full())
}

fn downloads_page(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let (tables, networks) = (state.tables_download, state.networks_download);
    Stack::vertical()
        .children((
            engine_downloads(state),
            group(state, "Endgame tables"),
            widgets::quiet(state, || {
                "Syzygy tables know the result of every position with few pieces. Engines \
                 that can read them get them by themselves."
                    .to_owned()
            }),
            widgets::wrapping_label(move || tables.text.get(), pal),
            widgets::picker_row(
                state,
                "Up to how many pieces",
                move || state.syzygy_piece_set.get(),
                [
                    SyzygyPieceSet::Standard,
                    SyzygyPieceSet::Extended,
                    SyzygyPieceSet::Full,
                ],
                move |set| state.syzygy_piece_set.set(set),
            ),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Download tables…", move || {
                    let pieces = state.syzygy_piece_set.get_untracked();
                    state.confirm.set(Some(Confirm::DownloadTables(pieces)));
                })
                .style(move |s| s.apply_if(tables.running.get(), |s| s.hide()))
                .into_any(),
                cancel_button(state, tables),
            ]),
            group(state, "Networks"),
            widgets::quiet(state, || {
                "The published networks of the engines, for programs that load them from a file."
                    .to_owned()
            }),
            widgets::wrapping_label(move || networks.text.get(), pal),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Download networks…", move || {
                    state.confirm.set(Some(Confirm::DownloadNetworks));
                })
                .style(move |s| s.apply_if(networks.running.get(), |s| s.hide()))
                .into_any(),
                cancel_button(state, networks),
            ]),
        ))
        .style(|s| s.row_gap(12.0).width_full())
}
