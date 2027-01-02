//! Work that waits a moment, so that many requests for it are done at once.

use std::time::Duration;

use floem::prelude::*;

#[derive(Clone, Copy)]
pub struct Soon {
    waits: RwSignal<bool>,
}

impl Soon {
    pub fn new() -> Self {
        Self {
            waits: RwSignal::new(false),
        }
    }

    /// Does `work` after `pause`. Until then it covers whatever else is asked for.
    pub fn ask(self, pause: Duration, work: impl FnOnce() + 'static) {
        if self.waits.get_untracked() {
            return;
        }
        self.waits.set(true);
        Timer::after(pause, move || {
            if self.take() {
                work();
            }
        });
    }

    /// Takes the waiting work away, for somebody who does it now or not at all. `false` when
    /// there was none.
    pub fn take(self) -> bool {
        let waited = self.waits.get_untracked();
        if waited {
            self.waits.set(false);
        }
        waited
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn many_requests_are_done_once() {
        const PAUSE: Duration = Duration::from_secs(1);
        let mut app = TestApp::open();
        let (soon, done) = (Soon::new(), RwSignal::new(0));
        let ask = || soon.ask(PAUSE, move || done.update(|times| *times += 1));
        (0..5).for_each(|_| ask());
        assert_eq!(done.get_untracked(), 0);
        app.window.advance_clock(PAUSE);
        assert_eq!(done.get_untracked(), 1);
        ask();
        assert!(soon.take() && !soon.take());
        app.window.advance_clock(PAUSE);
        assert_eq!(done.get_untracked(), 1, "somebody else did it");
    }
}
