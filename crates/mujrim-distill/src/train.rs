//! The training run: starts or continues it, reports progress, and saves
//! checkpoints with a network the engine can play with.

use std::f32::consts::PI;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ateed::network::Weights;
use bullet_gpu::runtime::{Device, Gpu};
use bullet_trainer::model::ModelWeights;
use bullet_trainer::optimiser::Optimiser;
use bullet_trainer::optimiser::adam::{AdamW, AdamWParams};
use bullet_trainer::reader::{DataReader, ReadMapLoader};
use bullet_trainer::run::{
    DefaultDevice, Step, TrainingEvent, TrainingSchedule, TrainingSteps, train_with_observer,
};
use serde::{Deserialize, Serialize};

use crate::checkpoint::{self, State};
use crate::model;
use crate::record::Record;
use crate::stream::{self, Finder, Ledger, Settings, Stream};

pub const NETWORK: &str = "ateed.nnue";
const PLAN: &str = "plan.json";
const PROGRESS: &str = "progress.jsonl";
/// Held-out positions of each test file.
pub const TEST_POSITIONS: usize = 100_000;
const SAVE_EVERY: Duration = Duration::from_secs(5 * 60);

/// Everything that shapes a run. Fixed when it starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub stream: Settings,
    pub batch_size: usize,
    pub batches_per_superbatch: usize,
    pub superbatches: usize,
    /// Superbatches over which the learning rate rises to its peak.
    pub warmup: usize,
    pub peak_rate: f32,
    pub final_rate: f32,
    /// Share of the game's result in the target.
    pub result_share: f32,
    /// Files whose held-out positions every checkpoint is tested on. They never
    /// change during a run, unlike the files it trains on.
    #[serde(default)]
    pub test_files: Vec<PathBuf>,
    /// Checkpoint of another run whose weights this one begins with.
    #[serde(default)]
    pub start: Option<PathBuf>,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            stream: Settings {
                seed: 1,
                chunks_per_block: 256,
                keep: 0.2,
                held_out: 1_000,
                all_single: true,
                lessons: None,
            },
            batch_size: 65_536,
            batches_per_superbatch: 1_526,
            superbatches: 100,
            warmup: 2,
            peak_rate: 1e-3,
            final_rate: 2e-6,
            result_share: 0.1,
            test_files: Vec::new(),
            start: None,
        }
    }
}

impl Plan {
    /// Positions in one superbatch.
    pub fn superbatch_size(&self) -> u64 {
        self.batch_size as u64 * self.batches_per_superbatch as u64
    }

    /// Rises in a line, then falls along a cosine.
    fn rate(&self, done: f32) -> f32 {
        let warmup = self.warmup as f32;
        if done < warmup {
            return self.peak_rate * (0.05 + 0.95 * done / warmup);
        }
        let rest = (self.superbatches as f32 - warmup).max(1.0);
        let along = ((done - warmup) / rest).min(1.0);
        self.final_rate + (self.peak_rate - self.final_rate) * 0.5 * (1.0 + (PI * along).cos())
    }
}

/// One line of `progress.jsonl`.
#[derive(Debug, Serialize)]
struct Progress<'a> {
    superbatch: usize,
    superbatches: usize,
    positions: u64,
    loss: f32,
    /// Error on positions that are never trained on, for a saved checkpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    unseen: Option<f64>,
    positions_per_second: f64,
    learning_rate: f32,
    checkpoint: Option<&'a str>,
}

