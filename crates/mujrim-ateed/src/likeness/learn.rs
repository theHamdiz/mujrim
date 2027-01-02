//! Learns how somebody plays from their games.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use position::{Move, Position, STARTPOS};

use super::features::{COUNT, DEPTHS, Moment};
use super::fit::{Before, Choice, improve};
use super::{Likeness, NODES, Played, Speed, Style, without_rare};
use crate::looker::Looker;
use crate::search::Limits;

/// More than this makes hardly a difference and takes long. Every speed gets its part of them, from
/// its newest games.
const MOST_POSITIONS: usize = 40_000;
/// Fewer say nothing about how somebody plays.
const FEWEST_POSITIONS: usize = 200;
/// Positions this early in a game are remembered even when they came only once.
const OPENING: usize = 24;
/// One game in this many, of the newest, shows how well the others foretell it.
const HELD_BACK: usize = 8;
const ROUNDS: i32 = 300;
const DOUBTS: [f32; 5] = [0.5, 1.0, 2.0, 4.0, 8.0];
/// What a game of another speed may count.
const ELSEWHERE: [f32; 5] = [1.0, 0.5, 0.25, 0.1, 0.0];
/// With fewer positions at a speed, nothing says how somebody plays there.
const FEWEST_AT_A_SPEED: usize = 400;
/// How far the weights of a speed may go from those of all games.
const FREEDOMS: [f32; 3] = [0.1, 0.3, 1.0];
const TELL_EVERY: Duration = Duration::from_millis(500);

/// A position in which the person moved.
struct Sample {
    moment: Moment,
    played: Move,
    game: usize,
    ply: usize,
    speed: Option<Speed>,
}

/// A position that was looked at, with what was found there.
#[derive(Clone, Copy)]
struct Seen<'a> {
    sample: &'a Sample,
    choice: &'a Choice,
}

/// How much alike the two are, on games that were held back. All are parts of one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Resemblance {
    /// Positions in which the likeliest move was played.
    same: f32,
    /// The same for the best move that the engine knows.
    engine: f32,
    /// What a move costs on average: the person's, and that of the one who plays like them.
    costs: [f32; 2],
}

/// What was learned about one speed.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AtSpeed {
    speed: Speed,
    games: usize,
    positions: usize,
    alike: Resemblance,
    /// The same if they were thought to play here as everywhere.
    in_general: Resemblance,
}

/// `<games> <likeness> [name]`: one game on a line of `games`, the oldest first, as `white` or
/// `black` for the side of the person, the speed of the game (`bullet`, `blitz`, `rapid` or
/// `classical`) if it is known, and the moves from the usual start. Tells how far it is with lines
/// of JSON.
pub fn command(arguments: &[String]) -> Result<(), String> {
    let [games, target, name @ ..] = arguments else {
        return Err("learn needs a file with games and a place for the result".to_owned());
    };
    let text = std::fs::read_to_string(games)
        .map_err(|error| format!("{games} could not be read: {error}"))?;
    let samples = samples(&text)?;
    let looked_at = newest(&samples);
    let choices = look(&looked_at, |done| {
        adapter::say!("{{\"positions\":{},\"done\":{done}}}", looked_at.len());
    })?;
    let seen = looked_at.iter().zip(&choices);
    let seen: Vec<_> = seen
        .map(|(sample, choice)| Seen { sample, choice })
        .collect();
    let (mut likeness, alike, speeds) = learn(&samples, &seen);
    likeness.name = name.join(" ");
    write(Path::new(target), &likeness.to_text())?;
    let speeds: Vec<String> = speeds
        .iter()
        .map(|one| {
            format!(
                "{{\"speed\":\"{}\",\"same_in_general\":{:.3},{}}}",
                one.speed.word(),
                one.in_general.same,
                told(one.games, one.positions, &one.alike)
            )
        })
        .collect();
    adapter::say!(
        "{{{},\"speeds\":[{}]}}",
        told(count_games(&samples), looked_at.len(), &alike),
        speeds.join(",")
    );
    Ok(())
}

