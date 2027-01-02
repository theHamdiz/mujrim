//! Training runs of the Ateed network, as their folders on disk describe them.
//!
//! The trainer is a program of its own and goes on when the window closes. What a run is doing is
//! therefore always read from its folder and from the list of running programs.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;
use updater::corpus;

/// Installs what a training build needs for an AMD card.
pub const GPU_SETUP: &str = "sudo pacman -S --needed hip-runtime-amd hipblas rocminfo";
pub const NETWORK: &str = "ateed.nnue";

const TRAINER: &str = "mujrim-distill";
const RUNS: &str = "gendata/ateed";
const ROCM_LIBRARIES: &str = "/opt/rocm/lib";
/// Written into the log before each start, so that older messages are not taken for new ones.
const LOG_START: &str = "--- started from the app ---";

/// One line of `progress.jsonl`: a superbatch that is done.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Superbatch {
    pub superbatch: usize,
    pub superbatches: usize,
    pub positions: u64,
    pub loss: f32,
    /// The error on positions that training never sees, measured where a network was saved.
    #[serde(default)]
    pub unseen: Option<f32>,
    pub positions_per_second: f64,
    pub learning_rate: f32,
    pub checkpoint: Option<String>,
}

/// The settings a run was started with. They stay the same when it continues.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Plan {
    pub superbatches: usize,
    pub batch_size: u64,
    pub batches_per_superbatch: u64,
}

impl Plan {
    pub const fn superbatch_size(&self) -> u64 {
        self.batch_size.saturating_mul(self.batches_per_superbatch)
    }
}

/// A network that was saved during a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub superbatch: usize,
    pub folder: PathBuf,
}

impl Checkpoint {
    pub fn network(&self) -> PathBuf {
        self.folder.join(NETWORK)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Has a plan, but no superbatch is done.
    New,
    Training,
    Stopped,
    Finished,
}

impl Phase {
    pub const fn label(self) -> &'static str {
        match self {
            Self::New => "Not started",
            Self::Training => "Training",
            Self::Stopped => "Stopped",
            Self::Finished => "Finished",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub name: String,
    pub folder: PathBuf,
    pub plan: Option<Plan>,
    /// Ordered, each superbatch once.
    pub history: Vec<Superbatch>,
    /// The newest first.
    pub checkpoints: Vec<Checkpoint>,
    /// The program that is training it now.
    pub trainer: Option<u32>,
    /// What the trainer said last, unless it only reported progress.
    pub message: Option<String>,
}

impl Run {
    pub fn done(&self) -> usize {
        self.history.last().map_or(0, |last| last.superbatch)
    }

    pub fn planned(&self) -> usize {
        self.plan
            .map(|plan| plan.superbatches)
            .or_else(|| self.history.last().map(|last| last.superbatches))
            .unwrap_or(0)
    }

    pub fn phase(&self) -> Phase {
        let done = self.done();
        if self.trainer.is_some() {
            Phase::Training
        } else if done > 0 && done >= self.planned() {
            Phase::Finished
        } else if done > 0 {
            Phase::Stopped
        } else {
            Phase::New
        }
    }

    pub fn fraction(&self) -> f32 {
        match self.planned() {
            0 => 0.0,
            planned => (self.done() as f32 / planned as f32).min(1.0),
        }
    }

    /// Positions a second over the last few superbatches.
    pub fn speed(&self) -> Option<f64> {
        let recent = &self.history[self.history.len().saturating_sub(5)..];
        let total: f64 = recent.iter().map(|line| line.positions_per_second).sum();
        (total > 0.0).then_some(total / recent.len() as f64)
    }

    pub fn time_left(&self) -> Option<Duration> {
        let left = self.planned().saturating_sub(self.done()) as f64;
        let positions = left * self.plan?.superbatch_size() as f64;
        Duration::try_from_secs_f64(positions / self.speed()?).ok()
    }

