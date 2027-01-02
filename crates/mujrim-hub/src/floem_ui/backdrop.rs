//! Makes the pictures behind the app and the board beside the window, and draws the one behind
//! the app.

use floem::kurbo::{Rect, Size};
use floem::prelude::*;
use floem::taffy::style::{Display, FlexWrap};

use crate::app_core::backdrop::{self, Backdrop, Blur, Place, STRENGTH, Scene};
use crate::app_core::board_art;
use crate::app_core::board_look::{Ground, Material};
use crate::app_core::palette::Theme;
use crate::app_core::settings::{AppSettings, OptionsTab};

use super::actions;
use super::files;
use super::state::{AppHandles, AppState};
use super::svg_cache;
use super::theme;
use super::widgets;

/// Keeps the pictures as the settings want them.
pub fn follow(state: AppState, handles: AppHandles) {
    let wanted = Memo::new(move |_| {
        let theme = Theme {
            over_picture: true,
            ..state.theme()
        };
        (state.settings.with(AppSettings::backdrop_now), theme)
    });
    {
        let handles = handles.clone();
        Effect::new(move |_| {
            let (backdrop, theme) = wanted.get();
            if backdrop.scene == Scene::None {
                state.backdrop.set(None);
                return;
            }
            handles.ask(
                "backdrop",
                move || backdrop::prepare(backdrop, theme),
                move |picture| {
                    if wanted.get_untracked() != (backdrop, theme) {
                        return;
                    }
                    match picture {
                        Ok(picture) => state.backdrop.set(picture),
                        Err(problem) => {
                            state.backdrop_problem.set(problem);
                            state.backdrop.set(None);
                        }
                    }
                },
            );
        });
    }
    let material = Memo::new(move |_| state.settings.with(|settings| settings.board.material));
    {
        let handles = handles.clone();
        Effect::new(move |_| {
            material.track();
            make_material(state, &handles, material);
        });
    }
    let ground = Memo::new(move |_| {
        let (ground, edition) = state
            .settings
            .with(|settings| (settings.board.ground, settings.board.ground_edition));
        (ground == Ground::Own).then_some(edition)
    });
    {
        let handles = handles.clone();
        Effect::new(move |_| {
            if ground.get().is_none() {
                board_art::set_ground(None);
                return;
            }
            handles.ask("board picture", backdrop::board_ground, move |picture| {
                match picture {
                    Ok(picture) => board_art::set_ground(Some(picture)),
                    Err(problem) => state.backdrop_problem.set(problem),
                }
                redraw_boards(state);
            });
        });
    }
    // The boards to choose from are seen only there.
    let offered = Memo::new(move |_| {
        state.show_options.get() && state.options_tab.get() == OptionsTab::Board
    });
    Effect::new(move |_| {
        if offered.get() {
            handles.ask("board samples", board_art::make_samples, move |new| {
                if new {
                    redraw_boards(state);
                }
            });
        }
    });
}

/// Makes the material that is chosen. When another one is chosen meanwhile, the two can be ready
/// in either order, so the one that is wanted now is looked at once more.
fn make_material(state: AppState, handles: &AppHandles, chosen: Memo<Material>) {
    let material = chosen.get_untracked();
    if !board_art::is_missing(material) {
        return;
    }
    let then = handles.clone();
    let work = move || board_art::use_material(material).is_some();
    handles.ask("board material", work, move |_| {
        redraw_boards(state);
        if chosen.get_untracked() != material {
            make_material(state, &then, chosen);
        }
    });
}

/// The boards read how they look from the settings.
fn redraw_boards(state: AppState) {
    state.settings.update(|_| ());
}

/// The picture that covers the window, behind everything.
pub fn view(state: AppState) -> impl IntoView {
    // The renderer makes room for a large picture when it has seen it once, and draws it in the
    // frame after that.
    let seen = RwSignal::new(0u64);
    Effect::new(move |_| {
        let id = state
            .backdrop
            .with(|picture| picture.as_ref().map(|picture| picture.id));
        if let Some(id) = id {
            Timer::next_frame(move || {
                Timer::next_frame(move || seen.set(id + 1));
            });
        }
    });
    Canvas::new(move |cx, size| {
        seen.get();
        let page = theme::palette(state.theme()).bg;
        cx.fill(&size.to_rect(), theme::rgba(page), 0.0);
        state.backdrop.with(|picture| {
            if let Some(picture) = picture {
                let own = (f64::from(picture.wide), f64::from(picture.high));
                svg_cache::draw_texture(cx, picture, covering(own, size));
            }
        });
    })
    .style(move |s| {
        let none = !state.theme().over_picture;
        s.absolute()
            .size_full()
            .pointer_events_none()
            .apply_if(none, |s| s.display(Display::None))
    })
}

/// The place of a picture that fills `size` and keeps its shape.
fn covering((wide, high): (f64, f64), size: Size) -> Rect {
    let scale = (size.width / wide).max(size.height / high);
    let drawn = Size::new(wide * scale, high * scale);
    let corner = ((size - drawn) / 2.0).to_vec2().to_point();
    Rect::from_origin_size(corner, drawn)
}

fn change(state: AppState, patch: impl Fn(&mut Backdrop)) {
    state.backdrop_problem.set(String::new());
    actions::update_settings(state, |settings| patch(&mut settings.backdrop));
}

