//! The last step of training: the network plays stronger engines, learns from the positions it
//! judged wrongly, and is kept only if it then wins more games.
//!
//! A drill is a folder. Its plan is fixed at the beginning, and every step leaves files that say
//! how far it came, so the same command continues it at any time.

pub mod game;
mod journal;
pub mod lessons;
pub mod practice;
mod scale;
pub mod trial;

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ateed::network::Weights;
use serde::{Deserialize, Serialize};

use crate::checkpoint;
use crate::stream::{Finder, Lessons};
use crate::train;
use game::Engine;
use lessons::Findings;
use trial::{Exam, Score};

const PLAN: &str = "plan.json";
const STUDENT: &str = "student";
const SCALE: &str = "scale.json";
const GAMES: &str = "games.jsonl";
const LESSONS: &str = "lessons.bin";
const EXAM_GAMES: &str = "exam.bin";
const FINDINGS: &str = "findings.json";
const RUN: &str = "training";
const EXAM: &str = "exam.json";
const DUEL: &str = "duel.jsonl";
const STRANGER: [&str; 2] = ["stranger-before.jsonl", "stranger-after.jsonl"];
const VERDICT: &str = "verdict.json";
/// What the window shows while it runs.
const STATUS: &str = "status.json";

/// Fewer lessons would only be learnt by heart.
const LEAST_LESSONS: u64 = 2_000;
/// Positions of the training data that fix the scale of the judge.
const COMPARED: usize = 4_000;
/// Batches between two checkpoints.
const BATCHES: usize = 200;

/// Everything that shapes a drill. Fixed when it starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// The checkpoint to improve.
    pub student: PathBuf,
    /// Engines it plays against.
    pub teachers: Vec<PathBuf>,
    /// The engine that scores the positions; the first teacher if none is named.
    #[serde(default)]
    pub judge: Option<PathBuf>,
    /// An engine it learns nothing from. The new network may not do worse against it.
    #[serde(default)]
    pub stranger: Option<PathBuf>,
    pub seed: u64,
    pub games: u64,
    /// For a move of a practice game.
    pub play_nodes: u64,
    /// For the score of a position.
    pub judge_nodes: u64,
    /// Largest share of lessons among the positions of training.
    pub share: f32,
    /// How often a lesson is used on average.
    pub uses: f32,
    pub rate: f32,
    /// The match between both networks ends here if it was not decided before.
    pub match_games: u64,
    pub match_nodes: u64,
    /// The gain that the match looks for.
    pub wanted_elo: f64,
    pub stranger_games: u64,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            student: PathBuf::new(),
            teachers: Vec::new(),
            judge: None,
            stranger: None,
            seed: 1,
            games: 20_000,
            play_nodes: 5_000,
            judge_nodes: 20_000,
            share: 0.15,
            uses: 4.0,
            rate: 4e-5,
            match_games: 20_000,
            match_nodes: 20_000,
            wanted_elo: 3.0,
            stranger_games: 2_000,
        }
    }
}

impl Plan {
    fn check(&self) -> Result<(), String> {
        let engines = self
            .teachers
            .iter()
            .chain(&self.judge)
            .chain(&self.stranger);
        if let Some(missing) = engines.into_iter().find(|path| !path.is_file()) {
            return Err(format!("{}: there is no such engine", missing.display()));
        }
        if self.teachers.is_empty() {
            return Err("an engine to play against is needed".to_owned());
        }
        if let Some(stranger) = &self.stranger
            && (self.teachers.contains(stranger) || self.judge.as_ref() == Some(stranger))
        {
            return Err("the engine for the last check must not be one that teaches".to_owned());
        }
        let positive = [
            self.games,
            self.play_nodes,
            self.judge_nodes,
            self.match_nodes,
        ];
        if positive.contains(&0) || self.match_games < 2 || self.stranger_games < 2 {
            return Err("games and nodes have to be more than zero".to_owned());
        }
        if !(0.0..=0.5).contains(&self.share) || self.share <= 0.0 || self.uses <= 0.0 {
            return Err("lessons can be at most half of the positions".to_owned());
        }
        if self.rate <= 0.0 || self.wanted_elo <= 0.0 {
            return Err("the learning rate and the wanted gain have to be above zero".to_owned());
        }
        Ok(())
    }

    fn judge(&self) -> Result<&Path, String> {
        let judge = self.judge.as_ref().or_else(|| self.teachers.first());
        judge
            .map(PathBuf::as_path)
            .ok_or_else(|| "an engine is needed".to_owned())
    }