fn told(games: usize, positions: usize, alike: &Resemblance) -> String {
    let [person, double] = alike.costs;
    format!(
        "\"games\":{games},\"positions\":{positions},\"same\":{:.3},\"engine_same\":{:.3},\
         \"person_loses\":{person:.4},\"double_loses\":{double:.4}",
        alike.same, alike.engine,
    )
}

fn count_games<'a>(samples: impl IntoIterator<Item = &'a Sample>) -> usize {
    let games: HashSet<usize> = samples.into_iter().map(|sample| sample.game).collect();
    games.len()
}

/// A file is there whole or not at all.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let new = path.with_extension("new");
    std::fs::write(&new, text)
        .and_then(|()| std::fs::rename(&new, path))
        .map_err(|error| format!("{} could not be written: {error}", path.display()))
}

fn samples(text: &str) -> Result<Vec<Sample>, String> {
    let start = Position::from_fen(STARTPOS)?;
    let mut samples = Vec::new();
    for (game, line) in text.lines().enumerate() {
        let mut words = line.split_whitespace();
        let own = match words.next() {
            Some("white") => 0,
            Some("black") => 1,
            _ => return Err(format!("line {} begins with no side", game + 1)),
        };
        let mut words = words.peekable();
        let speed = words.peek().and_then(|word| Speed::parse(word));
        if speed.is_some() {
            words.next();
        }
        let mut position = start;
        let mut last = [Move::NONE; 2];
        for (ply, name) in words.enumerate() {
            let mv = position
                .parse_move(name)
                .ok_or_else(|| format!("line {} has the illegal move {name}", game + 1))?;
            if ply % 2 == own && position.legal_moves().len() > 1 {
                samples.push(Sample {
                    moment: Moment { position, last },
                    played: mv,
                    game,
                    ply,
                    speed,
                });
            }
            position = position.play(mv, &mut ());
            last = [last[1], mv];
        }
    }
    if samples.len() < FEWEST_POSITIONS {
        return Err(format!(
            "these games have {} positions to learn from, and at least {FEWEST_POSITIONS} are needed",
            samples.len()
        ));
    }
    Ok(samples)
}

/// The place of a speed among all of them and the games that do not say.
fn group(sample: &Sample) -> usize {
    sample.speed.map_or(Speed::COUNT, |speed| speed as usize)
}

/// The positions worth a look, in the order of the games.
fn newest(samples: &[Sample]) -> Vec<&Sample> {
    let mut there = [0; Speed::COUNT + 1];
    samples.iter().for_each(|sample| there[group(sample)] += 1);
    let mut wanted = shared_out(there, MOST_POSITIONS);
    let mut chosen: Vec<&Sample> = samples
        .iter()
        .rev()
        .filter(|sample| {
            let left = &mut wanted[group(sample)];
            let taken = *left > 0;
            *left -= usize::from(taken);
            taken
        })
        .collect();
    chosen.reverse();
    chosen
}

/// Gives everyone as much as the others, and what somebody cannot use to those who can.
fn shared_out<const N: usize>(there: [usize; N], most: usize) -> [usize; N] {
    let (mut level, mut left) = (0, most);
    let mut open: Vec<usize> = there.into_iter().filter(|&count| count > 0).collect();
    open.sort_unstable();
    for (at, &count) in open.iter().enumerate() {
        level = (left / (open.len() - at)).min(count);
        left -= level;
    }
    there.map(|count| count.min(level))
}

