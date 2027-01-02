//! Plays like a certain person.
//!
//! What they played in a position before is likely to be played again, mistakes included. Elsewhere
//! a few weights say what draws them to a move: how much they see, what they like to move, whether
//! they trade, check or retreat. Both are learned from their games and kept in a small text file.

mod features;
mod fit;
mod learn;
mod speed;

use std::collections::HashMap;
use std::fmt::Write;
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use position::{Move, Position, STARTPOS};

use crate::looker::{Glance, Looker};
use crate::search::Limits;
use features::{DEPTHS, Features, Moment};
use fit::Weights;

pub use learn::command;
pub use speed::Speed;

pub const OPTION: &str = "name Likeness type string default <empty>";

/// The speed at which the person is copied. By itself it follows the clock of the game.
pub const SPEED_OPTION: &str = "name LikenessSpeed type combo default Auto var Auto var bullet var blitz var rapid var classical";

const TITLE: &str = "Mujrim likeness 2";
/// What the looks at one position may cost together.
const NODES: u64 = 60_000;
/// Nobody plays everything that they might. Moves with less than this part of the chance of the
/// likeliest one are left out.
const TOO_RARE: f32 = 0.003;

/// How often something was played at each speed, and last in games that do not say.
type Counts = [u32; Speed::COUNT + 1];
/// What was played in a position, and how often.
type Played = Vec<(u16, Counts)>;

/// How somebody chooses, in all of their games or in those of one speed.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Style {
    weights: Weights,
    /// How many games in a position it takes to trust memory as much as the weights.
    doubt: f32,
    /// What a game of another speed counts, as a part of one of this speed.
    elsewhere: f32,
}

/// What is known about how somebody plays.
#[derive(Debug, Clone, PartialEq)]
pub struct Likeness {
    pub name: String,
    general: Style,
    /// Of the speeds at which they play another chess than elsewhere, as far as the games show it.
    styles: Vec<(Speed, Style)>,
    memory: HashMap<u64, Played>,
}

impl Style {
    fn parse(line: &str) -> Option<Self> {
        let numbers = line.split(' ').map(|one| {
            let number = one.parse().ok();
            number.filter(|number: &f32| number.is_finite())
        });
        let numbers = numbers.collect::<Option<Vec<f32>>>()?;
        let [doubt, elsewhere, weights @ ..] = &*numbers else {
            return None;
        };
        let known = *doubt > 0.0 && (0.0..=1.0).contains(elsewhere);
        known.then_some(Self {
            weights: Weights::try_from(weights).ok()?,
            doubt: *doubt,
            elsewhere: *elsewhere,
        })
    }

    fn to_text(self) -> String {
        let weights = self.weights.map(|weight| format!("{weight:.4}")).join(" ");
        format!("{} {} {weights}", self.doubt, self.elsewhere)
    }

    /// How often a position was met, and how likely each move is in it. `weighed` is what the
    /// weights say about them.
    fn remember(
        &self,
        played: &Played,
        speed: Option<Speed>,
        moves: &[Move],
        weighed: &mut [f32],
    ) -> u32 {
        let times = |mv: &Move| {
            let found = played.iter().find(|(known, _)| *known == mv.bits());
            found.map_or([0; Speed::COUNT + 1], |&(_, times)| times)
        };
        let worth = |times: Counts| {
            let all = times.iter().sum::<u32>() as f32;
            speed.map_or(all, |speed| {
                let here = times[speed as usize] as f32;
                here + self.elsewhere * (all - here)
            })
        };
        let all: f32 = moves.iter().map(|mv| worth(times(mv))).sum();
        for (mv, chance) in moves.iter().zip(weighed) {
            *chance = (worth(times(mv)) + self.doubt * *chance) / (all + self.doubt);
        }
        moves.iter().flat_map(times).sum()
    }
}

