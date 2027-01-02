use std::time::Duration;

use adapter::Limits;

use crate::tuning as t;

/// Thousandths as a factor.
fn part(thousandths: i32) -> f64 {
    f64::from(thousandths) / 1_000.0
}

/// The last part of a clock, which is touched only a little with each move. A game
/// is lost when a busy machine takes longer than what is left.
const CUSHION: Duration = Duration::from_millis(100);

/// How long to think about one move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Budget {
    /// Stop between iterations around here, sooner or later as the search goes.
    usual: Option<Duration>,
    /// Never think longer than this.
    most: Option<Duration>,
    /// The clock runs by a microsecond with every node.
    counts_nodes: bool,
}

impl Budget {
    pub const UNLIMITED: Self = Self {
        usual: None,
        most: None,
        counts_nodes: false,
    };

    pub fn new(limits: &Limits, side: usize) -> Self {
        Self::with_cushion(limits, side, CUSHION)
    }

    fn with_cushion(limits: &Limits, side: usize, cushion: Duration) -> Self {
        if limits.until_stopped {
            return Self::UNLIMITED;
        }
        if let Some(time) = limits.move_time {
            let most = time
                .saturating_sub(limits.overhead)
                .max(Duration::from_millis(1));
            return Self {
                usual: None,
                most: Some(most),
                counts_nodes: false,
            };
        }
        let Some(clock) = [limits.white, limits.black][side & 1] else {
            return Self::UNLIMITED;
        };
        let left = clock
            .remaining
            .saturating_sub(limits.overhead)
            .max(Duration::from_millis(1));
        let free = left.saturating_sub(cushion);
        // Some of the rest stays on the clock as well.
        let (share, ceiling, reserve) = match limits.moves_to_go {
            Some(moves) => {
                let moves = f64::from(moves.clamp(1, 40));
                (0.95 / moves, (3.5 / moves).min(0.85), 0.1)
            }
            None => (part(t::time_share()), part(t::time_ceiling()), 0.3),
        };
        let usual = free.mul_f64(share) + clock.increment.mul_f64(part(t::time_increment()));
        let most = free.mul_f64(ceiling) + clock.increment.mul_f64(part(t::time_increment()));
        // With an increment the clock recovers, as a quarter is less than that.
        let all = free.mul_f64(1.0 - reserve) + (left - free) / 4;
        Self {
            usual: Some(usual.min(all)),
            most: Some(most.min(all)),
            counts_nodes: false,
        }
    }

    /// A clock that is counted in nodes, for games that can be repeated.
    #[cfg(any(test, feature = "tune"))]
    pub fn in_nodes(left: u64, increment: u64) -> Self {
        let clock = adapter::Clock {
            remaining: Duration::from_micros(left),
            increment: Duration::from_micros(increment),
        };
        let limits = Limits {
            white: Some(clock),
            overhead: Duration::from_millis(2),
            ..Limits::default()
        };
        Self {
            counts_nodes: true,
            ..Self::with_cushion(&limits, 0, Duration::ZERO)
        }
    }

    /// The same with a part of the time.
    pub fn scaled(self, part: f64) -> Self {
        let scale = |time: Option<Duration>| time.map(|time| time.mul_f64(part));
        Self {
            usual: scale(self.usual),
            most: scale(self.most),
            counts_nodes: self.counts_nodes,
        }
    }

    /// The time to spend on a move that needs no special care.
    pub fn usual(&self) -> Option<Duration> {
        self.usual.or(self.most)
    }

    pub fn counts_nodes(&self) -> bool {
        self.counts_nodes
    }

    pub fn is_timed(&self) -> bool {
        self.usual.is_some()
    }

    pub fn exhausted(&self, spent: Duration) -> bool {
        self.most.is_some_and(|most| spent >= most)
    }

    /// Whether to stop after a finished iteration. `effort` is the share of nodes
    /// spent on the best move, `settled_for` how many iterations it has been best,
    /// `drop` how much the score fell since the last one, `falling` since the last
    /// move of the game.
    pub fn enough(
        &self,
        spent: Duration,
        depth: i32,
        effort: f64,
        settled_for: i32,
        drop: i32,
        falling: i32,
    ) -> bool {
        let Some(usual) = self.usual else {
            return false;
        };
        let mut scale = 1.0;
        if depth >= 7 {
            scale *= (part(t::time_effort()) - effort) * part(t::time_effort_share());
            scale *= part(t::time_unsettled() - t::time_settled() * settled_for.min(9));
            scale *= (1.0 + f64::from(drop) / 100.0 * part(t::time_drop()))
                .clamp(0.85, part(t::time_drop_most()));
            scale *= (1.0 + f64::from(falling) / 100.0 * part(t::time_falling())).clamp(0.7, 1.6);
        }
        spent.as_secs_f64() >= usual.as_secs_f64() * scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(text: &str) -> Budget {
        Budget::new(&Limits::parse(text.split_whitespace()), 0)
    }

    #[test]
    fn the_clock_is_never_overrun() {
        for remaining in [1u64, 5, 11, 50, 400, 10_000, 600_000] {
            for rest in [
                "",
                "winc 5000",
                "movestogo 1",
                "movestogo 1 winc 9000",
                "movestogo 40",
            ] {
                let budget = budget(&format!("wtime {remaining} btime 1 {rest}"));
                let most = budget.most.unwrap();
                assert!(most <= Duration::from_millis(remaining.saturating_sub(10).max(1)));
                assert!(budget.usual.unwrap() <= Duration::from_millis(remaining.max(1)));
            }
        }
    }

    #[test]
    fn a_slow_interface_and_an_almost_empty_clock_leave_a_reserve() {
        let mut limits = Limits::parse("wtime 400 btime 400 winc 100".split_whitespace());
        limits.overhead = Duration::from_millis(150);
        let most = Budget::new(&limits, 0).most.unwrap();
        assert!(most <= Duration::from_millis(175), "{most:?}");
        let most = budget("wtime 110 btime 110 winc 100").most.unwrap();
        assert!(most <= Duration::from_millis(70), "{most:?}");
    }

    #[test]
    fn a_long_game_never_empties_the_clock() {
        for increment in [30, 100, 1_000] {
            let mut left = 3_000.0;
            for _ in 0..400 {
                let clock = format!("wtime {} btime 1 winc {increment}", left as u64);
                // Every move takes all it may.
                left -= budget(&clock).most.unwrap().as_secs_f64() * 1_000.0;
                assert!(left >= 70.0, "{left} ms with {increment} ms a move");
                left += f64::from(increment);
            }
        }
    }

    #[test]
    fn a_clock_in_nodes_is_kept() {
        for left in [3_000, 40_000, 2_000_000] {
            let budget = Budget::in_nodes(left, 20_000);
            assert!(budget.counts_nodes());
            // The search looks at it every 1,024 nodes.
            assert!(budget.most.unwrap() < Duration::from_micros(left - 1_024));
        }
    }

    #[test]
    fn an_easy_move_takes_less_time_than_a_hard_one() {
        let budget = budget("wtime 60000 btime 60000");
        let spent = budget.usual.unwrap();
        assert!(budget.enough(spent, 12, 0.95, 9, 0, 0));
        assert!(!budget.enough(spent, 12, 0.3, 0, 60, 60));
    }

    #[test]
    fn analysis_has_no_time_limit() {
        for text in [
            "infinite",
            "depth 9",
            "nodes 100",
            "infinite wtime 10 btime 10",
        ] {
            assert_eq!(budget(text), Budget::UNLIMITED);
        }
    }
}