/// Looks at every position, on all processors but one.
fn look(samples: &[&Sample], mut tell: impl FnMut(usize)) -> Result<Vec<Choice>, String> {
    let threads = std::thread::available_parallelism().map_or(1, |all| all.get());
    let threads = threads.saturating_sub(1).max(1);
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let mut choices: Vec<Option<Choice>> = Vec::new();
    choices.resize_with(samples.len(), || None);
    std::thread::scope(|scope| {
        let (sender, results) = mpsc::channel();
        for _ in 0..threads {
            let (sender, next, stop) = (sender.clone(), &next, &stop);
            let work = move || {
                let mut looker = match Looker::new() {
                    Ok(looker) => looker,
                    Err(error) => return drop(sender.send(Err(error))),
                };
                let limits = Limits {
                    nodes: NODES,
                    ..Limits::NONE
                };
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(Sample { moment, played, .. }) = samples.get(at) else {
                        return;
                    };
                    let looks = looker.look_at(&moment.position, DEPTHS, &limits, stop);
                    let options = moment.options(&looks);
                    let Some(played) = options.iter().position(|(mv, ..)| mv == played) else {
                        continue;
                    };
                    let options = options
                        .into_iter()
                        .map(|(_, features, loss)| (features, loss));
                    let choice = Choice::new(&options.collect::<Vec<_>>(), played);
                    if sender.send(Ok((at, choice))).is_err() {
                        return;
                    }
                }
            };
            let thread = std::thread::Builder::new().stack_size(crate::engine::STACK);
            thread
                .spawn_scoped(scope, work)
                .map_err(|error| error.to_string())?;
        }
        drop(sender);
        let (mut done, mut told) = (0, Instant::now());
        tell(0);
        for result in results {
            let (at, choice) = result?;
            choices[at] = Some(choice);
            done += 1;
            if told.elapsed() >= TELL_EVERY {
                told = Instant::now();
                tell(done);
            }
        }
        Ok::<_, String>(())
    })?;
    let found: Option<Vec<Choice>> = choices.into_iter().collect();
    found.ok_or_else(|| "not every position could be looked at".to_owned())
}

fn choices<'a>(seen: &[Seen<'a>]) -> Vec<&'a Choice> {
    seen.iter().map(|one| one.choice).collect()
}

/// Those from games of this speed.
fn at<'a>(seen: &[Seen<'a>], speed: Speed) -> Vec<Seen<'a>> {
    let here = seen.iter().filter(|one| one.sample.speed == Some(speed));
    here.copied().collect()
}

/// Which games show how well the others foretell them: the newest of each speed.
fn held_back(seen: &[Seen]) -> HashSet<usize> {
    let mut games = [const { Vec::new() }; Speed::COUNT + 1];
    for Seen { sample, .. } in seen {
        let games: &mut Vec<usize> = &mut games[group(sample)];
        if games.last() != Some(&sample.game) {
            games.push(sample.game);
        }
    }
    let newest = |games: &Vec<usize>| {
        // One game alone teaches more than it shows.
        let count = (games.len() / HELD_BACK).max(usize::from(games.len() > 1));
        games[games.len() - count..].to_vec()
    };
    games.iter().flat_map(newest).collect()
}