    /// A short run in which each lesson comes up as often as planned, however many there are.
    fn training(&self, lessons: u64, folder: &Path, test_files: Vec<PathBuf>) -> train::Plan {
        let usual = train::Plan::default();
        let positions = lessons as f64 * f64::from(self.uses) / f64::from(self.share);
        let batches = ((positions / usual.batch_size as f64) as usize).max(1);
        let superbatches = batches.div_ceil(BATCHES);
        let mut stream = usual.stream.clone();
        // Other positions than those the student saw last.
        stream.seed = crate::random::Random::new(&[self.seed]).next() >> 1;
        stream.lessons = Some(Lessons {
            file: folder.join(LESSONS),
            share: self.share,
        });
        train::Plan {
            stream,
            batches_per_superbatch: batches.div_ceil(superbatches),
            superbatches,
            warmup: 0,
            peak_rate: self.rate,
            test_files,
            start: Some(folder.join(STUDENT)),
            ..usual
        }
    }
}

/// The steps in the order they are done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Scale,
    Practice,
    Lessons,
    Training,
    Exam,
    Duel,
    Stranger,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Status {
    step: Step,
    done: u64,
    total: u64,
    /// Of the match that is being played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    score: Option<Score>,
}

/// Tells the person and the window how far it is.
struct Reporter<'a> {
    file: PathBuf,
    say: &'a (dyn Fn(&str) + Sync),
    last: Mutex<Option<(Step, Instant)>>,
}

impl Reporter<'_> {
    /// At most once a second, and always when a step begins or ends.
    fn at(&self, step: Step, done: u64, total: u64) {
        self.with_score(step, done, total, || None);
    }

    fn with_score(&self, step: Step, done: u64, total: u64, score: impl Fn() -> Option<Score>) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let soon = last.is_some_and(|(before, when)| {
            before == step && done < total && when.elapsed() < Duration::from_secs(1)
        });
        if soon {
            return;
        }
        *last = Some((step, Instant::now()));
        let status = Status {
            step,
            done,
            total,
            score: score(),
        };
        // Only the display depends on it.
        let _ = serde_json::to_vec(&status)
            .map_err(|error| error.to_string())
            .and_then(|content| checkpoint::write(&self.file, &content));
        if total > 0 {
            let name = serde_json::to_string(&step).unwrap_or_default();
            (self.say)(&format!("{} {done} of {total}", name.trim_matches('"')));
        }
    }
}

/// How a drill ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub accepted: bool,
    /// Why it was not, in words that follow "The new network was not kept:".
    #[serde(default)]
    pub reason: Option<String>,
    /// The new network, if it was accepted.
    #[serde(default)]
    pub network: Option<PathBuf>,
    pub exam: Exam,
    /// Against the old network.
    #[serde(default)]
    pub duel: Option<Score>,
    /// Both networks against the engine that taught nothing.
    #[serde(default)]
    pub stranger: Option<[Score; 2]>,
}

/// A network for as long as the program runs. Search threads keep a reference to theirs.
fn network(path: &Path) -> Result<&'static Weights, String> {
    let named = |error: String| format!("{}: {error}", path.display());
    let content = std::fs::read(path).map_err(|error| named(error.to_string()))?;
    let weights = Weights::from_bytes(&content).map_err(named)?;
    Ok(Box::leak(Box::new(weights)))
}

/// Reads the plan of a drill, or writes `wanted` as the plan of a new one.
pub fn plan(folder: &Path, wanted: impl FnOnce() -> Plan) -> Result<Plan, String> {
    checkpoint::keep(&folder.join(PLAN), || {
        let wanted = wanted();
        wanted.check()?;
        let network = wanted.student.join(train::NETWORK);
        if !network.is_file() {
            return Err(format!("{}: there is no such network", network.display()));
        }
        checkpoint::adopt(&wanted.student, &folder.join(STUDENT))?;
        Ok(wanted)
    })
}