    /// The saved superbatch with the smallest error on positions that training never sees.
    pub fn best(&self) -> Option<usize> {
        let saved = |line: &&Superbatch| {
            let wanted = line.superbatch;
            self.checkpoints
                .iter()
                .any(|saved| saved.superbatch == wanted)
        };
        let measured = self.history.iter().filter(saved);
        let best = measured
            .filter_map(|line| Some((line.superbatch, line.unseen?)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        best.map(|(superbatch, _)| superbatch)
    }

    /// How much the loss fell over the last ten superbatches, in per cent.
    pub fn recent_gain(&self) -> Option<f32> {
        let last = self.history.last()?;
        let before = self.history.iter().rev().nth(10)?;
        (before.loss > 0.0).then_some((before.loss - last.loss) / before.loss * 100.0)
    }
}

/// Reads the lines of a progress file. A superbatch that was done twice after a crash counts as
/// it went the last time.
pub fn parse_history(text: &str) -> Vec<Superbatch> {
    let mut lines = BTreeMap::new();
    for line in text.lines().filter_map(parse_line) {
        lines.insert(line.superbatch, line);
    }
    lines.into_values().collect()
}

fn parse_line(line: &str) -> Option<Superbatch> {
    let line: Superbatch = serde_json::from_str(line.trim()).ok()?;
    (line.superbatch > 0 && line.loss.is_finite()).then_some(line)
}

/// The folder that holds the training runs, the data and the trainer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workshop {
    root: PathBuf,
}

impl Workshop {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The folder from the settings, else the first one at or above `starts` with training files.
    pub fn find(chosen: Option<&Path>, starts: &[PathBuf]) -> Self {
        if let Some(chosen) = chosen {
            return Self::at(chosen);
        }
        starts
            .iter()
            .flat_map(|start| start.ancestors())
            .map(Self::at)
            .find(|place| place.runs_folder().is_dir() || place.data_folder().is_dir())
            .or_else(|| starts.first().map(Self::at))
            .unwrap_or_else(|| Self::at("."))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn runs_folder(&self) -> PathBuf {
        self.root.join(RUNS)
    }

    pub fn data_folder(&self) -> PathBuf {
        self.root.join(corpus::CORPUS_DIR)
    }

    /// Where engines with a network of their own are put together for tests.
    pub fn tests_folder(&self) -> PathBuf {
        self.root.join("gendata/ateed-tests")
    }

    /// The log of the work in `place`, a folder below the root. It lies beside that folder.
    fn log(&self, place: &str) -> PathBuf {
        self.root.join(format!("{place}.log"))
    }

    /// What the trainer said last about the work in `place`, if it was no progress.
    pub fn last_words(&self, place: &str) -> Option<String> {
        last_message(&log_tail(&self.log(place)))
    }

    /// The trainer, looked for beside the runs and then beside the app.
    pub fn trainer(&self) -> Option<PathBuf> {
        let name = format!("{TRAINER}{}", std::env::consts::EXE_SUFFIX);
        let beside_app = std::env::current_exe().ok();
        let beside_app = beside_app.as_deref().and_then(Path::parent);
        [Some(self.runs_folder()), beside_app.map(Path::to_path_buf)]
            .into_iter()
            .flatten()
            .map(|folder| folder.join(&name))
            .find(|path| path.is_file())
    }

    /// All runs, the ones that are training first and then by name.
    pub fn runs(&self) -> Vec<Run> {
        self.runs_beside(&working())
    }

    /// The same for somebody who has already asked what is [`working`].
    pub fn runs_beside(&self, training: &[(u32, PathBuf)]) -> Vec<Run> {
        let mut runs: Vec<Run> = fs::read_dir(self.runs_folder())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().join("plan.json").is_file())
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                Some(self.run(&name, training))
            })
            .collect();
        runs.sort_by(|a, b| {
            let idle = |run: &Run| run.trainer.is_none();
            idle(a).cmp(&idle(b)).then_with(|| a.name.cmp(&b.name))
        });
        runs
    }

    fn run(&self, name: &str, training: &[(u32, PathBuf)]) -> Run {
        let folder = self.runs_folder().join(name);
        let read = |file: &str| fs::read_to_string(folder.join(file)).unwrap_or_default();
        Run {
            name: name.to_owned(),
            plan: serde_json::from_str(&read("plan.json")).ok(),
            history: parse_history(&read("progress.jsonl")),
            checkpoints: checkpoints(&folder),
            trainer: works_on(&folder, training),
            message: self.last_words(&place(name)),
            folder,
        }
    }