/// Feeds the stream to the trainer and keeps the first error.
#[derive(Clone)]
struct Feed {
    stream: Arc<Mutex<Option<Stream>>>,
    ledger: Ledger,
    failure: Arc<Mutex<Option<String>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl DataReader<Record> for Feed {
    /// The stream already starts at the right position, so nothing is skipped.
    fn read_chunks<F: FnMut(&[Record]) -> bool>(&self, _: usize, each: F) {
        let Some(stream) = lock(&self.stream).take() else {
            return;
        };
        if let Err(error) = stream::run(stream, &self.ledger, each) {
            *lock(&self.failure) = Some(error);
        }
    }
}

/// Makes ROCm treat every card as another generation, which hides newer ones.
const FORCED_GENERATION: &str = "HSA_OVERRIDE_GFX_VERSION";

fn no_gpu(error: &str, forced: Option<&str>) -> String {
    match forced {
        Some(value) => format!(
            "no usable GPU: {error}. {FORCED_GENERATION}={value} is set and can hide the card; \
             unset it and try again"
        ),
        None => format!("no usable GPU: {error}"),
    }
}

/// Reads the plan of a run, or writes `wanted` as the plan of a new one.
pub fn plan(run: &Path, wanted: &Plan) -> Result<Plan, String> {
    checkpoint::keep(&run.join(PLAN), || Ok(wanted.clone()))
}

type Trained<G> = Optimiser<G, AdamW<G>>;

fn gpu_error(error: impl std::fmt::Debug) -> String {
    format!("the GPU failed: {error:?}")
}

fn optimiser<G: Gpu>(device: Arc<Device<G>>, seed: u64) -> Result<Trained<G>, String> {
    let definition = model::definition();
    let weights = ModelWeights::new(&definition, seed);
    let params = AdamWParams::default();
    let mut optimiser = Trained::new(definition, weights, device, params).map_err(gpu_error)?;
    for (name, limit) in model::limits() {
        optimiser.set_params_for_weight(name, limit);
    }
    Ok(optimiser)
}

fn save<G: Gpu>(run: &Path, state: &State, optimiser: &Trained<G>) -> Result<PathBuf, String> {
    checkpoint::save(run, state, |directory| {
        let path = directory.to_str().ok_or("the path is not valid text")?;
        optimiser.write_to_checkpoint(path).map_err(gpu_error)?;
        let weights = optimiser.cpu_weights().map_err(gpu_error)?;
        let network = model::export(&weights);
        fs::write(directory.join(NETWORK), network.as_bytes()).map_err(|error| error.to_string())
    })
}

fn load<G: Gpu>(path: &Path, optimiser: &mut Trained<G>) -> Result<(), String> {
    let path = path.to_str().ok_or("the run's path is not valid text")?;
    optimiser.load_from_checkpoint(path).map_err(gpu_error)
}

/// Positions the run is tested on, as many from each file as there are.
pub fn test_positions(plan: &Plan) -> Result<Vec<Record>, String> {
    let files = plan.test_files.iter();
    let parts = files.map(|file| stream::held_out(&plan.stream, file, TEST_POSITIONS));
    Ok(parts.collect::<Result<Vec<_>, _>>()?.concat())
}

/// Error of a saved network on `positions`.
fn test(checkpoint: &Path, positions: &[Record], plan: &Plan, threads: usize) -> Option<f64> {
    if positions.is_empty() {
        return None;
    }
    let content = fs::read(checkpoint.join(NETWORK)).ok()?;
    let weights = Weights::from_bytes(&content).ok()?;
    Some(model::error(
        &weights,
        positions,
        plan.result_share,
        threads,
    ))
}

/// Runs until the plan is done or `stop` is set, which saves first.
pub fn train(
    run: &Path,
    plan: &Plan,
    find: Finder,
    threads: usize,
    stop: &AtomicBool,
) -> Result<(), String> {
    let guard = File::create(run.join(".lock")).map_err(|error| error.to_string())?;
    match guard.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err("this run is already training".to_owned()),
        Err(TryLockError::Error(error)) => return Err(error.to_string()),
    }

    let found = checkpoint::latest(run)?;
    let done = found.as_ref().map_or(0, |(_, state)| state.superbatch);
    if done >= plan.superbatches {
        println!("The run is complete.");
        return Ok(());
    }
    let cursor = found.as_ref().map(|(_, state)| state.cursor.clone());
    let stream = Stream::new(plan.stream.clone(), threads, find, cursor)?;

    let device = DefaultDevice::new(0).map_err(|error| {
        let forced = std::env::var(FORCED_GENERATION).ok();
        no_gpu(&format!("{error:?}"), forced.as_deref())
    })?;
    let mut optimiser = optimiser(device, plan.stream.seed)?;
    if let Some((path, state)) = &found {
        load(path, &mut optimiser)?;
        println!("Continuing after superbatch {}.", state.superbatch);
    } else if let Some(start) = &plan.start {
        load(start, &mut optimiser)?;
        println!("Beginning with the weights of {}.", start.display());
    }
    let unseen = test_positions(plan)?;