/// Goes through all steps. Nothing comes back if it was stopped before the end.
pub fn run(
    folder: &Path,
    plan: &Plan,
    find: Finder,
    threads: usize,
    stop: &AtomicBool,
    say: &(dyn Fn(&str) + Sync),
) -> Result<Option<Verdict>, String> {
    plan.check()?;
    let guard = File::create(folder.join(".lock")).map_err(|error| error.to_string())?;
    match guard.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err("this drill is already running".to_owned()),
        Err(TryLockError::Error(error)) => return Err(error.to_string()),
    }
    let stopped = || stop.load(Ordering::Relaxed);
    let reporter = Reporter {
        file: folder.join(STATUS),
        say,
        last: Mutex::new(None),
    };
    let verdict = folder.join(VERDICT);
    let at = |name: &str| folder.join(name);

    if !verdict.is_file() {
        let old = network(&at(STUDENT).join(train::NETWORK))?;
        // The same files for all steps, also when more were downloaded in between.
        let files: Vec<PathBuf> = checkpoint::keep(&at("files.json"), || Ok(find()))?;
        let usual = train::Plan {
            test_files: files.clone(),
            ..train::Plan::default()
        };

        reporter.at(Step::Scale, 0, 0);
        let scale: scale::Scale = checkpoint::keep(&at(SCALE), || {
            let known = train::test_positions(&usual)?;
            let every = (known.len() / COMPARED).max(1);
            let some: Vec<_> = known.into_iter().step_by(every).collect();
            let mut judge = Engine::start(plan.judge()?, plan.judge_nodes)?;
            scale::fit(&scale::compare(&some, |position| judge.judge(position))?)
        })?;

        if !at(FINDINGS).is_file() {
            let report = |done| reporter.at(Step::Practice, done, plan.games);
            let games = at(GAMES);
            practice::play(plan, old, scale.factor, &games, threads, stop, report)?;
            if stopped() {
                return Ok(None);
            }
            reporter.at(Step::Lessons, 0, 0);
        }
        let findings: Findings = checkpoint::keep(&at(FINDINGS), || {
            lessons::choose(
                &at(GAMES),
                old,
                scale.factor,
                plan.seed,
                &at(LESSONS),
                &at(EXAM_GAMES),
            )
        })?;
        if findings.lessons < LEAST_LESSONS {
            return Err(format!(
                "these games gave only {} lessons, and {LEAST_LESSONS} are needed; begin again \
                 with more games",
                findings.lessons
            ));
        }

        let training = at(RUN);
        let wanted = plan.training(findings.lessons, folder, files);
        let wanted = train::plan(&training, &wanted)?;
        reporter.at(Step::Training, 0, 0);
        train::train(&training, &wanted, find, threads, stop)?;
        if stopped() {
            return Ok(None);
        }
        let (newest, _) = checkpoint::latest(&training)?.ok_or("the training left no network")?;
        let path = newest.join(train::NETWORK);
        let new = network(&path)?;

        reporter.at(Step::Exam, 0, 0);
        let exam: Exam = checkpoint::keep(&at(EXAM), || {
            let games = crate::stream::records(&at(EXAM_GAMES))?;
            let known = train::test_positions(&wanted)?;
            Ok(Exam::sit(
                [old, new],
                &known,
                &games,
                wanted.result_share,
                threads,
            ))
        })?;
        let Some(found) = judge(
            folder,
            plan,
            [old, new],
            exam,
            &path,
            threads,
            stop,
            &reporter,
        )?
        else {
            return Ok(None);
        };
        checkpoint::keep(&verdict, || Ok(found))?;
    }
    reporter.at(Step::Done, 0, 0);
    checkpoint::keep(&verdict, || Err("the result is missing".to_owned())).map(Some)
}

