//! Training runs, training data, strength tests and engine checks: what the Develop screen does.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use floem::prelude::{Effect, Memo, RwSignal, SignalGet, SignalUpdate, SignalWith, Timer};

use crate::app_core::background;
use crate::app_core::drill::{self, Drill};
use crate::app_core::engine::QuickTournamentEngine;
use crate::app_core::settings::Screen;
use crate::app_core::storage;
use crate::app_core::strength::{self, ATEED_ENGINE, Contender, Tally, TestPlan, TestRecord};
use crate::app_core::tournament_live::now_unix_ms;
use crate::app_core::tournament_setup::TimeControlPreset;
use crate::app_core::training::{self, Checkpoint, Phase, Run, Stage, Workshop};
use crate::app_core::{engine_check, tournament_setup};

use super::state::{AppHandles, AppState};
use super::tuning::TuningState;
use super::{actions, engine_checks};

/// The name the app is started with to download data in a program of its own.
pub const FETCH_DATA: &str = "--fetch-training-data";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    Data,
    #[default]
    Training,
    /// Learning from games against stronger engines.
    Tuning,
    Strength,
    Engines,
    /// Bots that play like a person.
    Positions,
}

impl Tab {
    /// The way of a network comes first, in its order.
    pub const ALL: [Self; 6] = [
        Self::Data,
        Self::Training,
        Self::Tuning,
        Self::Strength,
        Self::Engines,
        Self::Positions,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Training => "Training",
            Self::Data => "Training data",
            Self::Tuning => "Fine-tuning",
            Self::Strength => "Strength tests",
            Self::Engines => "Engines",
            Self::Positions => "Own positions",
        }
    }
}

/// The value a run's curve shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Curve {
    #[default]
    Loss,
    /// The error on positions that training never sees.
    Unseen,
    Speed,
    LearningRate,
    /// Of a player, not of a run.
    Rating,
}

impl Curve {
    pub const ALL: [Self; 4] = [Self::Loss, Self::Unseen, Self::Speed, Self::LearningRate];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Loss => "Loss",
            Self::Unseen => "On unseen positions",
            Self::Speed => "Speed",
            Self::LearningRate => "Learning rate",
            Self::Rating => "Rating",
        }
    }

    /// Nothing where it was not measured.
    pub fn value(self, line: &training::Superbatch) -> Option<f64> {
        Some(match self {
            Self::Loss => f64::from(line.loss),
            Self::Unseen => f64::from(line.unseen?),
            Self::Speed => line.positions_per_second,
            Self::LearningRate => f64::from(line.learning_rate),
            Self::Rating => return None,
        })
    }

    pub fn text(self, value: f64) -> String {
        match self {
            Self::Loss | Self::Unseen => format!("{value:.5}"),
            Self::Speed => format!("{} k/s", (value / 1_000.0).round()),
            Self::LearningRate => format!("{value:.6}"),
            Self::Rating => format!("{value:.0}"),
        }
    }
}

/// A download of training data that is under way.
#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub stage: usize,
    pub bytes: u64,
    pub total: u64,
    pub note: String,
    started: Instant,
    first: Option<u64>,
}

impl Download {
    fn new(stage: usize) -> Self {
        Self {
            stage,
            bytes: 0,
            total: 0,
            note: "Connecting".to_owned(),
            started: Instant::now(),
            first: None,
        }
    }

    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.bytes as f64 / self.total as f64) as f32
        }
    }

    pub fn text(&self) -> String {
        if self.total == 0 {
            return format!("{}…", self.note);
        }
        let mut text = format!(
            "{} of {}",
            training::gigabytes(self.bytes),
            training::gigabytes(self.total)
        );
        let fetched = self.bytes.saturating_sub(self.first.unwrap_or(self.bytes));
        let seconds = self.started.elapsed().as_secs_f64();
        if fetched > 0 && seconds > 5.0 {
            let speed = fetched as f64 / seconds;
            let left = Duration::from_secs_f64((self.total - self.bytes) as f64 / speed);
            text += &format!(
                " · {:.0} MB/s · about {} left",
                speed / 1e6,
                tournament_setup::duration_text(left)
            );
        }
        text
    }

    fn note(&mut self, line: &str) {
        match updater::progress::parse_progress_line(line) {
            Some(progress) => {
                let bytes = progress.bytes.unwrap_or(self.bytes);
                self.first.get_or_insert(bytes);
                self.bytes = bytes;
                self.total = progress.total.unwrap_or(self.total);
            }
            None => self.note = line.trim().to_owned(),
        }
    }
}

/// A strength test that is being played.
#[derive(Clone, Debug)]
pub struct RunningTest {
    pub plan: TestPlan,
    pub tally: Tally,
    pub started: Instant,
    stop: Arc<AtomicBool>,
    pub stopping: bool,
}

impl RunningTest {
    pub fn planned(&self) -> usize {
        2 * self.plan.pairs as usize
    }