    /// Starts a run, or continues it. `superbatches` is the length of a new run.
    pub fn start(&self, run: &str, superbatches: usize) -> Result<(), String> {
        check_name(run)?;
        let length = ["--superbatches".into(), superbatches.to_string().into()];
        self.launch("train", &place(run), length)
    }

    /// Lets the trainer do `job` in `place`, a folder below the root. The card has room for one.
    pub fn launch(
        &self,
        job: &str,
        place: &str,
        arguments: impl IntoIterator<Item = OsString>,
    ) -> Result<(), String> {
        let trainer = self.trainer().ok_or_else(|| self.trainer_missing())?;
        if let Some(name) = self.at_work() {
            return Err(busy(&name));
        }
        let named = |what: &str, error: std::io::Error| format!("{what}: {error}");
        let folder = self.root.join(place);
        fs::create_dir_all(&folder)
            .map_err(|error| named("The folder could not be made", error))?;
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log(place))
            .map_err(|error| named("The log could not be opened", error))?;
        writeln!(log, "{LOG_START}")
            .map_err(|error| named("The log could not be written", error))?;
        let errors = log
            .try_clone()
            .map_err(|error| named("The log could not be opened", error))?;
        let mut command = trainer_command(&trainer, &self.root, job, place, arguments);
        command.stdin(Stdio::null()).stdout(log).stderr(errors);
        let child = command
            .spawn()
            .map_err(|error| named(&format!("{} could not start", trainer.display()), error))?;
        programs::remember(folder, child);
        Ok(())
    }