impl Likeness {
    fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("{} could not be read: {error}", path.display()))?;
        Self::parse(&text).ok_or_else(|| {
            let name = path.file_stem().unwrap_or(path.as_os_str());
            format!(
                "{} was not made by this version. Make it again from the games",
                name.display()
            )
        })
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let mut next = |start: &str| lines.next()?.strip_prefix(start).map(str::trim);
        next(TITLE)?;
        let name = next("name")?.to_owned();
        // Positions are known by their keys, which could be others in another version.
        (next("start")? == start_key()).then_some(())?;
        let general = Style::parse(next("general")?)?;
        let mut styles = Vec::new();
        loop {
            let line = lines.next()?;
            if line == "memory" {
                break;
            }
            let (speed, style) = line.split_once(' ')?;
            styles.push((Speed::parse(speed)?, Style::parse(style)?));
        }
        let mut memory = HashMap::new();
        for line in lines {
            let (key, moves) = line.split_once(' ')?;
            let played = moves.split(' ').map(|one| {
                let (mv, times) = one.split_once(':')?;
                let mut counts = Counts::default();
                let mut places = counts.iter_mut();
                for number in times.split('.') {
                    *places.next()? = number.parse().ok()?;
                }
                Some((u16::from_str_radix(mv, 16).ok()?, counts))
            });
            let played = played.collect::<Option<Played>>()?;
            memory.insert(u64::from_str_radix(key, 16).ok()?, played);
        }
        Some(Self {
            name,
            general,
            styles,
            memory,
        })
    }

    fn to_text(&self) -> String {
        let mut text = format!(
            "{TITLE}\nname {}\nstart {}\ngeneral {}\n",
            self.name,
            start_key(),
            self.general.to_text()
        );
        for (speed, style) in &self.styles {
            let _ = writeln!(text, "{} {}", speed.word(), style.to_text());
        }
        text += "memory\n";
        let mut memory: Vec<_> = self.memory.iter().collect();
        memory.sort_unstable_by_key(|(key, _)| **key);
        for (key, played) in memory {
            let _ = write!(text, "{key:016x}");
            for (mv, times) in played {
                let _ = write!(text, " {mv:04x}:");
                // Most of them end in nothing.
                let used = times.iter().rposition(|&times| times > 0).unwrap_or(0);
                for (at, times) in times[..=used].iter().enumerate() {
                    let _ = write!(text, "{}{times}", if at > 0 { "." } else { "" });
                }
            }
            text.push('\n');
        }
        text
    }

    /// How they play at this speed, or at the one nearest to it that is known.
    fn style(&self, speed: Option<Speed>) -> &Style {
        let nearest = speed.and_then(|speed| {
            let all = self.styles.iter();
            all.min_by_key(|(known, _)| known.steps_to(speed))
        });
        nearest.map_or(&self.general, |(_, style)| style)
    }

    /// How often this position was met, and how likely each move is in it at this speed.
    fn remember(&self, speed: Option<Speed>, key: u64, moves: &[Move], weighed: &mut [f32]) -> u32 {
        let played = self.memory.get(&key);
        played.map_or(0, |played| {
            let style = self.style(speed);
            style.remember(played, speed, moves, weighed)
        })
    }
}

fn start_key() -> String {
    let key = Position::from_fen(STARTPOS).map_or(0, |start| start.key());
    format!("{key:016x}")
}

/// Takes away what is hardly ever played.
fn without_rare(chances: &mut [f32]) {
    let most = chances.iter().copied().fold(0.0, f32::max);
    for chance in chances.iter_mut() {
        if *chance < TOO_RARE * most {
            *chance = 0.0;
        }
    }
    let sum: f32 = chances.iter().sum();
    chances.iter_mut().for_each(|chance| *chance /= sum);
}

/// A move as the person would choose it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Picked {
    pub mv: Move,
    pub score: i32,
    pub depth: i32,
    /// How likely it was.
    pub chance: f32,
    /// How often they were in this position.
    pub met: u32,
    pub nodes: u64,
}

/// Somebody who plays in the place of a person.
pub struct Double {
    likeness: Likeness,
    looker: Looker,
    /// The speed of this game, once its clock is known.
    pace: Option<Speed>,
    /// The state of a small generator.
    dice: u64,
}

impl Double {
    pub fn open(path: &str) -> Result<Self, String> {
        Self::new(Likeness::read(Path::new(path))?)
    }

    fn new(likeness: Likeness) -> Result<Self, String> {
        Ok(Self {
            likeness,
            looker: Looker::new()?,
            pace: None,
            dice: RandomState::new().hash_one(0) | 1,
        })
    }

    pub fn name(&self) -> &str {
        &self.likeness.name
    }

    pub fn new_game(&mut self) {
        self.pace = None;
    }

    /// Hears the clock before each move. What it says at the first one counts for the game.
    pub fn hear(&mut self, limits: &adapter::Limits, side: usize, made: usize) {
        if made == 0 || self.pace.is_none() {
            self.pace = Speed::of_clock(limits, side, made);
        }
    }