    pub fn time_left(&self) -> Duration {
        let left = self.planned().saturating_sub(self.tally.games()) as u32;
        if self.tally.games() == 0 {
            return self.plan.time.typical_game() * left / self.plan.boards.max(1);
        }
        self.started.elapsed() * left / self.tally.games() as u32
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Speed {
    Measuring,
    Known(u64),
    Unknown(String),
}

#[derive(Clone, Copy)]
pub struct DevelopState {
    pub tab: RwSignal<Tab>,
    pub notice: RwSignal<String>,
    /// The program that downloads.
    fetcher: RwSignal<Option<Child>>,
    /// Counts the downloads, so that only the newest one is followed.
    downloads: RwSignal<u64>,
    pub workshop: RwSignal<Workshop>,
    pub runs: RwSignal<Vec<Run>>,
    looks: RwSignal<Looks>,
    /// The run whose details are shown.
    pub run: RwSignal<Option<String>>,
    pub compare: RwSignal<Option<String>>,
    pub curve: RwSignal<Curve>,
    /// Whether the loss is drawn on a log scale.
    pub log_loss: RwSignal<bool>,
    /// Whether the form for a new run is open.
    pub new_run: RwSignal<bool>,
    pub new_name: RwSignal<String>,
    pub new_length: RwSignal<usize>,
    /// Runs that were asked to stop and have not ended yet.
    pub stopping: RwSignal<BTreeSet<String>>,
    pub tuning: TuningState,
    pub has_trainer: RwSignal<bool>,
    pub gpu_missing: RwSignal<bool>,
    pub stages: RwSignal<Vec<Stage>>,
    pub download: RwSignal<Option<Download>>,
    pub tests: RwSignal<Vec<TestRecord>>,
    pub test: RwSignal<Option<RunningTest>>,
    pub candidate: RwSignal<Option<Contender>>,
    pub reference: RwSignal<Option<Contender>>,
    pub test_pairs: RwSignal<u32>,
    pub test_boards: RwSignal<u32>,
    pub test_time: RwSignal<TimeControlPreset>,
    pub speeds: RwSignal<BTreeMap<PathBuf, Speed>>,
}

impl DevelopState {
    pub fn new(folder: Option<&Path>) -> Self {
        Self {
            tab: RwSignal::new(Tab::default()),
            notice: RwSignal::new(String::new()),
            fetcher: RwSignal::new(None),
            downloads: RwSignal::new(0),
            workshop: RwSignal::new(Workshop::find(folder, &storage::workshop_starts())),
            runs: RwSignal::new(Vec::new()),
            looks: RwSignal::new(Looks::default()),
            run: RwSignal::new(None),
            compare: RwSignal::new(None),
            curve: RwSignal::new(Curve::default()),
            log_loss: RwSignal::new(false),
            new_run: RwSignal::new(false),
            new_name: RwSignal::new(String::new()),
            new_length: RwSignal::new(100),
            stopping: RwSignal::new(BTreeSet::new()),
            tuning: TuningState::default(),
            has_trainer: RwSignal::new(false),
            gpu_missing: RwSignal::new(false),
            stages: RwSignal::new(Vec::new()),
            download: RwSignal::new(None),
            tests: RwSignal::new(strength::load_records()),
            test: RwSignal::new(None),
            candidate: RwSignal::new(None),
            reference: RwSignal::new(None),
            test_pairs: RwSignal::new(50),
            test_boards: RwSignal::new(1),
            test_time: RwSignal::new(TimeControlPreset::TenSeconds),
            speeds: RwSignal::new(BTreeMap::new()),
        }
    }

    pub fn shown_run(self) -> Option<Run> {
        let name = self.run.get();
        self.runs.with(|runs| {
            runs.iter()
                .find(|run| Some(&run.name) == name.as_ref())
                .cloned()
        })
    }

    /// The run or the drill that the trainer works on.
    fn at_work(self) -> Option<String> {
        let run = self.runs.with(|runs| {
            let run = runs.iter().find(|run| run.trainer.is_some());
            run.map(|run| run.name.clone())
        });
        run.or_else(|| {
            self.tuning
                .drills
                .with(|drills| Some(drill::running(drills)?.name.clone()))
        })
    }

    pub fn has_data(self) -> bool {
        self.stages
            .with(|stages| stages.iter().any(|stage| stage.ready > 0))
    }
}

/// What the training folder holds at one moment.
struct Look {
    runs: Vec<Run>,
    drills: Vec<Drill>,
    has_trainer: bool,
    gpu_missing: bool,
    stages: Vec<Stage>,
}

/// Counts the looks into the training folder, which can end in another order than they began.
#[derive(Clone, Copy, Default)]
struct Looks {
    begun: u64,
    /// The newest one that was shown, or that something has overtaken.
    settled: u64,
}

impl Looks {
    fn begin(&mut self) -> u64 {
        self.begun += 1;
        self.begun
    }

    /// Whether what this look saw is news.
    fn accept(&mut self, look: u64) -> bool {
        let news = look > self.settled;
        self.settled = self.settled.max(look);
        news
    }

    /// Something has changed that no look so far can know.
    fn outdate(&mut self) {
        self.settled = self.begun;
    }
}

/// Looks at the runs once, and then again and again while they are on the screen or a trainer
/// works.
pub fn watch(state: AppState, handles: AppHandles) {
    let develop = state.develop;
    look(state, &handles);
    let shown = Memo::new(move |_| state.screen.get() == Screen::Ateed);
    let works = Memo::new(move |_| {
        develop
            .runs
            .with(|runs| runs.iter().any(|run| run.trainer.is_some()))
            || develop
                .tuning
                .drills
                .with(|drills| drill::running(drills).is_some())
    });
    let looks = RwSignal::new(false);
    Effect::new(move |before: Option<bool>| {
        let shown_now = shown.get();
        if shown_now && before == Some(false) {
            look(state, &handles);
        }
        if (shown_now || works.get()) && !looks.get_untracked() {
            looks.set(true);
            look_on(state, handles.clone(), shown, works, looks);
        }
        shown_now
    });
}

fn look_on(
    state: AppState,
    handles: AppHandles,
    shown: Memo<bool>,
    works: Memo<bool>,
    looks: RwSignal<bool>,
) {
    let pause = if shown.get_untracked() { 2 } else { 15 };
    Timer::after(Duration::from_secs(pause), move || {
        if !shown.get_untracked() && !works.get_untracked() {
            looks.set(false);
            return;
        }
        look(state, &handles);
        look_on(state, handles, shown, works, looks);
    });
}

/// Reads the training folder in the background.
pub fn look(state: AppState, handles: &AppHandles) {
    let develop = state.develop;
    let workshop = develop.workshop.get_untracked();
    let mut number = 0;
    develop.looks.update(|looks| number = looks.begin());
    let on_done = handles.ui_scope.create_sender(move |look: Look| {
        let mut news = false;
        develop.looks.update(|looks| news = looks.accept(number));
        if news {
            show(develop, look);
        }
    });
    let _ = std::thread::Builder::new()
        .name("mujrim-training-look".to_owned())
        .spawn(move || {
            let working = training::working();
            on_done(Look {
                runs: workshop.runs_beside(&working),
                drills: drill::all_beside(&workshop, &working),
                has_trainer: workshop.trainer().is_some(),
                gpu_missing: training::gpu_software_missing(),
                stages: training::stages(&workshop.data_folder()),
            });
        });
}

/// Tells those who read it only of news.
pub fn set<T: PartialEq + 'static>(signal: RwSignal<T>, value: T) {
    if signal.with_untracked(|now| *now != value) {
        signal.set(value);
    }
}

fn show(develop: DevelopState, look: Look) {
    let ended = |name: &String| {
        !look
            .runs
            .iter()
            .any(|run| run.name == *name && run.trainer.is_some())
    };
    if develop
        .stopping
        .with_untracked(|names| names.iter().any(ended))
    {
        develop
            .stopping
            .update(|names| names.retain(|name| !ended(name)));
    }
    let known = develop.run.with_untracked(|name| {
        name.as_ref()
            .is_some_and(|name| look.runs.iter().any(|run| run.name == *name))
    });
    let first = look.runs.first().map(|run| run.name.clone());
    set(develop.runs, look.runs);
    develop.tuning.show(look.drills);
    set(develop.has_trainer, look.has_trainer);
    set(develop.gpu_missing, look.gpu_missing);
    set(develop.stages, look.stages);
    if !known {
        develop.run.set(first);
    }
}

/// Lets the person choose the folder with the training files.
pub fn choose_folder(state: AppState, handles: &AppHandles) {
    let start = state
        .develop
        .workshop
        .with_untracked(|workshop| workshop.root().to_owned());
    let after = handles.clone();
    let on_done = handles
        .ui_scope
        .create_sender(move |folder: Option<PathBuf>| {
            if let Some(folder) = folder {
                use_folder(state, &after, &folder);
            }
        });
    std::thread::spawn(move || {
        on_done(
            rfd::FileDialog::new()
                .set_title("Folder with gendata/ateed and gendata/corpus")
                .set_directory(start)
                .pick_folder(),
        );
    });
}

pub fn use_folder(state: AppState, handles: &AppHandles, folder: &Path) {
    let chosen = folder.to_string_lossy().into_owned();
    actions::update_settings(state, |settings| settings.training_folder = chosen);
    let develop = state.develop;
    develop.workshop.set(Workshop::at(folder));
    develop.looks.update(Looks::outdate);
    develop.run.set(None);
    develop.compare.set(None);
    develop.runs.set(Vec::new());
    develop.tuning.show(Vec::new());
    look(state, handles);
}

/// Why a run cannot be trained now. None if it can.
pub fn training_obstacle(state: AppState) -> Option<String> {
    let develop = state.develop;
    if let Some(name) = develop.at_work() {
        Some(training::busy(&name))
    } else if !develop.has_trainer.get() {
        Some(develop.workshop.with(Workshop::trainer_missing))
    } else if !develop.has_data() {
        Some(training::NO_DATA.to_owned())
    } else {
        None
    }
}

pub fn start_new_run(state: AppState, handles: &AppHandles) {
    let develop = state.develop;
    let name = develop.new_name.get_untracked().trim().to_owned();
    let taken = develop
        .runs
        .with_untracked(|runs| runs.iter().any(|run| run.name == name));
    if taken {
        develop.notice.set(format!(
            "There is a run “{name}” already. Choose another name."
        ));
        return;
    }
    let length = develop.new_length.get_untracked();
    if train(state, handles, &name, length) {
        develop.new_run.set(false);
        develop.new_name.set(String::new());
        develop.run.set(Some(name));
    }
}

pub fn continue_run(state: AppState, handles: &AppHandles, run: &Run) {
    train(state, handles, &run.name, run.planned());
}

fn train(state: AppState, handles: &AppHandles, name: &str, length: usize) -> bool {
    let develop = state.develop;
    let started = match training_obstacle(state) {
        Some(reason) => Err(reason),
        None => develop
            .workshop
            .with_untracked(|workshop| workshop.start(name, length)),
    };
    after_start(state, handles, started)
}

/// Shows what came of starting the trainer.
pub fn after_start(state: AppState, handles: &AppHandles, started: Result<(), String>) -> bool {
    let develop = state.develop;
    let went = started.is_ok();
    develop.looks.update(Looks::outdate);
    develop.notice.set(started.err().unwrap_or_default());
    // The trainer needs a moment to appear or to give up.
    let handles = handles.clone();
    Timer::after(Duration::from_millis(600), move || look(state, &handles));
    went
}

/// Asks the trainer to save and end. Asked twice, it ends at once.
pub fn stop_run(state: AppState, name: &str) {
    let develop = state.develop;
    let trainer = develop.runs.with_untracked(|runs| {
        runs.iter()
            .find(|run| run.name == name)
            .and_then(|run| run.trainer)
    });
    let Some(trainer) = trainer else {
        return;
    };
    match training::ask_to_stop(trainer) {
        Ok(()) => {
            develop.notice.set(String::new());
            develop.stopping.update(|names| {
                names.insert(name.to_owned());
            });
        }
        Err(error) => develop.notice.set(error),
    }
}

pub fn phase_text(state: AppState, run: &Run) -> String {
    let stopping = state
        .develop
        .stopping
        .with(|names| names.contains(&run.name));
    if stopping && run.phase() == Phase::Training {
        "Stopping after this superbatch".to_owned()
    } else {
        run.phase().label().to_owned()
    }
}

// --- Data ----------------------------------------------------------------------------------

/// Runs instead of the window when the app starts itself to fetch data, so that a download can
/// be stopped at any time. It goes on where it was when it is started again.
pub fn fetch_data(folder: &Path, stage: usize) -> Result<(), String> {
    use updater::progress::{JobProgress, REPORT_INTERVAL, emit_progress};
    let mut last: Option<Instant> = None;
    updater::corpus::fetch_through(
        folder,
        stage,
        |bytes, total| {
            if last.is_none_or(|last| last.elapsed() >= REPORT_INTERVAL) || bytes == total {
                emit_progress(&JobProgress::fetch(bytes, Some(total)));
                last = Some(Instant::now());
            }
        },
        |note| println!("{note}"),
    )
}

pub fn download_stage(state: AppState, handles: &AppHandles, stage: usize) {
    let folder = state.develop.workshop.with_untracked(Workshop::data_folder);
    let mut command = match std::env::current_exe() {
        Ok(app) => Command::new(app),
        Err(error) => {
            state.develop.notice.set(error.to_string());
            return;
        }
    };
    command.arg(FETCH_DATA).arg(folder).arg(stage.to_string());
    download_with(state, handles, stage, command);
}

fn download_with(state: AppState, handles: &AppHandles, stage: usize, mut command: Command) {
    let develop = state.develop;
    if develop.download.with_untracked(Option::is_some) {
        return;
    }
    let spawned = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            develop
                .notice
                .set(format!("The download could not start: {error}"));
            return;
        }
    };
    develop.notice.set(String::new());
    develop.download.set(Some(Download::new(stage)));
    let latest = Arc::new(Mutex::new(Download::new(stage)));
    if let Some(output) = child.stdout.take() {
        let latest = latest.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                latest
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .note(&line);
            }
        });
    }
    let errors = child.stderr.take().map(|mut output| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = output.read_to_string(&mut text);
            text
        })
    });
    develop.fetcher.set(Some(child));
    develop.downloads.update(|number| *number += 1);
    follow_download(state, handles.clone(), latest, errors);
}