    /// Waits until the trainer has written down what the work in `place` is, before which nothing
    /// lists it. One that ended first says why.
    pub fn until_planned(&self, place: &str) -> Result<(), String> {
        let folder = self.root.join(place);
        for _ in 0..400 {
            let works = works_on(&folder, &working()).is_some();
            if folder.join("plan.json").is_file() {
                return Ok(());
            }
            if !works {
                let why = self.last_words(place);
                return Err(why.unwrap_or_else(|| "The trainer ended at once.".to_owned()));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    /// The run or drill below this root that the trainer works on at this moment.
    fn at_work(&self) -> Option<String> {
        let place = self.root.join("gendata");
        let real = place.canonicalize().unwrap_or_else(|_| place.clone());
        working().into_iter().find_map(|(_, folder)| {
            let inside = folder.starts_with(&real) || folder.starts_with(&place);
            let name = folder.file_name().filter(|_| inside)?;
            Some(name.to_string_lossy().into_owned())
        })
    }

    pub fn trainer_missing(&self) -> String {
        format!(
            "The trainer was not found. Build mujrim-distill for your GPU and put it into {}.",
            self.runs_folder().display()
        )
    }
}

/// The folder of a run below the root.
pub fn place(run: &str) -> String {
    format!("{RUNS}/{run}")
}

/// Why no run can start in a folder without data.
pub const NO_DATA: &str =
    "There is no training data yet. Download the first stage under Training data.";

/// Why nothing else can start while the trainer works on `name`.
pub fn busy(name: &str) -> String {
    format!("“{name}” is being trained. The card can train one network at a time.")
}

/// Process ids of all trainers, and the folders they work in.
pub fn working() -> Vec<(u32, PathBuf)> {
    programs::working()
}

/// Which of them works in `folder`.
pub fn works_on(folder: &Path, working: &[(u32, PathBuf)]) -> Option<u32> {
    let real = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
    let found = working
        .iter()
        .find(|(_, place)| *place == real || place == folder);
    found.map(|(pid, _)| *pid)
}

/// The data is named relative to the root in saved runs, so the trainer always starts there.
fn trainer_command(
    trainer: &Path,
    root: &Path,
    job: &str,
    place: &str,
    arguments: impl IntoIterator<Item = OsString>,
) -> Command {
    let mut command = Command::new(trainer);
    command
        .current_dir(root)
        .args([job, place])
        .args(arguments)
        // ROCm hides newer cards from programs that ask for another generation.
        .env_remove("HSA_OVERRIDE_GFX_VERSION");
    if Path::new(ROCM_LIBRARIES).is_dir() {
        let known = std::env::var_os("LD_LIBRARY_PATH").filter(|paths| !paths.is_empty());
        let paths = std::iter::once(PathBuf::from(ROCM_LIBRARIES)).chain(
            known
                .iter()
                .flat_map(std::env::split_paths)
                .filter(|path| path != Path::new(ROCM_LIBRARIES)),
        );
        if let Ok(paths) = std::env::join_paths(paths) {
            command.env("LD_LIBRARY_PATH", paths);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // It outlives the window, and a Ctrl-C meant for the app does not reach it.
        command.process_group(0);
    }
    command
}

/// Asks the trainer to end. The first time it finishes its superbatch and saves; asked again
/// it ends at once.
pub fn ask_to_stop(trainer: u32) -> Result<(), String> {
    let (program, args) = super::ateed_studio::cli_signal_command(
        trainer,
        super::ateed_studio::CliProcessSignal::Stop,
    );
    if cfg!(not(unix)) {
        return Err("Press Ctrl-C in the window of the trainer to stop it.".to_owned());
    }
    match Command::new(program)
        .args(args)
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err("The trainer has ended already.".to_owned()),
        Err(error) => Err(format!("The trainer could not be asked to stop: {error}")),
    }
}

/// A name that is safe as a folder on every system.
pub fn check_name(name: &str) -> Result<(), String> {
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if name.is_empty() {
        Err("Give the run a name.".to_owned())
    } else if name.starts_with('.') || !name.chars().all(fits) {
        Err("Use only letters, digits, “-”, “_” and “.” in the name.".to_owned())
    } else {
        Ok(())
    }
}

/// What to do about a trainer that cannot use the graphics card, if that is the problem.
pub fn gpu_advice(message: &str) -> Option<String> {
    let problem = [
        "no usable GPU",
        "the GPU failed",
        "error while loading shared",
    ]
    .iter()
    .any(|sign| message.contains(sign));
    problem.then(|| format!("The GPU software may be missing. Install it with: {GPU_SETUP}"))
}

/// Said before anything is started: whether this computer lacks the software for AMD cards.
pub fn gpu_software_missing() -> bool {
    cfg!(target_os = "linux")
        && ["libamdhip64.so", "libhipblas.so"].iter().any(|library| {
            !["/opt/rocm/lib", "/usr/lib", "/usr/lib64"]
                .iter()
                .any(|folder| Path::new(folder).join(library).exists())
        })
}

fn checkpoints(run: &Path) -> Vec<Checkpoint> {
    let mut found: Vec<Checkpoint> = fs::read_dir(run)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let superbatch = name.to_str()?.strip_prefix("checkpoint-")?.parse().ok()?;
            let folder = entry.path();
            folder
                .join(NETWORK)
                .is_file()
                .then_some(Checkpoint { superbatch, folder })
        })
        .collect();
    found.sort_by_key(|checkpoint| std::cmp::Reverse(checkpoint.superbatch));
    found
}

fn log_tail(path: &Path) -> String {
    const TAIL: u64 = 16 * 1024;
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(TAIL)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
}

/// What the trainer said since its last start, without progress and plain announcements.
fn last_message(log: &str) -> Option<String> {
    let recent = log.rsplit(LOG_START).next().unwrap_or(log);
    let ordinary = [
        "Stopping a",
        "Stopped",
        "Continuing after",
        "The run is complete",
        "The new network",
        "New against old",
        "practice ",
        "duel ",
        "stranger ",
    ];
    let last = recent
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let said = parse_line(last).is_none()
        && !last.starts_with('{')
        && !ordinary.iter().any(|start| last.starts_with(start));
    said.then(|| last.to_owned())
}

/// The trainers that are running, whoever started them.
mod programs {
    use super::{Child, Mutex, Path, PathBuf, TRAINER, fs};