#[expect(clippy::too_many_arguments, reason = "the second half of `run`")]
fn judge(
    folder: &Path,
    plan: &Plan,
    networks: [&'static Weights; 2],
    exam: Exam,
    path: &Path,
    threads: usize,
    stop: &AtomicBool,
    reporter: &Reporter,
) -> Result<Option<Verdict>, String> {
    let mut verdict = Verdict {
        accepted: false,
        reason: exam.failure().map(str::to_owned),
        network: None,
        exam,
        duel: None,
        stranger: None,
    };
    if verdict.reason.is_some() {
        return Ok(Some(verdict));
    }
    let pairs = plan.match_games.div_ceil(2);
    let report = |done, score: &dyn Fn() -> Score| {
        reporter.with_score(Step::Duel, 2 * done, 2 * pairs, || Some(score()));
    };
    let file = folder.join(DUEL);
    let Some((score, better)) = trial::duel(plan, networks, &file, threads, stop, report)? else {
        return Ok(None);
    };
    verdict.duel = Some(score);
    if !better {
        verdict.reason = Some("it did not win enough games against the old one".to_owned());
        return Ok(Some(verdict));
    }
    if let Some(stranger) = &plan.stranger {
        let pairs = plan.stranger_games.div_ceil(2);
        let mut scores = Vec::new();
        for (index, weights) in (0..).zip(networks) {
            let report = |done, score: &dyn Fn() -> Score| {
                let done = 2 * (index * pairs + done);
                reporter.with_score(Step::Stranger, done, 4 * pairs, || Some(score()));
            };
            let file = folder.join(STRANGER[index as usize]);
            match trial::meet(plan, weights, stranger, &file, threads, stop, report)? {
                Some(score) => scores.push(score),
                None => return Ok(None),
            }
        }
        let [before, after] = [scores[0], scores[1]];
        verdict.stranger = Some([before, after]);
        if trial::lost_ground(&before, &after) {
            let reason = "it plays worse against an engine that it did not learn from";
            verdict.reason = Some(reason.to_owned());
            return Ok(Some(verdict));
        }
    }
    verdict.accepted = true;
    verdict.network = Some(path.to_owned());
    Ok(Some(verdict))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn temporary(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("mujrim-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    pub fn plan(games: u64) -> Plan {
        Plan {
            games,
            play_nodes: 100,
            judge_nodes: 100,
            ..Plan::default()
        }
    }

    #[test]
    fn the_training_is_as_long_as_the_lessons_last() {
        for lessons in [2_000, 100_000, 4_000_000] {
            let plan = Plan::default();
            let training = plan.training(lessons, Path::new("drill"), Vec::new());
            let positions = training.superbatch_size() * training.superbatches as u64;
            let uses = positions as f32 * plan.share / lessons as f32;
            // One batch is the least there is.
            let least = training.batch_size as f32 * plan.share / lessons as f32;
            assert!(uses <= (plan.uses * 1.05).max(least), "{lessons}: {uses}");
            assert!(training.batches_per_superbatch <= BATCHES);
            assert_eq!(training.warmup, 0);
        }
    }

    #[test]
    fn plans_that_cannot_work_are_refused() {
        let folder = temporary("drill-plan");
        let engine = folder.join("engine");
        std::fs::write(&engine, "").unwrap();
        let good = Plan {
            teachers: vec![engine.clone()],
            ..Plan::default()
        };
        assert_eq!(good.check(), Ok(()));
        for bad in [
            Plan::default(),
            Plan {
                teachers: vec![folder.join("missing")],
                ..good.clone()
            },
            Plan {
                stranger: Some(engine.clone()),
                ..good.clone()
            },
            Plan {
                games: 0,
                ..good.clone()
            },
            Plan {
                share: 0.0,
                ..good.clone()
            },
            Plan {
                rate: 0.0,
                ..good.clone()
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        // Without a network there is nothing to improve, and no plan is written.
        assert!(super::plan(&folder, || good).is_err());
        assert!(!folder.join(PLAN).exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// The app reads the same files and has the same sample in its tests.
    #[test]
    fn the_files_look_as_the_app_expects_them() {
        fn same<T: Serialize + serde::de::DeserializeOwned>(sample: &serde_json::Value) {
            let read: T = serde_json::from_value(sample.clone()).unwrap();
            assert_eq!(serde_json::to_value(read).unwrap(), *sample);
        }
        let sample = include_str!("../../fixtures/drill.json");
        let sample: serde_json::Value = serde_json::from_str(sample).unwrap();
        same::<Plan>(&sample["plan"]);
        same::<Status>(&sample["status"]);
        same::<Findings>(&sample["findings"]);
        same::<Exam>(&sample["exam"]);
        same::<Verdict>(&sample["verdict"]);
    }

    #[test]
    fn a_finished_drill_only_repeats_its_verdict() {
        let folder = temporary("drill-done");
        let engine = folder.join("engine");
        std::fs::write(&engine, "").unwrap();
        let plan = Plan {
            teachers: vec![engine],
            ..Plan::default()
        };
        let verdict = Verdict {
            accepted: false,
            reason: Some("it forgot".to_owned()),
            network: None,
            exam: Exam {
                data: [1.0, 2.0],
                games: [1.0, 1.0],
            },
            duel: None,
            stranger: None,
        };
        let content = serde_json::to_vec(&verdict).unwrap();
        std::fs::write(folder.join(VERDICT), content).unwrap();
        let find: Finder = std::sync::Arc::new(Vec::new);
        let stop = AtomicBool::new(false);
        let found = run(&folder, &plan, find, 1, &stop, &|_| ()).unwrap();
        assert_eq!(found, Some(verdict));
        let status = std::fs::read_to_string(folder.join(STATUS)).unwrap();
        assert!(status.contains("\"done\""), "{status}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