fn follow_download(
    state: AppState,
    handles: AppHandles,
    latest: Arc<Mutex<Download>>,
    errors: Option<std::thread::JoinHandle<String>>,
) {
    let develop = state.develop;
    let number = develop.downloads.get_untracked();
    Timer::after(Duration::from_millis(500), move || {
        if develop.downloads.get_untracked() != number {
            return;
        }
        let status = develop
            .fetcher
            .try_update(|child| child.as_mut().map(Child::try_wait))
            .flatten();
        let Some(status) = status else {
            return;
        };
        match status {
            Ok(None) => {
                let now = latest
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                develop.download.set(Some(now));
                follow_download(state, handles, latest, errors);
                return;
            }
            Ok(Some(status)) if status.success() => {
                develop
                    .notice
                    .set("The data is complete and checked.".into());
            }
            Ok(Some(_)) => {
                let said = errors
                    .and_then(|errors| errors.join().ok())
                    .unwrap_or_default();
                let reason = said.trim().lines().last().unwrap_or("it ended early");
                develop.notice.set(format!(
                    "The download ended: {reason}. What has arrived stays; start it again to go on."
                ));
            }
            Err(error) => develop
                .notice
                .set(format!("The download was lost: {error}")),
        }
        develop.fetcher.set(None);
        develop.download.set(None);
        look(state, &handles);
    });
}