/// Asks for a picture and puts it behind the app or the board.
fn choose(state: AppState, handles: &AppHandles, place: Place) {
    files::pick_picture(state, handles, place, move |settings| {
        place.show(settings);
        if matches!(place, Place::App) {
            settings.wear_own_look();
        }
    });
}

/// The button that asks for a picture, and what went wrong with the last one.
pub fn own_picture(state: AppState, handles: &AppHandles, place: Place) -> impl IntoView + use<> {
    let handles = handles.clone();
    Stack::vertical()
        .children((
            widgets::button_row(vec![
                widgets::ghost_button(state, "Choose a picture…", move || {
                    choose(state, &handles, place);
                })
                .into_any(),
            ]),
            widgets::only_when(
                widgets::quiet(state, move || state.backdrop_problem.get()),
                move || state.backdrop_problem.with(|problem| !problem.is_empty()),
            ),
        ))
        .style(|s| s.width_full().row_gap(6.0))
}

/// What can be set for the picture behind the app.
pub fn rows(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let now = move || state.settings.with(AppSettings::backdrop_now);
    let shown = move || now().scene != Scene::None;
    let choose_own = handles.clone();
    let scenes = widgets::segments_below(
        state,
        "Behind the pages",
        move || now().scene,
        Scene::ALL,
        move |scene| {
            if scene == Scene::Own && !Place::App.file().exists() {
                choose(state, &choose_own, Place::App);
            } else {
                actions::update_settings(state, |settings| {
                    settings.backdrop.scene = scene;
                    settings.wear_own_look();
                });
            }
        },
    );
    let strength = widgets::stepper_row_by(
        state,
        "Strength",
        |now| format!("{now} %"),
        move || now().strength,
        move |value| change(state, |backdrop| backdrop.strength = value),
        |now, up| if up { now + 10 } else { now - 10 },
        STRENGTH.0,
        STRENGTH.1,
    );
    let blur = widgets::segments_row(
        state,
        "Blur",
        move || now().blur,
        Blur::ALL,
        move |blur| change(state, |backdrop| backdrop.blur = blur),
    );
    Stack::vertical()
        .children((
            scenes,
            widgets::only_when(
                Stack::vertical()
                    .children((strength, blur))
                    .style(|s| s.width_full().row_gap(10.0)),
                shown,
            ),
            own_picture(state, handles, Place::App),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .row_gap(10.0)
                .flex_wrap(FlexWrap::NoWrap)
        })
}

#[cfg(test)]
mod tests {
    use floem::kurbo::Point;

    use super::*;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn a_picture_covers_the_window_in_every_shape() {
        for size in [Size::new(1600.0, 900.0), Size::new(360.0, 740.0)] {
            let place = covering((1280.0, 800.0), size);
            assert!(place.x0 <= 0.0 && place.y0 <= 0.0);
            assert!(place.x1 >= size.width - 0.01 && place.y1 >= size.height - 0.01);
            assert!((place.width() / place.height() - 1.6).abs() < 1e-6);
        }
    }

    #[test]
    fn a_scene_comes_and_goes_and_is_kept() {
        let mut app = TestApp::open();
        assert!(app.state.backdrop.with_untracked(Option::is_none));
        app.state.show_options.set(true);
        app.state.options_tab.set(OptionsTab::Look);
        app.settle();
        assert!(!app.shows("Strength"));
        let middle = Point::new(720.0, 450.0);
        app.scroll_to(middle, "Dunes");
        app.click("Dunes");
        assert!(app.state.backdrop.with_untracked(Option::is_some));
        assert!(app.state.theme().over_picture);
        assert_eq!(app.saved_settings().backdrop.scene, Scene::Dunes);
        app.scroll_to(middle, "Strength");
        let first = app
            .state
            .backdrop
            .with_untracked(|picture| picture.as_ref().map(|one| one.id));
        app.click("Soft");
        let second = app
            .state
            .backdrop
            .with_untracked(|picture| picture.as_ref().map(|one| one.id));
        assert_ne!(first, second);
        change(app.state, |backdrop| backdrop.scene = Scene::None);
        app.settle();
        assert!(!app.state.theme().over_picture);
    }

    #[test]
    fn a_missing_picture_says_so() {
        let mut app = TestApp::open();
        actions::update_settings(app.state, |settings| settings.backdrop.scene = Scene::Own);
        app.settle();
        assert!(app.state.backdrop.with_untracked(Option::is_none));
        let problem = app.state.backdrop_problem.get_untracked();
        assert!(
            problem.starts_with("The picture cannot be read"),
            "{problem}"
        );
    }

    #[test]
    fn a_ready_board_changes_only_the_board() {
        let mut app = TestApp::open();
        app.state.show_options.set(true);
        app.state.options_tab.set(OptionsTab::Board);
        actions::update_settings(app.state, |settings| settings.board.piece_percent = 85);
        app.settle();
        app.click("Walnut");
        let look = app.state.settings.with_untracked(|settings| settings.board);
        assert_eq!(look.piece_percent, 85);
        assert!(crate::app_core::board_look::DESIGNS[0].is(&look));
        assert!(board_art::made(look.material, 200.0).is_some());
    }
}
