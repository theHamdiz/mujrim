//! Motion of the interface itself: pages and dialogs that arrive, and values that move to where
//! they belong. Each runs on a clock of its own, which stands still when nothing moves.

use std::time::Duration;

use floem::kurbo::Rect;
use floem::prelude::*;

use crate::app_core::settings::Screen;

use super::frames;
use super::state::AppState;
use super::theme;

/// How far a page comes up when it arrives.
const RISE_PX: f64 = 12.0;

/// Goes from 0 to 1 each time it is started.
#[derive(Clone, Copy)]
pub struct Passage {
    part: RwSignal<f64>,
    /// Counts the starts, so that an earlier one ends when the next begins.
    round: RwSignal<u64>,
}

impl Passage {
    pub fn new() -> Self {
        Self {
            part: RwSignal::new(1.0),
            round: RwSignal::new(0),
        }
    }

    /// How much of the way is done.
    pub fn part(self) -> f64 {
        self.part.get()
    }

    /// Starts from 0. Nothing moves when the app is not to be animated.
    pub fn start(self, state: AppState, lasts: Duration) {
        let round = self.round.get_untracked() + 1;
        self.round.set(round);
        if !state.settings.with_untracked(|settings| settings.ui_motion) {
            self.part.set(1.0);
            return;
        }
        self.part.set(0.0);
        let mut gone = Duration::ZERO;
        frames::each(move |passed| {
            if self.round.try_get_untracked() != Some(round) {
                return false;
            }
            gone += passed;
            let part = (gone.as_secs_f64() / lasts.as_secs_f64()).min(1.0);
            self.part.set(part);
            part < 1.0
        });
    }
}

/// Fast at first and slow at the end, as something that comes to rest.
pub fn settling(part: f64) -> f64 {
    1.0 - (1.0 - part.clamp(0.0, 1.0)).powi(3)
}

/// The part of a view that is the `place`th of several to arrive, when `part` of the time for all
/// of them is over.
pub fn in_turn(part: f64, place: usize) -> f64 {
    settling((part - 0.1 * place as f64) / 0.6)
}

/// The parts of the home page come up one after the other each time it is opened.
pub fn opens_home(state: AppState) {
    Effect::new(move |_| {
        if state.screen.get() == Screen::Home {
            state.home_opens.start(state, Duration::from_millis(650));
        }
    });
}

/// Lets `view` arrive each time `what` changes: it comes up a little out of the colour behind it.
/// Its top is in sight then, however far down the one before it was read.
pub fn arrives<T: PartialEq + 'static>(
    state: AppState,
    what: impl Fn() -> T + 'static,
    view: impl IntoView + 'static,
) -> Stack {
    let passage = Passage::new();
    let view = view.into_view();
    let id = view.id();
    Effect::new(move |before: Option<T>| {
        let now = what();
        if before.is_some_and(|before| before != now) {
            passage.start(state, theme::APPEAR);
            id.scroll_to(Some(Rect::new(0.0, 0.0, 1.0, 1.0)));
        }
        now
    });
    let view = view.style(move |s| s.translate_y(risen(passage.part())));
    // Over a picture there is no colour to come out of.
    let dense = move || {
        if state.theme().over_picture {
            0.0
        } else {
            1.0 - settling(passage.part())
        }
    };
    Stack::new().children((view, cover(state, dense)))
}

/// How far below its place something is that arrives. Letters stand on whole pixels.
pub fn risen(part: f64) -> f64 {
    (RISE_PX * (1.0 - settling(part))).round()
}

/// The colour of the page over everything beside it, `dense` from 0 to 1. Floem does not fade
/// views, so they come out of this instead.
pub fn cover(state: AppState, dense: impl Fn() -> f64 + 'static) -> impl IntoView {
    Empty::new().style(move |s| {
        let pal = theme::palette(state.theme());
        s.absolute()
            .inset(0.0)
            .pointer_events_none()
            .background(theme::rgba(pal.bg).with_alpha(dense() as f32))
    })
}

/// Follows `target` smoothly instead of jumping to it.
pub fn follows(
    state: AppState,
    lasts: Duration,
    target: impl Fn() -> f64 + 'static,
) -> impl Fn() -> f64 + Copy + 'static {
    let passage = Passage::new();
    let way = RwSignal::new((0.0, 0.0));
    let now = move || {
        let (from, to) = way.get();
        from + (to - from) * settling(passage.part())
    };
    Effect::new(move |before: Option<f64>| {
        let to = target();
        match before {
            Some(before) if before != to => {
                let from = Effect::untrack(now);
                way.set((from, to));
                passage.start(state, lasts);
            }
            Some(_) => {}
            None => way.set((to, to)),
        }
        to
    });
    now
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn a_passage_ends_at_one_and_rests() {
        assert_eq!((settling(0.0), settling(1.0)), (0.0, 1.0));
        assert_eq!((risen(0.0), risen(1.0)), (RISE_PX, 0.0));
        for place in 0..5 {
            assert_eq!((in_turn(0.0, place), in_turn(1.0, place)), (0.0, 1.0));
        }
        assert!(in_turn(0.3, 0) > in_turn(0.3, 1));
        let mut app = TestApp::open();
        let passage = Passage::new();
        assert_eq!(passage.part(), 1.0);
        passage.start(app.state, Duration::from_millis(200));
        assert_eq!(passage.part(), 0.0);
        app.settle();
        assert_eq!(passage.part(), 1.0);
    }

    #[test]
    fn a_value_moves_to_its_target_and_arrives_exactly() {
        let mut app = TestApp::open();
        let target = RwSignal::new(0.25);
        let value = follows(app.state, Duration::from_millis(300), move || target.get());
        assert_eq!(value(), 0.25);
        target.set(0.75);
        assert_eq!(value(), 0.25);
        app.settle();
        assert_eq!(value(), 0.75);
    }

    #[test]
    fn nothing_moves_when_that_is_switched_off() {
        let app = TestApp::open();
        app.state
            .settings
            .update(|settings| settings.ui_motion = false);
        let target = RwSignal::new(1.0);
        let value = follows(app.state, Duration::from_secs(1), move || target.get());
        target.set(3.0);
        assert_eq!(value(), 3.0);
    }
}