fn learn(samples: &[Sample], seen: &[Seen]) -> (Likeness, Resemblance, Vec<AtSpeed>) {
    let held = held_back(seen);
    let is_held = |sample: &Sample| held.contains(&sample.game);
    let (unseen, known): (Vec<Seen>, Vec<Seen>) = seen.iter().partition(|one| is_held(one.sample));
    // Somebody with a single game is measured on what was learned from.
    let unseen = if unseen.is_empty() {
        known.clone()
    } else {
        unseen
    };
    let mut weights = [0.0; COUNT];
    improve(&mut weights, &choices(&known), Before::NOTHING, ROUNDS);
    let mut likeness = Likeness {
        name: String::new(),
        general: Style {
            weights,
            doubt: DOUBTS[0],
            elsewhere: 1.0,
        },
        styles: Vec::new(),
        memory: memory(samples.iter().filter(|sample| !is_held(sample))),
    };
    let (general, _) = best_trust(&likeness, weights, &unseen, None);
    likeness.general = general;
    let in_general = likeness.clone();

    let mut speeds = Vec::new();
    for speed in Speed::ALL {
        let (known, unseen) = (at(&known, speed), at(&unseen, speed));
        if known.len() + unseen.len() < FEWEST_AT_A_SPEED || unseen.is_empty() {
            continue;
        }
        let tried = FREEDOMS.map(|freedom| {
            let weights = at_a_speed(&general, &general.weights, &choices(&known), freedom);
            let (style, surprise) = best_trust(&in_general, weights, &unseen, Some(speed));
            (style, surprise, freedom)
        });
        let plain = best_trust(&in_general, general.weights, &unseen, Some(speed));
        let plain = (plain.0, plain.1, 0.0);
        let all = tried.into_iter().chain([plain]);
        if let Some((style, _, freedom)) = all.min_by(|one, other| one.1.total_cmp(&other.1)) {
            likeness.styles.push((speed, style));
            speeds.push((speed, freedom, unseen));
        }
    }
    let alike = compare(&likeness, &unseen);
    let told = speeds.iter().map(|(speed, _, unseen)| {
        let all = at(seen, *speed);
        AtSpeed {
            speed: *speed,
            games: count_games(samples.iter().filter(|one| one.speed == Some(*speed))),
            positions: all.len(),
            alike: compare(&likeness, unseen),
            in_general: compare(&in_general, unseen),
        }
    });
    let told = told.collect();

    // The games that were held back teach as much as the others.
    improve(
        &mut likeness.general.weights,
        &choices(seen),
        Before::NOTHING,
        ROUNDS / 2,
    );
    let general = likeness.general;
    for ((_, style), (speed, freedom, _)) in likeness.styles.iter_mut().zip(&speeds) {
        style.weights = if *freedom > 0.0 {
            at_a_speed(
                &general,
                &style.weights,
                &choices(&at(seen, *speed)),
                *freedom,
            )
        } else {
            general.weights
        };
    }
    likeness.memory = memory(samples);
    (likeness, alike, told)
}

/// The weights of a speed, which stay near those of all games unless its own say otherwise.
fn at_a_speed(
    general: &Style,
    from: &[f32; COUNT],
    choices: &[&Choice],
    freedom: f32,
) -> [f32; COUNT] {
    let before = Before {
        weights: &general.weights,
        usual: freedom,
        usual_on_square: freedom / 4.0,
    };
    let mut weights = *from;
    improve(&mut weights, choices, before, ROUNDS / 2);
    weights
}

/// How far memory is to be trusted beside these weights, and how surprising the games are then.
fn best_trust(
    likeness: &Likeness,
    weights: [f32; COUNT],
    unseen: &[Seen],
    speed: Option<Speed>,
) -> (Style, f32) {
    let weighed: Vec<_> = unseen
        .iter()
        .map(|one| (one.choice.chances(&weights), legal_if_met(likeness, one)))
        .collect();
    let surprise = |style: Style| {
        let each = unseen.iter().zip(&weighed).map(|(one, (chances, moves))| {
            let mut chances = chances.clone();
            let key = one.sample.moment.position.key();
            if let Some(played) = likeness.memory.get(&key) {
                style.remember(played, speed, moves, &mut chances);
            }
            -chances[one.choice.played].max(1e-6).ln()
        });
        (style, each.sum::<f32>())
    };
    let elsewhere: &[f32] = if speed.is_some() { &ELSEWHERE } else { &[1.0] };
    let all = DOUBTS.iter().flat_map(|&doubt| {
        elsewhere.iter().map(move |&elsewhere| Style {
            weights,
            doubt,
            elsewhere,
        })
    });
    let found = all
        .map(surprise)
        .min_by(|one, other| one.1.total_cmp(&other.1));
    found.unwrap_or_else(|| {
        surprise(Style {
            weights,
            doubt: 1.0,
            elsewhere: 1.0,
        })
    })
}

