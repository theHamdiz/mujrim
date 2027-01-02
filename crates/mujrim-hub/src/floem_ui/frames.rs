//! Work that goes with the pictures of the screen: once for each one, at the rate the screen has,
//! and not at all while the window is hidden.

use std::time::{Duration, Instant};

use floem::prelude::*;

/// The clock of a test does not follow the time. It gives a window 60 frames a second.
const TEST_FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// Calls `step` at each frame of this window with the time since the one before, until it returns
/// false. The first call comes with no time, so that what moves is seen where it begins.
pub fn each(step: impl FnMut(Duration) -> bool + 'static) {
    next(step, None);
}

fn next(mut step: impl FnMut(Duration) -> bool + 'static, last: Option<Instant>) {
    Timer::next_frame(move || {
        let now = Instant::now();
        let passed = match last {
            None => Duration::ZERO,
            Some(_) if cfg!(test) => TEST_FRAME,
            Some(last) => now - last,
        };
        if step(passed) {
            next(step, Some(now));
        }
    });
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::app_core::motion::Motion;
    use crate::app_core::settings::Screen;
    use crate::floem_ui::harness::TestApp;
    use crate::floem_ui::state::AppState;
    use crate::floem_ui::{actions, engine};

    #[test]
    fn steps_come_with_the_frames_and_end_when_told() {
        let mut app = TestApp::open();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let steps = seen.clone();
        each(move |passed| {
            steps.borrow_mut().push(passed);
            steps.borrow().len() < 4
        });
        app.window.advance_clock(Duration::from_secs(1));
        assert_eq!(
            *seen.borrow(),
            [Duration::ZERO, TEST_FRAME, TEST_FRAME, TEST_FRAME]
        );
    }

    #[test]
    fn what_moves_is_drawn_once_a_frame() {
        let mut app = TestApp::open();
        app.window.advance_clock(Duration::from_secs(2));
        app.window.counts();
        app.state
            .home_opens
            .start(app.state, Duration::from_millis(500));
        app.state.screen.set(Screen::Home);
        app.window.advance_clock(Duration::from_secs(1));
        let paints = app.window.counts().paints;
        assert!((30..=48).contains(&paints), "{paints} pictures");
    }

    /// Nothing else on the screen may have to change for the board to be drawn.
    #[test]
    fn a_board_is_drawn_for_as_long_as_it_moves() {
        let mut app = TestApp::open();
        app.start_unchecked();
        let play = app.state.on(Screen::Play);
        app.window.advance_clock(Duration::from_secs(3));
        for begin in [actions::flip_board as fn(AppState), |state| {
            let (square, from) = (types::Square::E2, (3.0, 3.0));
            engine::begin_motion(state, Motion::Back { square, from });
        }] {
            app.window.counts();
            begin(play);
            let mut drawn = 0;
            loop {
                app.window.advance_clock(TEST_FRAME);
                let counts = app.window.counts();
                let moves = !play.board.motions.with_untracked(Vec::is_empty);
                assert!(!moves || counts.paints > 0, "frame {drawn} was not drawn");
                if !moves {
                    break;
                }
                drawn += 1;
            }
            assert!(drawn >= 10, "{drawn} frames");
        }
    }

    #[test]
    fn a_piece_breathes_for_as_long_as_it_is_held() {
        let mut app = TestApp::open();
        app.start_unchecked();
        app.window.advance_clock(Duration::from_secs(3));
        let play = app.state.on(Screen::Play).board;
        let (from, to) = (app.square("e2"), app.square("e4"));
        app.window.pointer_down(from.x, from.y);
        app.window.counts();
        app.window.advance_clock(Duration::from_secs(1));
        assert!(
            app.window.counts().paints >= 30,
            "it breathes where it stands"
        );
        assert!(
            play.held_for
                .get_untracked()
                .is_some_and(|millis| millis > 800.0)
        );
        app.window.pointer_move(to.x, to.y);
        app.window.advance_clock(Duration::from_millis(200));
        assert!(play.pointer.get_untracked().is_some());
        app.window.pointer_up(to.x, to.y);
        app.window.advance_clock(Duration::from_secs(3));
        assert_eq!(play.held_for.get_untracked(), None);
        assert_eq!(play.move_log.get_untracked().len(), 1);
    }

    /// `cargo test --profile release-test -p mujrim-hub frame_times -- --ignored --nocapture`
    #[test]
    #[ignore = "measures"]
    fn frame_times() {
        let mut app = TestApp::open();
        app.start_unchecked();
        app.window.advance_clock(Duration::from_secs(1));
        for screen in Screen::ALL {
            app.state.screen.set(screen);
            let start = Instant::now();
            app.window.advance_clock(TEST_FRAME);
            let took = start.elapsed().as_secs_f64() * 1e3;
            println!("{screen:?} is made in {took:.3} ms");
            app.window.advance_clock(Duration::from_secs(1));
        }
        let mut measure = |name: &str, begin: &dyn Fn(&TestApp, usize)| {
            let (mut times, mut all) = (Vec::new(), Duration::ZERO);
            let mut first = Vec::new();
            let mut work = [0, 0, 0, 0];
            for round in 0..40 {
                begin(&app, round);
                // What is new is built and styled in the first frame, whatever moves after it.
                let start = Instant::now();
                app.window.advance_clock(TEST_FRAME);
                first.push(start.elapsed());
                app.window.counts();
                for _ in 1..30 {
                    let start = Instant::now();
                    app.window.advance_clock(TEST_FRAME);
                    let counts = app.window.counts();
                    work[0] += counts.effect_runs;
                    work[1] += counts.restyles;
                    work[2] += counts.layouts;
                    work[3] += counts.paints;
                    if counts.paints > 0 {
                        times.push(start.elapsed());
                        all += start.elapsed();
                    }
                }
            }
            times.sort();
            first.sort();
            let of = |count: u64| count as f64 / times.len() as f64;
            println!(
                "{name:<14} a frame: {:.1} effects, {:.1} styles, {:.1} layouts, {:.1} paints",
                of(work[0]),
                of(work[1]),
                of(work[2]),
                of(work[3])
            );
            println!(
                "{name:<14} the first  half {:.3}  worst {:.3} ms",
                first[first.len() / 2].as_secs_f64() * 1e3,
                first[first.len() - 1].as_secs_f64() * 1e3
            );
            let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1e3;
            println!(
                "{name:<14} {:>5} frames  mean {:.3}  half {:.3}  99 % {:.3}  worst {:.3} ms",
                times.len(),
                all.as_secs_f64() * 1e3 / times.len() as f64,
                at(50),
                at(99),
                at(100)
            );
        };
        measure("pages", &|app, round| {
            app.state.screen.set(Screen::ALL[round % Screen::ALL.len()]);
        });
        measure("board", &|app, _| {
            app.state.screen.set(Screen::Play);
            actions::flip_board(app.state.on(Screen::Play));
        });
        measure("options", &|app, round| {
            app.state.show_options.set(round % 2 == 0);
        });
    }

    /// A page that was open before is there already. Coming back to it styles what was chosen and
    /// what slides, and not each of its hundreds of controls.
    #[test]
    fn coming_back_to_a_page_is_little_work() {
        let mut app = TestApp::open();
        let mut visit = |screen| {
            app.state.screen.set(screen);
            app.window.counts();
            app.window.advance_clock(TEST_FRAME);
            let first = app.window.counts();
            app.settle();
            (first, app.window.counts())
        };
        for screen in Screen::ALL {
            visit(screen);
        }
        for screen in Screen::ALL {
            let (first, rest) = visit(screen);
            assert!(first.restyles <= 360, "{screen:?}: {first:?}");
            assert!(rest.restyles <= 230, "{screen:?}: {rest:?}");
            assert!(rest.layouts == 0, "{screen:?}: {rest:?}");
        }
    }

    /// A page that slides in is moved, not styled anew with all it holds.
    #[test]
    fn a_moving_page_leaves_its_contents_alone() {
        let mut app = TestApp::open();
        for screen in Screen::ALL {
            app.state.screen.set(screen);
            for _ in 0..3 {
                app.window.advance_clock(TEST_FRAME);
            }
            app.window.counts();
            app.window.advance_clock(TEST_FRAME);
            let counts = app.window.counts();
            assert!(counts.restyles <= 40, "{screen:?}: {counts:?}");
            app.settle();
        }
    }

    #[test]
    fn a_window_at_rest_does_nothing() {
        let mut app = TestApp::open();
        for screen in Screen::ALL {
            app.state.screen.set(screen);
            app.settle();
            app.window.advance_clock(Duration::from_secs(3));
            app.window.counts();
            app.window.advance_clock(Duration::from_secs(2));
            let work = app.window.counts();
            assert_eq!(work, Default::default(), "{screen:?}");
        }
    }
}
