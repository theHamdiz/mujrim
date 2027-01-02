//! Fits the points of the hand-written evaluation to scored positions.
//!
//! The evaluation says which of its rules apply to a position and how often. A
//! gradient descent finds the points with which that comes closest to the scores
//! of the teacher, and writes them as the source of `mujrim-hce`.

use std::fmt::Write;

use hce::evaluation::{phase, share, trace};
use hce::terms::{self, ALL, COUNT, SHARES};
use hce::weights::{SHARE, WEIGHTS};
use position::{Color, Kind};

use crate::model::{expectation, target};
use crate::record::Record;

const BATCH: usize = 1 << 17;
/// Positions that only measure the error.
const MEASURED: usize = 1 << 20;

/// All numbers that are fitted: points for the middlegame, for the endgame, and
/// the shares of an endgame advantage.
struct Values(Vec<f32>);

const ENDGAME: usize = COUNT;
const SHARED: usize = 2 * COUNT;
const SIZE: usize = SHARED + SHARES;
/// A little over one, since the points are fitted to all kinds of endings at once.
const MOST_SHARE: f32 = 1.5;

/// One position as the evaluation sees it.
struct Seen {
    counts: Vec<(u16, i16)>,
    /// 1 at the start of a game and 0 in a pawn ending.
    phase: f32,
    shares: [usize; 2],
    wanted: f32,
}

impl Seen {
    fn new(record: &Record, result_share: f32) -> Self {
        let position = record.position();
        let wanted = target(record, result_share);
        Self {
            counts: trace(&position),
            phase: phase(&position) as f32 / 64.0,
            shares: Color::ALL.map(|side| SHARED + share(&position, side)),
            wanted: if position.side() == Color::White {
                wanted
            } else {
                1.0 - wanted
            },
        }
    }
}

/// The points of a position before they are put together.
#[derive(Default)]
struct Sums {
    points: [f32; 2],
    /// What White and Black threaten, in the middlegame and in the endgame.
    danger: [[f32; 2]; 2],
    hope: f32,
}

impl Sums {
    fn of(values: &Values, counts: &[(u16, i16)]) -> Self {
        let mut sums = Self::default();
        for &(term, count) in counts {
            let (term, count) = (usize::from(term), f32::from(count));
            let (middle, end) = (values.0[term] * count, values.0[ENDGAME + term] * count);
            if terms::HOPE.contains(&term) {
                sums.hope += end;
            } else if terms::DANGER.contains(&term) {
                let danger = &mut sums.danger[usize::from(count < 0.0)];
                danger[0] += middle * count.signum();
                danger[1] += end * count.signum();
            } else {
                sums.points[0] += middle;
                sums.points[1] += end;
            }
        }
        sums
    }

    fn middle(&self) -> f32 {
        let [white, black] = self
            .danger
            .map(|[danger, _]| danger.max(0.0).powi(2) / 4096.0);
        self.points[0] + white - black
    }

    fn end(&self) -> f32 {
        let [white, black] = self.danger.map(|[_, danger]| danger.max(0.0) / 16.0);
        self.points[1] + white - black
    }
}

impl Values {
    /// Adds the slope of the error to `slope` and returns the error.
    fn learn(&self, seen: &Seen, slope: &mut [f32]) -> f64 {
        let sums = Sums::of(self, &seen.counts);
        let (middle, whole) = (sums.middle(), sums.end());
        let end = whole.signum() * (whole.abs() + sums.hope).max(0.0);
        let shared = seen.shares[usize::from(end < 0.0)];
        let kept = self.0[shared];
        let late = 1.0 - seen.phase;
        let value = middle * seen.phase + end * kept * late;
        let expected = expectation(value);
        let error = expected - seen.wanted;
        let steep = (expectation(value + 1.0) - expectation(value - 1.0)) / 2.0;
        let pull = 2.0 * error * steep;
        let (early, late_pull) = (pull * seen.phase, pull * late);
        let alive = whole.abs() + sums.hope > 0.0;
        let late_end = if alive { late_pull * kept } else { 0.0 };
        for &(term, count) in &seen.counts {
            let (term, count) = (usize::from(term), f32::from(count));
            if terms::HOPE.contains(&term) {
                slope[ENDGAME + term] += late_end * whole.signum() * count;
            } else if terms::DANGER.contains(&term) {
                // `count` is negative for what threatens White.
                let [early_harm, late_harm] = sums.danger[usize::from(count < 0.0)];
                slope[term] += early * count * 2.0 * early_harm.max(0.0) / 4096.0;
                let late = if late_harm > 0.0 { 1.0 / 16.0 } else { 0.0 };
                slope[ENDGAME + term] += late_end * count * late;
            } else {
                slope[term] += early * count;
                slope[ENDGAME + term] += late_end * count;
            }
        }
        slope[shared] += late_pull * end;
        f64::from(error * error)
    }
}