    static STARTED: Mutex<Vec<(PathBuf, Child)>> = Mutex::new(Vec::new());

    fn started() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Child)>> {
        STARTED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn remember(run: PathBuf, child: Child) {
        started().push((run, child));
    }

    /// Process ids and the folders of their runs.
    pub fn working() -> Vec<(u32, PathBuf)> {
        let mut started = started();
        // Asking for the status also clears away the ones that have ended.
        started.retain_mut(|(_, child)| matches!(child.try_wait(), Ok(None)));
        let mut found: Vec<_> = started
            .iter()
            .map(|(run, child)| (child.id(), run.clone()))
            .collect();
        found.extend(running_elsewhere());
        found
    }

    /// Reads the table of programs, which only Linux offers as files.
    fn running_elsewhere() -> Vec<(u32, PathBuf)> {
        fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let pid = entry.file_name().to_str()?.parse().ok()?;
                Some((pid, run_of(&entry.path())?))
            })
            .collect()
    }

    fn run_of(process: &Path) -> Option<PathBuf> {
        let line = fs::read(process.join("cmdline")).ok()?;
        let mut words = line.split(|byte| *byte == 0).map(String::from_utf8_lossy);
        let program = words.next()?;
        // A copy such as `mujrim-distill-2` trains just as well.
        let name = Path::new(program.as_ref()).file_name()?.to_str()?;
        if !name.starts_with(TRAINER) || !matches!(&*words.next()?, "train" | "drill") {
            return None;
        }
        let run = process.join("cwd").join(words.next()?.as_ref());
        run.canonicalize().ok()
    }
}

/// How far one stage of the training data has arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    pub number: usize,
    pub files: usize,
    pub ready: usize,
    pub bytes: u64,
}

impl Stage {
    pub const fn is_ready(&self) -> bool {
        self.ready == self.files
    }
}

pub fn stages(data: &Path) -> Vec<Stage> {
    corpus::STAGES
        .iter()
        .enumerate()
        .map(|(index, files)| Stage {
            number: index + 1,
            files: files.len(),
            ready: files.iter().filter(|file| file.is_ready(data)).count(),
            bytes: files.iter().map(|file| file.size).sum(),
        })
        .collect()
}

/// "1.2 billion", "345 million" or "12,300".
pub fn count_text(count: u64) -> String {
    match count {
        1_000_000_000.. => format!("{:.1} billion", count as f64 / 1e9),
        1_000_000.. => format!("{} million", count / 1_000_000),
        1_000.. => format!("{},{:03}", count / 1_000, count % 1_000),
        _ => count.to_string(),
    }
}

pub fn gigabytes(bytes: u64) -> String {
    format!("{:.0} GB", bytes as f64 / 1e9)
}

#[cfg(test)]
pub mod test_support {
    use super::*;

    pub fn line(superbatch: usize, superbatches: usize, loss: f32) -> String {
        format!(
            "{{\"superbatch\":{superbatch},\"superbatches\":{superbatches},\"positions\":{},\
             \"loss\":{loss},\"positions_per_second\":500000.0,\"learning_rate\":0.001,\
             \"checkpoint\":null}}\n",
            superbatch * 1_000
        )
    }

    pub fn plan(superbatches: usize) -> String {
        format!(
            "{{\"superbatches\":{superbatches},\"batch_size\":100,\"batches_per_superbatch\":10}}"
        )
    }

    /// A run on disk with a saved network after its last superbatch.
    pub fn saved_run(workshop: &Workshop, name: &str, losses: &[f32], superbatches: usize) {
        let folder = workshop.runs_folder().join(name);
        let last = folder.join(format!("checkpoint-{:06}", losses.len()));
        fs::create_dir_all(&last).unwrap();
        fs::write(folder.join("plan.json"), plan(superbatches)).unwrap();
        fs::write(last.join(NETWORK), name).unwrap();
        let lines: String = losses
            .iter()
            .enumerate()
            .map(|(index, loss)| line(index + 1, superbatches, *loss))
            .collect();
        fs::write(folder.join("progress.jsonl"), lines).unwrap();
    }