    let feed = Feed {
        stream: Arc::new(Mutex::new(Some(stream))),
        ledger: Ledger::default(),
        failure: Arc::default(),
    };
    let half = u8::try_from(threads / 2).unwrap_or(u8::MAX).max(1);
    let loader = ReadMapLoader::new(feed.clone(), model::mapper(plan.result_share), half);
    let rates = plan.clone();
    let rate = move |step: Step| {
        let within = step.batch() as f32 / step.batches_per_superbatch() as f32;
        rates.rate((step.superbatch() - 1) as f32 + within)
    };
    let schedule = TrainingSchedule {
        steps: TrainingSteps {
            batch_size: plan.batch_size,
            batches_per_superbatch: plan.batches_per_superbatch,
            start_superbatch: done + 1,
            end_superbatch: plan.superbatches,
        },
        lr_schedule: Box::new(rate.clone()),
        log_rate: 128,
        track_grad_norms: false,
    };

    let mut progress = OpenOptions::new()
        .create(true)
        .append(true)
        .open(run.join(PROGRESS))
        .map_err(|error| error.to_string())?;
    let latest = Mutex::new((0.0, Duration::ZERO));
    let mut saved = Instant::now();
    let mut finished = done;
    let mut problem = None;
    let result = train_with_observer(
        &mut optimiser,
        schedule,
        loader,
        |_, _| {},
        |optimiser, step| {
            let superbatch = step.superbatch();
            finished = superbatch;
            let stopping = stop.load(Ordering::Relaxed);
            let last = superbatch == plan.superbatches;
            let mut name = None;
            let mut error_on_unseen = None;
            if stopping || last || saved.elapsed() >= SAVE_EVERY {
                let count = (superbatch - done) as u64 * plan.superbatch_size();
                let result = feed
                    .ledger
                    .after(count)
                    .ok_or_else(|| "the position in the data is unknown".to_owned())
                    .and_then(|cursor| {
                        let positions = superbatch as u64 * plan.superbatch_size();
                        let state = State {
                            superbatch,
                            positions,
                            cursor,
                        };
                        save(run, &state, optimiser)
                    });
                match result {
                    Ok(path) => {
                        error_on_unseen = test(&path, &unseen, plan, threads);
                        name = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                    }
                    Err(error) => {
                        // The run goes on; the next attempt may succeed.
                        eprintln!("{error}");
                        problem = Some(error);
                    }
                }
                if name.is_some() {
                    problem = None;
                }
                saved = Instant::now();
            }
            let (loss, elapsed) = *lock(&latest);
            let line = Progress {
                superbatch,
                superbatches: plan.superbatches,
                positions: superbatch as u64 * plan.superbatch_size(),
                loss,
                unseen: error_on_unseen,
                positions_per_second: plan.superbatch_size() as f64
                    / elapsed.as_secs_f64().max(1e-9),
                learning_rate: rate(step),
                checkpoint: name.as_deref(),
            };
            let line = serde_json::to_string(&line).unwrap_or_default();
            println!("{line}");
            if let Err(error) = writeln!(progress, "{line}") {
                eprintln!("cannot write progress: {error}");
            }
            if stopping && problem.is_none() {
                println!("Stopped after superbatch {superbatch}. The same command continues.");
                // The trainer has no way to end early; everything is on the disk.
                std::process::exit(0);
            }
        },
        &mut |event| {
            if let TrainingEvent::SuperbatchCompleted {
                loss,
                superbatch_elapsed,
                ..
            } = event
            {
                *lock(&latest) = (*loss, *superbatch_elapsed);
            }
        },
    );
    if let Some(error) = lock(&feed.failure).take().or(problem) {
        return Err(error);
    }
    result.map_err(|error| format!("training failed: {error:?}"))?;
    if finished < plan.superbatches {
        return Err(format!("training ended after superbatch {finished}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::Cursor;

    #[test]
    fn a_forced_gpu_generation_is_named_in_the_error() {
        assert_eq!(no_gpu("no device", None), "no usable GPU: no device");
        let error = no_gpu("no device", Some("11.0.0"));
        assert!(error.contains("HSA_OVERRIDE_GFX_VERSION=11.0.0"), "{error}");
    }

    #[test]
    fn the_learning_rate_rises_and_falls() {
        let plan = Plan::default();
        assert!(plan.rate(0.0) < plan.peak_rate * 0.1);
        assert!((plan.rate(2.0) - plan.peak_rate).abs() < 1e-9);
        assert!(plan.rate(50.0) < plan.peak_rate);
        assert!((plan.rate(100.0) - plan.final_rate).abs() < 1e-9);
    }

    #[test]
    fn a_checkpoint_restores_the_weights() {
        let run = std::env::temp_dir().join(format!("mujrim-weights-{}", std::process::id()));
        fs::create_dir_all(&run).unwrap();
        let device = DefaultDevice::new(0).unwrap();
        let trained = optimiser(device.clone(), 3).unwrap();
        let cursor = Cursor {
            files: Vec::new(),
            pass: 0,
            block: 0,
            used: 0,
        };
        let state = State {
            superbatch: 1,
            positions: 5,
            cursor,
        };
        let path = save(&run, &state, &trained).unwrap();
        let network = fs::read(path.join(NETWORK)).unwrap();
        assert!(ateed::network::Weights::from_bytes(&network).is_ok());

        let mut other = optimiser(device, 4).unwrap();
        fn bytes<G: Gpu>(optimiser: &Trained<G>) -> Vec<u8> {
            assert!(optimiser.sync_cpu().is_ok());
            let Ok(weights) = optimiser.cpu_weights() else {
                panic!("the weights are locked");
            };
            model::export(&weights).as_bytes().to_vec()
        }
        assert!(bytes(&other) != network);
        load(&path, &mut other).unwrap();
        assert!(bytes(&other) == network);
        fs::remove_dir_all(&run).unwrap();
    }

    #[test]
    fn plans_of_earlier_versions_hold_nothing_back() {
        let old = r#"{"stream":{"seed":1,"chunks_per_block":256,"keep":0.2},"batch_size":65536,
            "batches_per_superbatch":1526,"superbatches":100,"warmup":2,"peak_rate":0.001,
            "final_rate":2e-6,"result_share":0.1}"#;
        let plan: Plan = serde_json::from_str(old).unwrap();
        assert_eq!((plan.stream.held_out, plan.stream.all_single), (0, false));
        assert!(test_positions(&plan).unwrap().is_empty());
    }

    #[test]
    fn the_plan_of_a_run_never_changes() {
        let run = std::env::temp_dir().join(format!("mujrim-plan-{}", std::process::id()));
        let mut wanted = Plan::default();
        assert_eq!(plan(&run, &wanted).unwrap(), wanted);
        wanted.superbatches += 1;
        assert_eq!(plan(&run, &wanted).unwrap(), Plan::default());
        fs::remove_dir_all(&run).unwrap();
    }

    #[cfg(any(feature = "rocm", feature = "cuda"))]
    #[test]
    fn a_run_is_saved_and_continued() {
        use crate::stream::tests::sample_file;

        let run = std::env::temp_dir().join(format!("mujrim-train-{}", std::process::id()));
        fs::create_dir_all(&run).unwrap();
        let file = sample_file(&run, 1);
        let files = vec![file.clone()];
        let find: Finder = Arc::new(move || files.clone());
        let mut plan = Plan {
            stream: Settings {
                seed: 3,
                chunks_per_block: 4,
                keep: 0.5,
                held_out: 4,
                all_single: true,
                lessons: None,
            },
            test_files: vec![file.clone()],
            batch_size: 128,
            batches_per_superbatch: 4,
            superbatches: 2,
            ..Plan::default()
        };
        let stop = AtomicBool::new(false);
        train(&run, &plan, find.clone(), 2, &stop).unwrap();
        let (_, state) = checkpoint::latest(&run).unwrap().unwrap();
        assert_eq!((state.superbatch, state.positions), (2, 1024));
        plan.superbatches = 3;
        train(&run, &plan, find.clone(), 2, &stop).unwrap();
        let (_, next) = checkpoint::latest(&run).unwrap().unwrap();
        assert_eq!((next.superbatch, next.positions), (3, 1536));
        assert_ne!(next.cursor, state.cursor);
        let lines = fs::read_to_string(run.join(PROGRESS)).unwrap();
        assert_eq!(lines.lines().count(), 3);
        assert!(
            lines.lines().last().unwrap().contains("\"unseen\":0."),
            "{lines}"
        );

        // Another run may begin with these weights.
        let second = run.join("second");
        fs::create_dir_all(&second).unwrap();
        let (path, _) = checkpoint::latest(&run).unwrap().unwrap();
        plan.start = Some(path);
        plan.superbatches = 1;
        train(&second, &plan, find.clone(), 2, &stop).unwrap();
        plan.start = Some(run.join("missing"));
        plan.superbatches = 2;
        fs::remove_dir_all(checkpoint::latest(&second).unwrap().unwrap().0).unwrap();
        assert!(train(&second, &plan, find, 2, &stop).is_err());
        fs::remove_dir_all(&run).unwrap();
    }
}