/// Error and slope of many positions, found with several threads.
fn learn(values: &Values, seen: &[Seen], threads: usize) -> (f64, Vec<f32>) {
    let size = seen.len().div_ceil(threads.max(1)).max(1);
    let parts = std::thread::scope(|scope| {
        let work = |part: &[Seen]| {
            let mut slope = vec![0.0; SIZE];
            let error: f64 = part.iter().map(|seen| values.learn(seen, &mut slope)).sum();
            (error, slope)
        };
        let running: Vec<_> = seen
            .chunks(size)
            .map(|part| scope.spawn(move || work(part)))
            .collect();
        let finished = running.into_iter().filter_map(|thread| thread.join().ok());
        finished.collect::<Vec<_>>()
    });
    let mut all = (0.0, vec![0.0; SIZE]);
    for (error, slope) in parts {
        all.0 += error;
        for (sum, value) in all.1.iter_mut().zip(slope) {
            *sum += value;
        }
    }
    all
}

fn see(records: &[Record], result_share: f32, threads: usize) -> Vec<Seen> {
    let size = records.len().div_ceil(threads.max(1)).max(1);
    std::thread::scope(|scope| {
        let work = |part: &[Record]| {
            let seen = part.iter().map(|record| Seen::new(record, result_share));
            seen.collect::<Vec<_>>()
        };
        let running: Vec<_> = records
            .chunks(size)
            .map(|part| scope.spawn(move || work(part)))
            .collect();
        let finished = running.into_iter().filter_map(|thread| thread.join().ok());
        finished.flatten().collect()
    })
}

/// What a fit does. Positions are taken `rounds` times each.
pub struct Plan {
    pub rounds: usize,
    pub threads: usize,
    pub rate: f32,
    pub result_share: f32,
    /// Begins with the material alone and forgets the points there are.
    pub afresh: bool,
}

/// Fits the points and returns them as source text.
pub fn fit(records: &[Record], plan: &Plan, mut report: impl FnMut(&str)) -> String {
    let (measured, used) = records.split_at(MEASURED.min(records.len() / 10));
    let measured = see(measured, plan.result_share, plan.threads);
    let mut values = Values(start(plan.afresh));
    let error = |values: &Values| {
        let (error, _) = learn(values, &measured, plan.threads);
        1e3 * error / measured.len().max(1) as f64
    };
    report(&format!("before: {:.4}", error(&values)));
    // The method is Adam: steps of even size in spite of uneven slopes.
    let (mut mean, mut square) = (vec![0.0_f32; SIZE], vec![0.0_f32; SIZE]);
    let steps = (used.len().div_ceil(BATCH) * plan.rounds).max(1);
    let mut step = 0;
    for round in 1..=plan.rounds {
        for batch in used.chunks(BATCH) {
            let seen = see(batch, plan.result_share, plan.threads);
            let (_, slope) = learn(&values, &seen, plan.threads);
            step += 1;
            let along = step as f32 / steps as f32;
            let rate = plan.rate * (1.0 - along * 0.98);
            let fresh = |decay: f32| 1.0 - decay.powi(step);
            for (index, slope) in slope.iter().enumerate() {
                let slope = slope / seen.len() as f32;
                mean[index] = 0.9 * mean[index] + 0.1 * slope;
                square[index] = 0.999 * square[index] + 0.001 * slope * slope;
                let pace = (square[index] / fresh(0.999)).sqrt() + 1e-9;
                // Shares are near one, points in the hundreds.
                let rate = if index < SHARED { rate } else { rate / 100.0 };
                values.0[index] -= rate * mean[index] / fresh(0.9) / pace;
            }
            for share in &mut values.0[SHARED..] {
                *share = share.clamp(0.0, MOST_SHARE);
            }
        }
        report(&format!("round {round}: {:.4}", error(&values)));
    }
    settle(&mut values);
    report(&format!("settled: {:.4}", error(&values)));
    write(&values)
}

fn start(afresh: bool) -> Vec<f32> {
    let mut values = vec![0.0; SIZE];
    values[SHARED..].fill(1.0);
    if afresh {
        for place in terms::PLACE..terms::PLACE_THEIRS {
            let worth = [90.0, 320.0, 330.0, 500.0, 950.0, 0.0][place / 64 % 6];
            values[place] = worth;
            values[ENDGAME + place] = worth;
        }
        for term in terms::DANGER {
            values[term] = 20.0;
            values[ENDGAME + term] = 20.0;
        }
        return values;
    }
    for (index, [middle, end]) in WEIGHTS.iter().enumerate() {
        values[index] = f32::from(*middle);
        values[ENDGAME + index] = f32::from(*end);
    }
    for (value, share) in values[SHARED..].iter_mut().zip(&SHARE) {
        *value = f32::from(*share) / 64.0;
    }
    values
}