/// The moves of a position, which only matter where the person has been before.
fn legal_if_met(likeness: &Likeness, one: &Seen) -> Vec<Move> {
    let position = &one.sample.moment.position;
    if likeness.memory.contains_key(&position.key()) {
        position.legal_moves().to_vec()
    } else {
        Vec::new()
    }
}

fn foretell(likeness: &Likeness, Seen { sample, choice }: &Seen) -> Vec<f32> {
    let position = &sample.moment.position;
    let mut chances = choice.chances(&likeness.style(sample.speed).weights);
    likeness.remember(
        sample.speed,
        position.key(),
        &position.legal_moves(),
        &mut chances,
    );
    chances
}

fn compare(likeness: &Likeness, seen: &[Seen]) -> Resemblance {
    let mut alike = Resemblance {
        same: 0.0,
        engine: 0.0,
        costs: [0.0; 2],
    };
    for one in seen {
        let choice = one.choice;
        let mut chances = foretell(likeness, one);
        let likeliest = (0..chances.len()).max_by(|&a, &b| chances[a].total_cmp(&chances[b]));
        alike.same += f32::from(likeliest == Some(choice.played));
        let losses = &choice.losses;
        let best = (0..losses.len()).min_by(|&a, &b| losses[a].total_cmp(&losses[b]));
        alike.engine += f32::from(best == Some(choice.played));
        without_rare(&mut chances);
        alike.costs[0] += losses[choice.played];
        alike.costs[1] += chances.iter().zip(losses).map(|(a, b)| a * b).sum::<f32>();
    }
    let count = seen.len().max(1) as f32;
    Resemblance {
        same: alike.same / count,
        engine: alike.engine / count,
        costs: alike.costs.map(|cost| cost / count),
    }
}