/// Ends the program that downloads, if there is one.
pub fn end_download(state: AppState) {
    if let Some(mut child) = state.develop.fetcher.try_update(Option::take).flatten() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn stop_download(state: AppState, handles: &AppHandles) {
    end_download(state);
    state.develop.downloads.update(|number| *number += 1);
    state.develop.download.set(None);
    state
        .develop
        .notice
        .set("The download is paused. Start it again to go on where it was.".to_owned());
    look(state, handles);
}

// --- Strength ------------------------------------------------------------------------------

/// All engines a test can be played with. Networks of runs are added from their checkpoints.
pub fn contenders(state: AppState) -> Vec<Contender> {
    state.installed.with(|installed| {
        let contender = |engine: &QuickTournamentEngine| Contender {
            name: engine.name.clone(),
            path: engine.path.clone(),
            network: None,
        };
        installed.engines.iter().map(contender).collect()
    })
}

/// The installed engine that plays with the networks trained here.
pub fn ateed_engine(state: AppState) -> Option<PathBuf> {
    contenders(state)
        .into_iter()
        .map(|engine| engine.path)
        .find(|path| path.file_stem().is_some_and(|name| name == ATEED_ENGINE))
}

/// Whether the Ateed engine waits for a first network it can play with.
pub fn needs_network(state: AppState) -> bool {
    ateed_engine(state).is_some_and(|engine| {
        state.engine_health.with(|known| {
            matches!(
                known.get(&engine),
                Some(engine_check::EngineHealth::Failed(_))
            )
        })
    })
}

/// Opens the strength tests with the network of a checkpoint as the candidate.
pub fn test_checkpoint(state: AppState, run: &str, saved: &Checkpoint) {
    let develop = state.develop;
    let Some(engine) = ateed_engine(state) else {
        develop.notice.set(format!(
            "{ATEED_ENGINE} is not installed. Put it into the engines/mujrim folder to test networks."
        ));
        return;
    };
    let made = develop
        .workshop
        .with_untracked(|workshop| strength::from_checkpoint(&engine, workshop, run, saved));
    let candidate = match made {
        Ok(candidate) => candidate,
        Err(error) => {
            develop.notice.set(error);
            return;
        }
    };
    develop.notice.set(String::new());
    // The natural opponent is the network in use, and without one the default engine.
    let known = contenders(state);
    let in_use = known
        .iter()
        .find(|side| side.path == engine && works(state, &side.path));
    develop.reference.set(
        in_use
            .or_else(|| known.iter().find(|side| side.path != engine))
            .cloned(),
    );
    develop.candidate.set(Some(candidate));
    develop.tab.set(Tab::Strength);
}

fn works(state: AppState, engine: &Path) -> bool {
    state.engine_health.with_untracked(|known| {
        !matches!(
            known.get(engine),
            Some(engine_check::EngineHealth::Failed(_))
        )
    })
}

/// Why the test cannot start. None if it can.
pub fn test_obstacle(state: AppState) -> Option<String> {
    let develop = state.develop;
    let (Some(one), Some(other)) = (develop.candidate.get(), develop.reference.get()) else {
        return Some("Choose two engines.".to_owned());
    };
    if one.path == other.path {
        return Some("Choose two different engines.".to_owned());
    }
    if develop.test.with(Option::is_some) {
        return Some("A test is running.".to_owned());
    }
    state.engine_health.with(|known| {
        [one, other]
            .iter()
            .find_map(|side| match known.get(&side.path)? {
                engine_check::EngineHealth::Failed(reason) => {
                    Some(format!("{} does not work here: {reason}", side.name))
                }
                _ => None,
            })
    })
}

pub fn start_test(state: AppState, handles: &AppHandles) {
    let develop = state.develop;
    if test_obstacle(state).is_some() {
        return;
    }
    let (Some(candidate), Some(reference)) = (
        develop.candidate.get_untracked(),
        develop.reference.get_untracked(),
    ) else {
        return;
    };
    let plan = TestPlan {
        candidate,
        reference,
        pairs: develop.test_pairs.get_untracked(),
        boards: develop.test_boards.get_untracked(),
        time: develop.test_time.get_untracked(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let latest = Arc::new(Mutex::new(Tally::default()));
    develop.notice.set(String::new());
    develop.test.set(Some(RunningTest {
        plan: plan.clone(),
        tally: Tally::default(),
        started: Instant::now(),
        stop: stop.clone(),
        stopping: false,
    }));
    let started = i64::try_from(now_unix_ms() / 1_000).unwrap_or_default();
    let on_done = handles.ui_scope.create_sender({
        let plan = plan.clone();
        move |(tally, error): (Tally, Option<String>)| {
            develop.test.set(None);
            if tally.games() == 0 {
                develop.notice.set(match error {
                    Some(error) => format!("The test could not be played: {error}"),
                    None => "The test was stopped before a game ended.".to_owned(),
                });
                return;
            }
            develop.tests.update(|tests| {
                tests.insert(
                    0,
                    TestRecord {
                        started,
                        candidate: plan.candidate.name,
                        reference: plan.reference.name,
                        time_control: plan.time.label().to_owned(),
                        planned: 2 * plan.pairs as usize,
                        tally,
                        error,
                        network: plan.candidate.network,
                    },
                );
            });
            keep_tests(develop);
        }
    });
    let shared = latest.clone();
    let worker = std::thread::Builder::new()
        .name("mujrim-strength-test".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            on_done(strength::run(&plan, stop, move |tally| {
                *shared.lock().unwrap_or_else(PoisonError::into_inner) = tally;
            }));
        });
    if let Err(error) = worker {
        develop.test.set(None);
        develop
            .notice
            .set(format!("The test could not start: {error}"));
        return;
    }
    follow_test(develop, latest);
}

fn follow_test(develop: DevelopState, latest: Arc<Mutex<Tally>>) {
    Timer::after(Duration::from_millis(500), move || {
        let tally = *latest.lock().unwrap_or_else(PoisonError::into_inner);
        let runs = develop.test.with_untracked(Option::is_some);
        if runs {
            develop.test.update(|test| {
                if let Some(test) = test {
                    test.tally = tally;
                }
            });
            follow_test(develop, latest);
        }
    });
}

/// Ends the test. The games that are over count.
pub fn stop_test(state: AppState) {
    state.develop.test.update(|test| {
        if let Some(test) = test {
            test.stop.store(true, Ordering::Release);
            test.stopping = true;
        }
    });
}

fn keep_tests(develop: DevelopState) {
    if let Err(error) = develop
        .tests
        .with_untracked(|tests| strength::save_records(tests))
    {
        develop.notice.set(error);
    }
}

pub fn delete_test(state: AppState, started: i64) {
    let develop = state.develop;
    develop
        .tests
        .update(|tests| tests.retain(|test| test.started != started));
    keep_tests(develop);
}

/// Makes the Ateed engine play with a tested network.
pub fn use_network(state: AppState, handles: &AppHandles, network: &Path) {
    let develop = state.develop;
    let Some(engine) = ateed_engine(state) else {
        develop
            .notice
            .set(format!("{ATEED_ENGINE} is not installed."));
        return;
    };
    let network = network.to_owned();
    develop.notice.set("Installing the network…".to_owned());
    change_network(state, handles, engine, move |engine| {
        strength::use_network(engine, &network)
            .map(|()| "Mujrim Ateed now plays with this network.")
    });
}

pub fn use_earlier_network(state: AppState, handles: &AppHandles) {
    if let Some(engine) = ateed_engine(state) {
        change_network(state, handles, engine, |engine| {
            strength::go_back(engine).map(|()| "Mujrim Ateed plays with its earlier network again.")
        });
    }
}

fn change_network(
    state: AppState,
    handles: &AppHandles,
    engine: PathBuf,
    change: impl FnOnce(&Path) -> Result<&'static str, String> + Send + 'static,
) {
    let after = handles.clone();
    let on_done = handles
        .ui_scope
        .create_sender(move |result: Result<&'static str, String>| {
            state
                .develop
                .notice
                .set(result.map_or_else(|error| error, str::to_owned));
            engine_checks::check_again(state, &after);
        });
    std::thread::spawn(move || on_done(change(&engine)));
}

// --- Engines -------------------------------------------------------------------------------

pub fn measure_speed(state: AppState, handles: &AppHandles, engine: PathBuf) {
    let speeds = state.develop.speeds;
    let busy =
        speeds.with_untracked(|speeds| speeds.values().any(|speed| *speed == Speed::Measuring));
    if busy {
        return; // Two at a time would slow each other down.
    }
    speeds.update(|speeds| {
        speeds.insert(engine.clone(), Speed::Measuring);
    });
    let on_done = handles.ui_scope.create_sender({
        let engine = engine.clone();
        move |result: Result<u64, String>| {
            let speed = result.map_or_else(Speed::Unknown, Speed::Known);
            speeds.update(|speeds| {
                speeds.insert(engine, speed);
            });
        }
    });
    std::thread::spawn(move || {
        on_done(background::in_any_case(
            || engine_check::speed(&engine),
            || Err("The measurement broke off.".to_owned()),
        ));
    });
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app_core::storage::test_support::{KNIGHTS, engine, script};
    use crate::app_core::training::test_support::{fake_trainer, saved_run};
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp};

    fn app(prepare: impl FnOnce(&Workshop)) -> TestApp {
        let workshop = Workshop::at(storage::workshop_starts().remove(0));
        prepare(&workshop);
        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| ());
        app.click("Develop");
        app.settle();
        app
    }

    fn wait(app: &mut TestApp, what: &str, done: impl Fn(&TestApp) -> bool) {
        for _ in 0..400 {
            app.settle();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("{what}; the window shows {:?}", app.texts());
    }

    fn text(app: &TestApp, part: &str) -> bool {
        app.texts().iter().any(|text| text.contains(part))
    }

    /// The first file of the first stage arrives. It is empty, but has the right length.
    fn with_data(app: &mut TestApp) {
        let data = Workshop::at(storage::workshop_starts().remove(0)).data_folder();
        let first = &updater::corpus::STAGES[0][0];
        let path = first.path(&data);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the data folder");
        std::fs::File::create(path)
            .and_then(|file| file.set_len(first.size))
            .expect("a data file");
        wait(app, "the data is seen", |app| {
            app.state
                .develop
                .stages
                .with_untracked(|stages| stages.first().is_some_and(|stage| stage.ready == 1))
        });
    }

    #[test]
    fn a_look_that_was_overtaken_is_not_shown() {
        let mut looks = Looks::default();
        let (slow, quick) = (looks.begin(), looks.begin());
        assert!(looks.accept(quick));
        assert!(!looks.accept(slow));
        let before_the_start = looks.begin();
        looks.outdate();
        assert!(!looks.accept(before_the_start));
        let after = looks.begin();
        assert!(looks.accept(after));
    }

    #[test]
    fn a_new_run_trains_stops_and_goes_on() {
        let mut app = app(fake_trainer);
        wait(&mut app, "the trainer is found", |app| {
            app.state.develop.has_trainer.get_untracked()
        });
        app.click("New run");
        assert!(text(&app, "There is no training data yet"));
        with_data(&mut app);
        app.click("Start training");
        assert!(text(&app, "Give the run a name"), "{:?}", app.texts());
        app.state.develop.new_name.set("night".to_owned());
        app.state.develop.new_length.set(30);
        app.click("Start training");
        wait(&mut app, "it trains", |app| {
            app.find("Stop").is_some() && text(app, "of 30")
        });
        assert!(app.find("Continue").is_none());
        app.click("Stop");
        assert!(
            app.shows("Stopping after this superbatch"),
            "{:?}",
            app.texts()
        );
        wait(&mut app, "it stops", |app| app.shows("Continue"));
        let done = |app: &TestApp| {
            app.state
                .develop
                .runs
                .with_untracked(|runs| runs[0].history.len())
        };
        let before = done(&app);
        app.click("Continue");
        wait(&mut app, "it goes on", |app| done(app) > before);
        wait(&mut app, "it finishes", |app| app.shows("Finished"));
        assert_eq!(done(&app), 30);
    }

    #[test]
    fn news_between_press_and_release_do_not_swallow_a_stop() {
        let mut app = app(fake_trainer);
        with_data(&mut app);
        wait(&mut app, "the trainer is found", |app| {
            app.state.develop.has_trainer.get_untracked()
        });
        app.click("New run");
        app.state.develop.new_name.set("night".to_owned());
        app.click("Start training");
        wait(&mut app, "it trains", |app| {
            app.find("Stop").is_some() && text(app, "2 of ")
        });
        let stop = app.find("Stop").unwrap();
        app.window.pointer_down(stop.x, stop.y);
        app.state.develop.runs.update(|runs| {
            runs[0].history.last_mut().unwrap().loss = 0.5;
        });
        app.settle();
        app.window.pointer_up(stop.x, stop.y);
        app.settle();
        assert!(
            app.shows("Stopping after this superbatch"),
            "{:?}",
            app.texts()
        );
        wait(&mut app, "it stops", |app| app.shows("Continue"));
    }

    #[test]
    fn the_curve_of_a_run_is_there_after_a_restart() {
        let app = app(|workshop| {
            saved_run(workshop, "one", &[0.04, 0.03, 0.02], 9);
            saved_run(workshop, "two", &[0.05, 0.04], 9);
        });
        let mut app = app;
        wait(&mut app, "the runs are read", |app| {
            app.shows("two") && app.shows("0.02000")
        });
        assert!(text(&app, "3 of 9"));
        app.click("two");
        assert!(app.shows("0.04000"));
    }

    #[test]
    fn the_loss_can_be_drawn_on_a_log_scale() {
        let mut app = app(|workshop| saved_run(workshop, "one", &[0.1, 0.01, 0.001], 9));
        wait(&mut app, "the run is read", |app| app.shows("Log scale"));
        assert!(!app.shows("0.01000"), "{:?}", app.texts());
        app.click("Log scale");
        assert!(app.shows("0.01000"), "the middle of 0.1 and 0.001");
        app.click("Speed");
        assert!(!app.shows("Log scale"), "only the loss has one");
        app.click("Loss");
        assert!(app.shows("0.01000"), "the choice is kept");
    }

    #[test]
    fn a_failed_download_says_what_happened() {
        let mut app = app(|_| ());
        let program = script(
            "download",
            "echo 'fetching a.binpack'; echo 'not enough space: 3 GB free' >&2; exit 1",
        );
        app.click("Training data");
        download_with(app.state, &app.handles, 1, Command::new(program));
        app.settle();
        wait(&mut app, "it fails", |app| {
            text(app, "not enough space: 3 GB free")
        });
        assert!(app.state.develop.download.with_untracked(Option::is_none));
    }

    #[test]
    fn a_download_begun_again_is_followed_once() {
        let mut app = app(|_| ());
        app.click("Training data");
        let slow = script("slow", "exec sleep 30");
        download_with(app.state, &app.handles, 1, Command::new(slow));
        stop_download(app.state, &app.handles);
        let quick = script("quick", "echo 'the disk is full' >&2; exit 1");
        download_with(app.state, &app.handles, 2, Command::new(quick));
        let develop = app.state.develop;
        assert_eq!(develop.downloads.get_untracked(), 3);
        wait(&mut app, "it fails", |app| text(app, "the disk is full"));
        assert!(develop.download.with_untracked(Option::is_none));
    }

    #[test]
    fn progress_lines_move_the_bar_of_a_download() {
        let mut download = Download::new(2);
        assert_eq!(download.text(), "Connecting…");
        let line = updater::progress::format_progress(&updater::progress::JobProgress::fetch(
            5_000_000_000,
            Some(20_000_000_000),
        ));
        download.note(&line);
        assert_eq!(download.text(), "5 GB of 20 GB");
        assert_eq!(download.fraction(), 0.25);
    }

    #[test]
    fn a_checkpoint_is_tested_and_the_result_kept() {
        engine(ATEED_ENGINE, KNIGHTS);
        engine("other", KNIGHTS);
        let mut app = app(|workshop| saved_run(workshop, "one", &[0.04, 0.03], 9));
        wait(&mut app, "the run is read", |app| text(app, "2 of 9"));
        let middle = floem::kurbo::Point::new(640.0, 500.0);
        app.scroll_to(middle, "Test");
        app.click("Test");
        assert_eq!(
            app.state.develop.tab.get_untracked(),
            Tab::Strength,
            "{:?}",
            app.state.develop.notice.get_untracked()
        );
        assert!(app.shows("Ateed · one · superbatch 2"), "{:?}", app.texts());
        app.state.develop.test_pairs.set(2);
        app.settle();
        app.click("Start test");
        wait(&mut app, "it ends", |app| {
            app.state
                .develop
                .tests
                .with_untracked(|tests| !tests.is_empty())
        });
        assert_eq!(strength::load_records().len(), 1);
        assert!(text(&app, "4 games"), "{:?}", app.texts());
        // Four games prove nothing, so the network is not offered.
        assert!(!app.shows("Use this network"));
        app.state.develop.tests.update(|tests| {
            tests[0].tally = Tally {
                wins: 60,
                draws: 30,
                losses: 10,
            };
        });
        app.settle();
        app.scroll_to(middle, "Use this network");
        app.click("Use this network");
        app.click("Use it");
        wait(&mut app, "it is installed", |app| {
            app.shows("Mujrim Ateed now plays with this network.")
        });
        let engine = ateed_engine(app.state).unwrap();
        let network = std::fs::read(engine.with_file_name("nnue").join(training::NETWORK));
        assert_eq!(network.unwrap(), b"one");
    }

    #[test]
    fn the_first_network_is_offered_without_a_gain() {
        engine(ATEED_ENGINE, "exit 3");
        let mut app = app(|_| ());
        app.state.develop.tests.set(vec![TestRecord {
            started: 1,
            candidate: "Ateed · one".to_owned(),
            reference: "other".to_owned(),
            time_control: "x".to_owned(),
            planned: 4,
            tally: Tally {
                wins: 0,
                draws: 0,
                losses: 4,
            },
            error: None,
            network: Some(PathBuf::from("one/ateed.nnue")),
        }]);
        assert!(!needs_network(app.state), "nothing is known yet");
        app.click("Strength tests");
        wait(&mut app, "the engine is checked", |app| {
            app.shows("Use this network")
        });
    }

    #[test]
    fn engines_show_their_facts_and_speed() {
        engine("ada", KNIGHTS);
        let mut app = app(|_| ());
        app.click("Engines");
        wait(&mut app, "it is checked", |app| text(app, "Ready in"));
        assert!(text(&app, "Knights"), "{:?}", app.texts());
        app.click("Measure speed");
        wait(&mut app, "it is measured", |app| {
            text(app, "900 positions/s")
        });
    }
}