/// Rounds to what the engine stores. Places where no piece can be count nothing.
fn settle(values: &mut Values) {
    for place in 0..terms::PLACE_THEIRS + terms::PLACE_THEIRS - terms::PLACE {
        let (kind, rank) = (Kind::ALL[place / 64 % 6], place % 64 / 8);
        if kind == Kind::Pawn && (rank == 0 || rank == 7) {
            values.0[terms::PLACE + place] = 0.0;
            values.0[ENDGAME + terms::PLACE + place] = 0.0;
        }
    }
    for value in &mut values.0[..SHARED] {
        *value = value.round().clamp(-3000.0, 3000.0);
    }
    for value in &mut values.0[SHARED..] {
        *value = (*value * 64.0).round() / 64.0;
    }
}

fn write(values: &Values) -> String {
    let mut text = String::from(
        "//! The points of every rule for the middlegame and the endgame, in centipawns.\n\
         //! Written by `mujrim-distill rules`; see `terms.rs` for what they stand for.\n\n\
         use crate::terms::{COUNT, SHARES};\n\n\
         #[rustfmt::skip]\npub static WEIGHTS: [[i16; 2]; COUNT] = [\n",
    );
    for &(name, start, size) in ALL {
        let _ = writeln!(text, "    // {name}");
        for row in (start..start + size).collect::<Vec<_>>().chunks(8) {
            let cell =
                |&term: &usize| format!("[{}, {}]", values.0[term], values.0[ENDGAME + term]);
            let cells: Vec<_> = row.iter().map(cell).collect();
            let _ = writeln!(text, "    {},", cells.join(", "));
        }
    }
    text += "];\n\n/// In 64ths.\n#[rustfmt::skip]\npub static SHARE: [i16; SHARES] = [\n";
    for row in values.0[SHARED..].chunks(9) {
        let cells: Vec<_> = row.iter().map(|share| (share * 64.0).to_string()).collect();
        let _ = writeln!(text, "    {},", cells.join(", "));
    }
    text + "];\n"
}

/// The value of a position with other points, for comparing.
#[cfg(test)]
fn value(values: &Values, position: &position::Position) -> f32 {
    let sums = Sums::of(values, &trace(position));
    let (middle, end) = (sums.middle(), sums.end());
    let end = end.signum() * (end.abs() + sums.hope).max(0.0);
    let side = if end < 0.0 {
        Color::Black
    } else {
        Color::White
    };
    let phase = phase(position) as f32 / 64.0;
    let value = middle * phase + end * values.0[SHARED + share(position, side)] * (1.0 - phase);
    if position.side() == Color::White {
        value
    } else {
        -value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binpack::tests::random_game;
    use hce::evaluation::Evaluator;

    fn records() -> Vec<Record> {
        let games = (0..40).flat_map(|seed| random_game(position::STARTPOS, seed));
        games.map(|sample| Record::new(&sample)).collect()
    }

    #[test]
    fn the_fit_and_the_engine_agree_on_a_position() {
        let values = Values(start(false));
        for record in records() {
            let position = record.position();
            let (own, engine) = (value(&values, &position), Evaluator::of(&position));
            // The engine rounds the danger to both kings and the sum of each half.
            assert!((own - engine as f32).abs() < 4.0, "{own} {engine}");
        }
    }

    #[test]
    fn the_slope_is_that_of_the_error() {
        let values = Values(start(false));
        let records = records();
        let seen = Seen::new(&records[records.len() / 2], 0.1);
        let mut slope = vec![0.0; SIZE];
        values.learn(&seen, &mut slope);
        let (term, _) = seen.counts[0];
        for index in [usize::from(term), ENDGAME + usize::from(term)] {
            let near = |by: f32| {
                let mut values = Values(values.0.clone());
                values.0[index] += by;
                values.learn(&seen, &mut vec![0.0; SIZE])
            };
            let expected = (near(4.0) - near(-4.0)) / 8.0;
            let found = f64::from(slope[index]);
            assert!(
                (found - expected).abs() <= 1e-5 + 0.05 * expected.abs(),
                "{found} {expected}"
            );
        }
    }

    #[test]
    fn a_fit_lowers_the_error_and_writes_all_points() {
        let plan = Plan {
            rounds: 4,
            threads: 2,
            rate: 0.5,
            result_share: 0.1,
            afresh: true,
        };
        let mut errors = Vec::new();
        // Random games teach nothing about others, so the error is measured on positions that are
        // learnt as well.
        let records = [records(), records()].concat();
        let text = fit(&records, &plan, |line| {
            errors.push(line.rsplit(' ').next().unwrap().parse::<f64>().unwrap());
        });
        assert!(errors[errors.len() - 2] < errors[0], "{errors:?}");
        let points = text.split("pub static SHARE").next().unwrap();
        let cells = points.lines().filter(|line| line.starts_with("    ["));
        let cells: usize = cells.map(|line| line.matches('[').count()).sum();
        assert_eq!(cells, COUNT);
        assert!(
            ALL.iter()
                .all(|(name, ..)| text.contains(&format!("// {name}\n")))
        );
    }
}