    /// How fast this game is, in a word.
    pub fn pace(&self, wish: Option<Speed>) -> &'static str {
        wish.or(self.pace).map_or("any", Speed::word)
    }

    /// A number from 0 up to 1.
    fn throw(&mut self) -> f32 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        (self.dice >> 40) as f32 / (1_u64 << 24) as f32
    }

    /// `last` is the last move of the side to move, and the answer to it. `wish` is a speed that
    /// counts in place of the one of the clock.
    pub fn choose(
        &mut self,
        position: &Position,
        last: [Move; 2],
        wish: Option<Speed>,
        limits: &Limits,
        stop: &AtomicBool,
    ) -> Option<Picked> {
        let moment = Moment {
            position: *position,
            last,
        };
        let cost = Limits {
            nodes: limits.nodes.min(NODES),
            moves: Vec::new(),
            ..limits.clone()
        };
        let looks = self.looker.look_at(position, DEPTHS, &cost, stop);
        let mut options = moment.options(&looks);
        // As everywhere, a list without a legal move counts for nothing.
        if options.iter().any(|(mv, ..)| limits.moves.contains(mv)) {
            options.retain(|(mv, ..)| limits.moves.contains(mv));
        }
        let moves: Vec<Move> = options.iter().map(|&(mv, ..)| mv).collect();
        let features = options.iter().map(|(_, one, _): &(_, Features, _)| &**one);
        let speed = wish.or(self.pace);
        let mut chances = fit::chances(features, &self.likeness.style(speed).weights);
        let met = self
            .likeness
            .remember(speed, position.key(), &moves, &mut chances);
        without_rare(&mut chances);
        let mut left = self.throw();
        let taken = chances.iter().position(|&chance| {
            left -= chance;
            left < 0.0
        });
        // Rounding can leave a little over.
        let likeliest = || (0..moves.len()).max_by(|&a, &b| chances[a].total_cmp(&chances[b]));
        let at = taken.or_else(likeliest)?;
        let deepest: &Glance = looks
            .iter()
            .rev()
            .find(|look| look.of(moves[at]).is_some())?;
        Some(Picked {
            mv: moves[at],
            score: deepest.of(moves[at])?,
            depth: DEPTHS[DEPTHS.len() - 1].min(limits.depth),
            chance: chances[at],
            met,
            nodes: self.looker.nodes(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::features::COUNT;
    use super::*;

    #[test]
    fn a_file_of_another_version_is_named_without_its_folder() {
        let path = std::env::temp_dir().join(format!("Like Ada {}.likeness", std::process::id()));
        std::fs::write(&path, "another format").expect("a file");
        let error = Likeness::read(&path).expect_err("refused");
        std::fs::remove_file(&path).expect("removed");
        assert!(
            error.starts_with("Like Ada ") && !error.contains(".likeness"),
            "{error}"
        );
    }

    fn likeness() -> Likeness {
        let start = Position::from_fen(STARTPOS).expect("the start");
        let bits = |name| start.parse_move(name).expect("a move").bits();
        let style = |first: f32, elsewhere: f32| {
            let mut weights = [0.0; COUNT];
            weights[0] = first;
            weights[COUNT - 1] = -0.5;
            Style {
                weights,
                doubt: 1.0,
                elsewhere,
            }
        };
        // Everywhere the knight comes first, but in bullet they push the pawn.
        let played = vec![
            (bits("g1f3"), [0, 20, 10, 0, 0]),
            (bits("a2a4"), [9, 0, 0, 0, 1]),
        ];
        Likeness {
            name: "Ada of Turin".to_owned(),
            general: style(1.25, 1.0),
            styles: vec![
                (Speed::Bullet, style(0.5, 0.0)),
                (Speed::Blitz, style(1.5, 0.5)),
            ],
            memory: HashMap::from([(start.key(), played)]),
        }
    }

    #[test]
    fn a_likeness_is_read_as_it_was_written() {
        let text = likeness().to_text();
        assert_eq!(Likeness::parse(&text), Some(likeness()));
        for (from, to) in [
            ("likeness 2", "likeness 1"),
            ("start ", "start 0"),
            ("general 1", "general 0"),
            ("general 1 1 1.25", "general 1 1 NaN"),
            ("general 1 1 1.25", "general 1 1 1 1.25"),
            ("bullet", "hyper"),
            ("blitz 1 0.5", "blitz 1 1.5"),
            (":0.20", ":x"),
            (":0.20.10", ":0.20.10.0.0.1"),
        ] {
            assert!(text.contains(from), "{from}");
            assert_eq!(Likeness::parse(&text.replacen(from, to, 1)), None, "{to}");
        }
    }

    #[test]
    fn the_app_knows_these_files_and_the_option() {
        let app = include_str!("../../../mujrim-protocols/src/likeness.rs");
        assert!(app.contains(&format!("TITLE: &str = {TITLE:?};")));
        assert!(app.contains("SPEED_OPTION: &str = \"LikenessSpeed\";"));
        assert!(SPEED_OPTION.starts_with("name LikenessSpeed "));
    }

    #[test]
    fn what_was_played_before_is_likely_again() {
        let start = Position::from_fen(STARTPOS).expect("the start");
        let legal = start.legal_moves();
        let mut chances = vec![1.0 / legal.len() as f32; legal.len()];
        let met = likeness().remember(None, start.key(), &legal, &mut chances);
        assert_eq!(met, 40);
        assert!((chances.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        let of = |name| {
            let mv = start.parse_move(name).expect("a move");
            chances[legal.iter().position(|one| *one == mv).expect("legal")]
        };
        assert!((of("g1f3") - 30.05 / 41.0).abs() < 1e-5);
        assert!(of("a2a4") > 0.2 && of("e2e4") < 0.02);
        without_rare(&mut chances);
        assert_eq!(chances.iter().filter(|chance| **chance > 0.0).count(), 2);
    }

    #[test]
    fn everybody_has_habits_of_each_speed() {
        let start = Position::from_fen(STARTPOS).expect("the start");
        let legal = start.legal_moves();
        let knight = start.parse_move("g1f3").expect("a move");
        let at = legal.iter().position(|one| *one == knight).expect("legal");
        let chance = |speed| {
            let mut chances = vec![1.0 / legal.len() as f32; legal.len()];
            likeness().remember(speed, start.key(), &legal, &mut chances);
            chances[at]
        };
        assert!(chance(Some(Speed::Bullet)) < 0.01);
        assert!((chance(None) - 30.05 / 41.0).abs() < 1e-5);
        // Twenty here, and half of the ten elsewhere.
        assert!((chance(Some(Speed::Blitz)) - 25.05 / 31.0).abs() < 1e-5);
        let first = |speed| likeness().style(speed).weights[0];
        assert_eq!(first(None), 1.25);
        assert_eq!(first(Some(Speed::Bullet)), 0.5);
        let nearest = first(Some(Speed::Classical));
        assert_eq!(nearest, 1.5, "blitz is nearer than bullet");
    }

    #[test]
    fn the_clock_at_the_start_sets_the_speed_of_a_game() {
        let Ok(mut double) = Double::new(likeness()) else {
            return; // Without the network there is nothing to look with.
        };
        let clock = |seconds| adapter::Limits {
            white: Some(adapter::Clock {
                remaining: Duration::from_secs(seconds),
                increment: Duration::ZERO,
            }),
            ..adapter::Limits::default()
        };
        assert_eq!(double.pace(None), "any");
        double.hear(&clock(600), 0, 0);
        double.hear(&clock(20), 0, 30);
        assert_eq!(double.pace(None), "rapid");
        assert_eq!(double.pace(Some(Speed::Bullet)), "bullet");
        double.hear(&clock(60), 0, 0);
        assert_eq!(double.pace(None), "bullet", "another game");
        double.new_game();
        double.hear(&clock(150), 0, 10);
        assert_eq!(double.pace(None), "blitz", "one that goes on");
    }

    #[test]
    fn a_double_plays_what_the_person_played() {
        let Ok(mut double) = Double::new(likeness()) else {
            return; // Without the network there is nothing to look with.
        };
        let start = Position::from_fen(STARTPOS).expect("the start");
        let stop = AtomicBool::new(false);
        let mut seen = HashMap::<String, u32>::new();
        for _ in 0..60 {
            let limits = Limits {
                nodes: 3_000,
                ..Limits::NONE
            };
            let picked = double.choose(&start, [Move::NONE; 2], None, &limits, &stop);
            let picked = picked.expect("a move");
            assert_eq!(picked.met, 40);
            *seen.entry(picked.mv.to_uci(false)).or_default() += 1;
        }
        assert!(seen["g1f3"] > seen["a2a4"], "{seen:?}");
        // Now and then it plays something new, as people do.
        assert!(seen["g1f3"] + seen["a2a4"] >= 50, "{seen:?}");
        let limits = Limits {
            nodes: 3_000,
            ..Limits::NONE
        };
        let fast = Some(Speed::Bullet);
        let pawns = (0..40).filter(|_| {
            let picked = double.choose(&start, [Move::NONE; 2], fast, &limits, &stop);
            picked.expect("a move").mv.to_uci(false) == "a2a4"
        });
        assert!(pawns.count() > 20);
        let only = Limits {
            moves: vec![start.parse_move("h2h4").expect("a move")],
            nodes: 3_000,
            ..Limits::NONE
        };
        let picked = double.choose(&start, [Move::NONE; 2], None, &only, &stop);
        assert_eq!(picked.expect("a move").mv.to_uci(false), "h2h4");
    }
}