    /// A trainer that keeps the rules of the real one, but needs no GPU: a superbatch takes a
    /// tenth of a second, and a request to stop is met after it. A new run waits in its third
    /// superbatch for that request, however long the test takes to make it, but not longer than
    /// the folder of the test exists.
    #[cfg(unix)]
    pub fn fake_trainer(workshop: &Workshop) {
        let body = r#"if [ "$1" = drill ]; then
  run=$2; say() { echo "$2" > "$run/$1.part"; mv "$run/$1.part" "$run/$1.json"; }
  trap 'echo "Stopped. The same command continues."; exit 0' TERM
  if [ -f "$run/plan.json" ]; then say verdict "$(cat "$run/../verdict")"; exit 0; fi
  say plan "{\"student\":\"$4\",\"teachers\":[\"$6\"],\"judge\":null,\"stranger\":null,\"games\":100,\"match_games\":200}"
  say status '{"step":"practice","done":10,"total":100}'; echo "practice 10 of 100"
  while [ -d "$run" ]; do sleep 0.1; done; exit 1
fi
[ "$1" = train ] || exit 2
[ -n "$HSA_OVERRIDE_GFX_VERSION" ] && { echo "no usable GPU: hidden" >&2; exit 1; }
stop=; trap 'stop=1; echo "Stopping after this superbatch. Once more to stop at once." >&2' TERM
run=$2; total=$4; mkdir -p "$run"
[ -f "$run/plan.json" ] || echo "{\"superbatches\":$total,\"batch_size\":100,\"batches_per_superbatch\":10}" > "$run/plan.json"
total=$(sed 's/.*"superbatches":\([0-9]*\).*/\1/' "$run/plan.json")
done=$(ls "$run" | sed -n 's/checkpoint-0*\([0-9][0-9]*\)$/\1/p' | sort -n | tail -1); done=${done:-0}; first=$done
i=0; while [ $i -lt 2000 ]; do echo "warning $i: a card this old is slow" >&2; i=$((i+1)); done
while [ "$done" -lt "$total" ]; do
  while [ "$first$done" = 02 ] && [ -z "$stop" ]; do [ -d "$run" ] || exit 1; sleep 0.1; done
  [ -n "$stop" ] && sleep 2; while [ -e "$run/hold" ]; do sleep 0.1; done
  sleep 0.1; done=$((done+1)); c=$(printf 'checkpoint-%06d' $done)
  mkdir -p "$run/$c"; echo net > "$run/$c/ateed.nnue"; echo '{}' > "$run/$c/state.json"
  l="{\"superbatch\":$done,\"superbatches\":$total,\"positions\":$((done*1000)),\"loss\":0.0$((99-done)),\"positions_per_second\":10000,\"learning_rate\":0.001,\"checkpoint\":\"$c\"}"
  echo "$l"; echo "$l" >> "$run/progress.jsonl"
  [ -n "$stop" ] && { echo "Stopped after superbatch $done. The same command continues."; exit 0; }
done
echo "The run is complete.""#;
        install(workshop, body);
        let drills = workshop.root().join("gendata/drills");
        fs::create_dir_all(&drills).unwrap();
        let verdict = crate::app_core::drill::test_support::sample("verdict");
        fs::write(drills.join("verdict"), verdict).unwrap();
    }