fn memory<'a>(samples: impl IntoIterator<Item = &'a Sample>) -> HashMap<u64, Played> {
    let mut memory = HashMap::<u64, (Played, bool)>::new();
    for sample in samples {
        let (played, early) = memory.entry(sample.moment.position.key()).or_default();
        *early |= sample.ply < OPENING;
        let bits = sample.played.bits();
        let at = played
            .iter()
            .position(|(known, _)| *known == bits)
            .unwrap_or_else(|| {
                played.push((bits, Default::default()));
                played.len() - 1
            });
        played[at].1[group(sample)] += 1;
    }
    let often = |played: &Played| played.iter().flat_map(|(_, times)| times).sum::<u32>() > 1;
    memory
        .into_iter()
        .filter(|(_, (played, early))| *early || often(played))
        .map(|(key, (played, _))| (key, played))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHOLAR: &str = "white e2e4 e7e5 d1h5 b8c6 f1c4 g8f6 h5f7";
    const ITALIAN: &str = "black e2e4 e7e5 g1f3 b8c6 f1c4 f8c5 c2c3 g8f6 d2d4 e5d4 c3d4 c5b4";

    #[test]
    fn the_moves_of_the_person_are_read() {
        let few = samples(&format!("{SCHOLAR}\n{ITALIAN}")).err();
        assert!(few.is_some_and(|error| error.contains("have 10 positions")));
        let many = [SCHOLAR, ITALIAN].repeat(30).join("\n");
        let samples = samples(&many).expect("games");
        assert_eq!(samples.len(), 300);
        let third = &samples[2];
        assert_eq!(third.played.to_uci(false), "f1c4");
        assert_eq!(
            third.moment.last.map(|mv| mv.to_uci(false)),
            ["d1h5", "b8c6"]
        );
        assert_eq!(samples[4].played.to_uci(false), "e7e5");
        let memory = memory(&samples);
        let after = &memory[&samples[4].moment.position.key()];
        assert_eq!(after, &[(samples[4].played.bits(), [0, 0, 0, 0, 30])]);
    }

    #[test]
    fn the_speed_of_a_game_is_read() {
        let fast = SCHOLAR.replace("white", "white bullet");
        let slow = ITALIAN.replace("black", "black rapid");
        let samples = samples(&[&*fast, &slow].repeat(30).join("\n")).expect("games");
        assert_eq!(samples.len(), 300);
        let speeds = [&samples[0], &samples[4]].map(|one| one.speed);
        assert_eq!(speeds, [Some(Speed::Bullet), Some(Speed::Rapid)]);
        let memory = memory(&samples);
        let after = &memory[&samples[4].moment.position.key()];
        assert_eq!(after, &[(samples[4].played.bits(), [0, 0, 30, 0, 0])]);
    }

    #[test]
    fn every_speed_gets_its_part() {
        assert_eq!(shared_out([100, 0, 10], 50), [40, 0, 10]);
        assert_eq!(shared_out([100, 100, 100], 60), [20, 20, 20]);
        assert_eq!(shared_out([5, 6, 7], 60), [5, 6, 7]);
        assert_eq!(shared_out([0, 0, 0], 60), [0, 0, 0]);
    }

    /// The queen in bullet, and the knight in rapid.
    fn two_minds() -> String {
        let fast = "white bullet e2e4 e7e5 d1h5 b8c6 f1c4 g8f6 h5f7";
        let slow = "white rapid e2e4 e7e5 g1f3 b8c6 f1b5 a7a6 b5a4 g8f6 e1g1 f8e7";
        [fast, slow].repeat(110).join("\n")
    }

    #[test]
    fn a_speed_is_foretold_from_its_own_games() {
        let samples = samples(&two_minds()).expect("games");
        let looked_at = newest(&samples);
        let Ok(choices) = look(&looked_at, |_| {}) else {
            return; // Without the network there is nothing to look with.
        };
        let seen = looked_at.iter().zip(&choices);
        let seen: Vec<_> = seen
            .map(|(sample, choice)| Seen { sample, choice })
            .collect();
        let (likeness, _, speeds) = learn(&samples, &seen);
        let known: Vec<_> = speeds.iter().map(|one| (one.speed, one.games)).collect();
        assert_eq!(known, [(Speed::Bullet, 110), (Speed::Rapid, 110)]);
        for one in &speeds {
            assert!((one.alike.same - 1.0).abs() < 1e-3, "{one:?}");
        }
        assert!(
            speeds.iter().any(|one| one.in_general.same < 0.9),
            "{speeds:?}"
        );
        let read = Likeness::parse(&likeness.to_text()).expect("a likeness");
        assert_eq!(read.styles.len(), 2);
    }

    #[test]
    fn wrong_games_are_named() {
        let error = |text: &str| samples(text).err().unwrap_or_default();
        assert!(error("red e2e4").contains("line 1 begins with no side"));
        assert!(
            error(&format!("{SCHOLAR}\nwhite e2e5")).contains("line 2 has the illegal move e2e5")
        );
    }

    #[test]
    fn somebody_who_always_plays_the_same_is_foretold() {
        let text = [SCHOLAR, ITALIAN].repeat(24).join("\n");
        let samples = samples(&text).expect("games");
        let looked_at = newest(&samples);
        let Ok(choices) = look(&looked_at, |_| {}) else {
            return; // Without the network there is nothing to look with.
        };
        let seen = looked_at.iter().zip(&choices);
        let seen: Vec<_> = seen
            .map(|(sample, choice)| Seen { sample, choice })
            .collect();
        let (likeness, alike, _) = learn(&samples, &seen);
        assert!((alike.same - 1.0).abs() < 1e-3, "{alike:?}");
        assert!(alike.same >= alike.engine);
        assert_eq!(
            Likeness::parse(&likeness.to_text()).map(|one| one.memory.len()),
            Some(10)
        );
    }
}