    /// Puts a shell script in the place of the trainer. A shell shows its own name in the list of
    /// programs, so the child is found because the app remembers it.
    #[cfg(unix)]
    pub fn install(workshop: &Workshop, body: &str) {
        let script = crate::app_core::storage::test_support::script("trainer", body);
        fs::create_dir_all(workshop.runs_folder()).unwrap();
        fs::copy(script, workshop.runs_folder().join(TRAINER)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{line, saved_run};
    use super::*;
    use crate::app_core::storage;

    fn workshop() -> Workshop {
        Workshop::at(storage::data_dir().join("workshop"))
    }

    fn only(workshop: &Workshop) -> Run {
        let mut runs = workshop.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        runs.remove(0)
    }

    #[cfg(unix)]
    fn wait(workshop: &Workshop, what: &str, done: impl Fn(&Run) -> bool) -> Run {
        for _ in 0..400 {
            if let Some(run) = workshop.runs().into_iter().next().filter(|run| done(run)) {
                return run;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("{what}: {:?}", workshop.runs());
    }

    #[test]
    fn a_repeated_superbatch_counts_as_it_went_the_last_time() {
        let text = [line(1, 9, 0.5), line(2, 9, 0.4), line(3, 9, 0.3)].concat()
            + "plain text\n{\"superbatch\":\n"
            + &line(2, 9, 0.35)
            + &line(3, 9, 0.25);
        let history = parse_history(&text);
        let losses: Vec<_> = history.iter().map(|line| line.loss).collect();
        assert_eq!(losses, [0.5, 0.35, 0.25]);
    }

    #[test]
    fn a_run_tells_how_far_it_is_and_how_long_it_needs() {
        let workshop = workshop();
        saved_run(&workshop, "first", &[0.5, 0.4, 0.3], 10);
        let run = only(&workshop);
        assert_eq!(
            (run.done(), run.planned(), run.phase()),
            (3, 10, Phase::Stopped)
        );
        // 7 superbatches of 1000 positions at half a million a second.
        assert_eq!(run.time_left(), Some(Duration::from_millis(14)));
        let mut endless = run.clone();
        endless.history[2].positions_per_second = f64::MIN_POSITIVE;
        endless.history.drain(..2);
        assert_eq!(endless.time_left(), None, "longer than can be said");
        assert_eq!(run.checkpoints[0].superbatch, 3);
        assert!(run.checkpoints[0].network().is_file());

        fs::create_dir_all(run.folder.join("checkpoint.partial")).unwrap();
        fs::create_dir_all(run.folder.join("checkpoint-000004")).unwrap();
        assert_eq!(
            only(&workshop).checkpoints.len(),
            1,
            "unfinished ones do not count"
        );
        saved_run(&workshop, "first", &[0.5, 0.4], 2);
        assert_eq!(only(&workshop).phase(), Phase::Finished);
    }

    #[test]
    fn the_folder_is_found_above_the_app() {
        let root = storage::data_dir().join("project");
        let app = root.join("dist/linux");
        fs::create_dir_all(&app).unwrap();
        let find = |chosen: Option<&Path>| Workshop::find(chosen, std::slice::from_ref(&app));
        assert_eq!(find(None).root(), app, "nothing is there yet");
        fs::create_dir_all(root.join(RUNS)).unwrap();
        assert_eq!(find(None).root(), root);
        assert_eq!(find(Some(Path::new("/else"))).root(), Path::new("/else"));
    }

    #[test]
    fn names_that_would_leave_the_folder_are_refused() {
        for name in ["", "../x", "a b", "a/b", ".hidden"] {
            assert!(check_name(name).is_err(), "{name}");
        }
        assert_eq!(check_name("stage-1_b.2"), Ok(()));
    }

    #[test]
    fn only_messages_since_the_last_start_count() {
        let log = format!(
            "{LOG_START}\nno usable GPU: gone\n{LOG_START}\n{}",
            line(1, 2, 0.1)
        );
        assert_eq!(last_message(&log), None);
        let log = format!("{log}the GPU failed: out of memory\n");
        let message = last_message(&log).unwrap();
        assert_eq!(message, "the GPU failed: out of memory");
        assert!(gpu_advice(&message).unwrap().contains(GPU_SETUP));
        assert_eq!(gpu_advice("no space left on the disk"), None);
        assert_eq!(
            last_message("Stopped after superbatch 4. The same command continues."),
            None
        );
    }

    #[test]
    fn stages_say_what_is_on_the_disk() {
        let data = workshop().data_folder();
        let stages = stages(&data);
        assert_eq!(stages.len(), corpus::STAGES.len());
        assert!(
            stages
                .iter()
                .all(|stage| stage.ready == 0 && stage.bytes > 0)
        );
        assert!(!stages[0].is_ready());
    }

    #[test]
    fn counts_are_short() {
        assert_eq!(count_text(1_100_087_296), "1.1 billion");
        assert_eq!(count_text(573_081), "573,081");
        assert_eq!(count_text(24_000_000), "24 million");
    }

    #[test]
    fn the_trainer_starts_in_the_root_without_the_forced_card() {
        let command = trainer_command(
            Path::new("/t"),
            Path::new("/root"),
            "train",
            "gendata/ateed/first",
            ["--superbatches".into(), "40".into()],
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("/root")));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            ["train", "gendata/ateed/first", "--superbatches", "40"]
        );
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == "HSA_OVERRIDE_GFX_VERSION" && value.is_none())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_run_trains_stops_after_a_superbatch_and_goes_on() {
        let workshop = workshop();
        test_support::fake_trainer(&workshop);
        workshop.start("first", 12).unwrap();
        let run = wait(&workshop, "it trains", |run| {
            run.phase() == Phase::Training && run.done() >= 2
        });
        assert_eq!(workshop.start("first", 12).unwrap_err(), busy("first"));
        assert_eq!(workshop.start("second", 12).unwrap_err(), busy("first"));
        assert_eq!(workshop.runs().len(), 1, "nothing is left of the second");
        ask_to_stop(run.trainer.unwrap()).unwrap();
        let stopped = wait(&workshop, "it stops", |run| run.phase() == Phase::Stopped);
        assert_eq!(stopped.message, None);
        assert_eq!(
            stopped.checkpoints[0].superbatch,
            stopped.done(),
            "the last one is saved"
        );
        assert!(stopped.done() < 12);

        // Another length does not change a run that has begun.
        workshop.start("first", 99).unwrap();
        let finished = wait(&workshop, "it finishes", |run| {
            run.phase() == Phase::Finished
        });
        assert_eq!(finished.done(), 12);
        assert_eq!(finished.history.len(), 12);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_stand_in_ends_with_the_folder_of_its_test() {
        let workshop = workshop();
        test_support::fake_trainer(&workshop);
        workshop.start("left", 12).unwrap();
        let run = wait(&workshop, "it waits", |run| {
            run.phase() == Phase::Training && run.done() >= 2
        });
        // A program that has ended has no command line, also before it is waited for.
        let command = format!("/proc/{}/cmdline", run.trainer.unwrap());
        let runs = || fs::read(&command).is_ok_and(|words| !words.is_empty());
        assert!(runs());
        fs::remove_dir_all(workshop.root()).unwrap();
        for _ in 0..400 {
            if !runs() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("it still runs");
    }

    #[cfg(unix)]
    #[test]
    fn a_failure_is_told_with_its_reason() {
        let workshop = workshop();
        assert!(
            workshop
                .start("first", 3)
                .unwrap_err()
                .contains("mujrim-distill")
        );
        test_support::install(
            &workshop,
            "mkdir -p $2; echo '{\"superbatches\":3,\"batch_size\":1,\"batches_per_superbatch\":1}' \
             > $2/plan.json; echo 'no usable GPU: none' >&2; exit 1",
        );
        workshop.start("first", 3).unwrap();
        let run = wait(&workshop, "it fails", |run| {
            run.phase() == Phase::New && run.message.is_some()
        });
        assert_eq!(run.message.as_deref(), Some("no usable GPU: none"));
    }

    /// Only a program whose name begins like the trainer's is found in the list of
    /// programs.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_trainer_somebody_else_started_is_found() {
        let workshop = workshop();
        saved_run(&workshop, "theirs", &[0.5], 5);
        let program = storage::data_dir().join(format!("{TRAINER}-2"));
        // A shell under the trainer's name, which takes `train` for the script to run.
        std::os::unix::fs::symlink("/bin/sh", &program).unwrap();
        fs::write(workshop.root().join("train"), "sleep 5 & wait").unwrap();
        let mut child = Command::new(&program)
            .current_dir(workshop.root())
            .args(["train", "gendata/ateed/theirs"])
            .spawn()
            .unwrap();
        let run = wait(&workshop, "it is seen", |run| run.trainer.is_some());
        assert_eq!(run.trainer, Some(child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(only(&workshop).phase(), Phase::Stopped);
    }
}
