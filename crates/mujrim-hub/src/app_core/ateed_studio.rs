//! Ateed studio domain: CLI discovery, job plans, and runtime probes.
//!
//! Fetching, mixing and self-play are done by the program `mujrim`, which lies beside the app, in
//! `engines/mujrim` or in `target/{debug,release}`.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AteedSourceKind {
    LocalFile,
    Http,
    Datagen,
}

impl AteedSourceKind {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "local" | "file" => Ok(Self::LocalFile),
            "http" | "https" | "url" => Ok(Self::Http),
            "datagen" => Ok(Self::Datagen),
            other => Err(format!("unknown Ateed source `{other}`")),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::LocalFile => "Local file",
            Self::Http => "HTTP Range",
            Self::Datagen => "Self-play",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AteedDataSource {
    pub kind: AteedSourceKind,
    pub value: String,
    pub weight: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AteedJobKind {
    Fetch,
    Datagen,
    Decode,
    Merge,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AteedCliCommand {
    Fetch {
        id: Option<String>,
        url: String,
        output: String,
    },
    Datagen {
        games: u64,
        #[serde(default)]
        positions: Option<u64>,
        depth: u32,
        output: String,
        format: String,
    },
    Decode {
        input: String,
        output: String,
        format: String,
    },
    Merge {
        data: String,
        mix: String,
        output: String,
        format: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AteedJobPlan {
    pub kind: AteedJobKind,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AteedIndexPrompt {
    pub new_games: usize,
    pub summary: String,
}

pub use mujrim_study::ateed_index::writable_nnue_directory;

/// The games of every event, by the event they belong to.
pub type EventGames = Vec<(
    String,
    Vec<mujrim_study::tournament_store::StoredTournamentGame>,
)>;

pub fn event_games(db: &mujrim_study::database::StudyDatabase) -> Result<EventGames, String> {
    Ok(db
        .list_tournaments()?
        .into_iter()
        .map(|tournament| (tournament.id, tournament.games))
        .collect())
}

/// How many of the games are not among the positions in `root` yet. The list of positions can
/// be long, so this does not belong on the thread of the window.
pub fn scan_event_games(games: &EventGames, root: &Path) -> Option<AteedIndexPrompt> {
    let index = mujrim_study::ateed_index::PositionIndex::load(
        &mujrim_study::ateed_index::index_path(root),
    );
    let new_games = mujrim_study::ateed_index::scan_unindexed(games, &index).new_games;
    (new_games > 0).then(|| AteedIndexPrompt {
        new_games,
        summary: format!("{new_games} games of your events are not among your positions yet"),
    })
}

/// Adds the positions of the games. Returns the file they are in and what was done.
pub fn index_event_games(games: &EventGames, root: &Path) -> Result<(String, String), String> {
    let index_path = mujrim_study::ateed_index::index_path(root);
    let dataset = mujrim_study::ateed_index::tournament_dataset_path(root);
    let mut index = mujrim_study::ateed_index::PositionIndex::load(&index_path);
    let report =
        mujrim_study::ateed_index::index_games_scored(games, &mut index, &dataset, |_board| 0)?;
    index.save(&index_path)?;
    Ok((
        dataset.to_string_lossy().into_owned(),
        format!(
            "Added {} games with {} new positions. {} were there already.",
            report.games_indexed, report.positions_added, report.positions_skipped
        ),
    ))
}

pub fn ensure_local_source(sources: &mut Vec<AteedDataSource>, path: &str) {
    if sources.iter().any(|source| source.value == path) {
        return;
    }
    sources.push(AteedDataSource {
        kind: AteedSourceKind::LocalFile,
        value: path.to_owned(),
        weight: 1,
    });
}

#[derive(Debug, Clone, PartialEq)]
pub struct AteedMonitorTick {
    pub kind: updater::progress::JobKind,
    pub progress: f32,
    pub nps: u64,
    pub games: u64,
    pub positions: u64,
    pub wdl: (u64, u64, u64),
}

pub fn validate_source(kind: AteedSourceKind, value: &str) -> Result<AteedDataSource, String> {
    validate_weighted_source(kind, value, 1)
}

pub fn validate_weighted_source(
    kind: AteedSourceKind,
    value: &str,
    weight: u32,
) -> Result<AteedDataSource, String> {
    if weight == 0 {
        return Err("mix weight must be at least 1".to_string());
    }
    let value = value.trim();
    if value.is_empty() {
        return Err("source value is empty".to_string());
    }
    match kind {
        AteedSourceKind::Http => {
            if !(value.starts_with("http://") || value.starts_with("https://")) {
                return Err("HTTP source must be an http(s) URL".to_string());
            }
        }
        AteedSourceKind::LocalFile => {
            if value.starts_with("http://") || value.starts_with("https://") {
                return Err("local source must be a filesystem path".to_string());
            }
        }
        AteedSourceKind::Datagen => {
            if value.parse::<u64>().unwrap_or(0) == 0 {
                return Err("datagen source must be a positive position count".to_string());
            }
        }
    }
    Ok(AteedDataSource {
        kind,
        value: value.to_string(),
        weight,
    })
}

pub fn catalog_draft(id: &str) -> Result<(AteedSourceKind, &'static str), String> {
    let offer =
        updater::datasets::find_dataset(id).ok_or_else(|| format!("unknown catalog id `{id}`"))?;
    if offer.url.is_empty() {
        Ok((AteedSourceKind::LocalFile, offer.filename))
    } else {
        Ok((AteedSourceKind::Http, offer.url))
    }
}

pub fn dataset_format_for_path(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.ends_with(".plain") {
        "plain"
    } else if name.contains(".binpack") || name.ends_with(".mjbp") {
        "binpack"
    } else {
        "text"
    }
}

/// A free file name next to `dataset` for what is made from `source`, an
/// address or a path. Jobs that make a dataset never write over another one.
pub fn new_dataset_path(dataset: &str, source: &str) -> String {
    let name = source.split(['?', '#']).next().unwrap_or(source);
    let name = name.trim_end_matches('/').rsplit(['/', '\\']).next();
    let mut stem = name.filter(|name| !name.is_empty()).unwrap_or("dataset");
    for suffix in [
        ".gz", ".zst", ".binpack", ".bin", ".mjbp", ".pgn", ".plain", ".txt",
    ] {
        stem = stem.strip_suffix(suffix).unwrap_or(stem);
    }
    let folder = Path::new(dataset).parent().unwrap_or(Path::new(""));
    std::iter::once(format!("{stem}.txt"))
        .chain((2..).map(|copy| format!("{stem}-{copy}.txt")))
        .map(|name| folder.join(name))
        .find(|path| !path.exists())
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn parse_count(raw: &str) -> u64 {
    let digits: String = raw.chars().filter(|ch| ch.is_ascii_digit()).collect();
    digits.parse().unwrap_or(0)
}

pub const GENDATA_DIR: &str = "gendata";
pub const DEFAULT_DATAGEN_FILE: &str = "data.txt";

pub fn default_datagen_output() -> PathBuf {
    studio_datagen_output()
}

pub fn default_datagen_output_str() -> String {
    default_datagen_output().to_string_lossy().into_owned()
}

pub fn studio_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn studio_datagen_output() -> PathBuf {
    datagen_output_beside(&studio_root())
}

pub fn datagen_output_beside(root: &Path) -> PathBuf {
    let dir = root.join(GENDATA_DIR);
    let _ = std::fs::create_dir_all(&dir);
    dir.join(DEFAULT_DATAGEN_FILE)
}

pub fn is_legacy_datagen_path(path: &str) -> bool {
    let path = Path::new(path);
    let name = path.file_name().and_then(|name| name.to_str());
    name == Some(DEFAULT_DATAGEN_FILE)
        && path
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|parent| parent.to_str())
            != Some(GENDATA_DIR)
}

pub fn resolve_datagen_output(raw: &str) -> String {
    let path = Path::new(raw);
    if path.is_absolute()
        && path
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            == Some(GENDATA_DIR)
    {
        return raw.to_owned();
    }
    studio_datagen_output().to_string_lossy().into_owned()
}

pub fn rewrite_datagen_command(command: AteedCliCommand) -> AteedCliCommand {
    match command {
        AteedCliCommand::Datagen {
            games,
            positions,
            depth,
            output,
            format,
        } => AteedCliCommand::Datagen {
            games,
            positions,
            depth,
            output: resolve_datagen_output(&output),
            format,
        },
        other => other,
    }
}

fn datagen_sidecar_names(stem: &str) -> Vec<String> {
    vec![
        stem.to_owned(),
        format!("{stem}.job"),
        format!("{stem}.partial"),
        format!("{stem}.bak"),
    ]
}

/// Whether a file begins with a position as our programs write them: `FEN|score|wdl`.
fn holds_positions(path: &Path) -> bool {
    const LONGEST: u64 = 400;
    let mut line = Vec::new();
    let read = std::fs::File::open(path)
        .and_then(|file| BufReader::new(file.take(LONGEST)).read_until(b'\n', &mut line));
    let line = String::from_utf8_lossy(&line);
    let fields = line.trim_end().split('|').collect::<Vec<_>>();
    let [fen, score, wdl] = fields[..] else {
        return false;
    };
    read.is_ok()
        && types::Board::from_fen(fen).is_ok()
        && score.parse::<i32>().is_ok()
        && wdl.parse::<f32>().is_ok()
}

/// Moves `data.txt` and what belongs to it from `root` into its `gendata`. A file of that name that
/// is not ours stays where it is.
pub fn migrate_datagen_into_gendata(root: &Path) -> Result<Vec<PathBuf>, String> {
    let dest_dir = root.join(GENDATA_DIR);
    let job = root.join(format!("{DEFAULT_DATAGEN_FILE}.job"));
    let mut names = if job.is_file() {
        datagen_sidecar_names(DEFAULT_DATAGEN_FILE)
    } else {
        Vec::new()
    };
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(DEFAULT_DATAGEN_FILE)
                && entry.path().is_file()
                && holds_positions(&entry.path())
            {
                names.push(name);
            }
        }
    }
    names.sort();
    names.dedup();
    let mut moved = Vec::new();
    for name in names {
        let src = root.join(&name);
        if !src.is_file() {
            continue;
        }
        std::fs::create_dir_all(&dest_dir)
            .map_err(|error| format!("failed to create {}: {error}", dest_dir.display()))?;
        let dest = if dest_dir.join(&name).exists() {
            dest_dir.join(format!(
                "{name}.stale-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|value| value.as_nanos())
                    .unwrap_or(0)
            ))
        } else {
            dest_dir.join(&name)
        };
        if let Err(error) = std::fs::rename(&src, &dest) {
            std::fs::copy(&src, &dest)
                .and_then(|_| std::fs::remove_file(&src))
                .map_err(|copy_error| {
                    format!(
                        "failed to move {} into gendata ({error}; {copy_error})",
                        src.display()
                    )
                })?;
        }
        moved.push(dest);
    }
    Ok(moved)
}

/// Older versions wrote beside the program. The folder the app was started in belongs to the person.
pub fn migrate_legacy_datagen_files() -> Vec<String> {
    let program = std::env::current_exe();
    let Some(folder) = program
        .ok()
        .and_then(|program| Some(program.parent()?.to_owned()))
    else {
        return Vec::new();
    };
    match migrate_datagen_into_gendata(&folder) {
        Ok(moved) => moved
            .iter()
            .map(|path| format!("moved datagen file to {}", path.display()))
            .collect(),
        Err(error) => vec![error],
    }
}

pub fn datagen_batch_size(sources: &[AteedDataSource]) -> u64 {
    sources
        .iter()
        .find(|source| source.kind == AteedSourceKind::Datagen)
        .and_then(|source| source.value.parse::<u64>().ok())
        .unwrap_or(0)
}

pub const FIELD_HELP: &[(&str, &str)] = &[
    (
        "source",
        "Choose where the positions come from, give the address or the file, and add it. Then \
         download it, convert it or mix several files.",
    ),
    (
        "source_url",
        "The address of one file. The buttons above fill in where known collections are.",
    ),
    (
        "source_path",
        "A file on this computer: text, PGN, plain, binpack or Leela training data.",
    ),
    (
        "datagen_when",
        "An engine plays against itself and adds the positions to the file. Pause holds it, \
         Stop ends it, and it can go on later.",
    ),
    (
        "mix",
        "How often this file is picked when several are mixed. A higher number means more of it.",
    ),
    (
        "dataset",
        "New positions are added to this file. Downloads and mixes get files beside it.",
    ),
    ("positions", "How many positions this run adds."),
    (
        "depth",
        "How far the engine looks ahead for every move. Deeper scores are better and slower. \
         6 is a good start.",
    ),
];

pub fn field_help(id: &str) -> &'static str {
    FIELD_HELP
        .iter()
        .find(|(key, _)| *key == id)
        .map(|(_, text)| *text)
        .unwrap_or("")
}

pub fn local_mix(sources: &[AteedDataSource]) -> (String, String) {
    let locals: Vec<&AteedDataSource> = sources
        .iter()
        .filter(|source| source.kind == AteedSourceKind::LocalFile)
        .collect();
    (
        locals
            .iter()
            .map(|source| source.value.as_str())
            .collect::<Vec<_>>()
            .join(","),
        locals
            .iter()
            .map(|source| source.weight.to_string())
            .collect::<Vec<_>>()
            .join(","),
    )
}

pub fn mujrim_cli_name() -> &'static str {
    if cfg!(windows) {
        "mujrim.exe"
    } else {
        "mujrim"
    }
}

pub fn is_runnable_cli(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && may_run(&metadata))
}

#[cfg(unix)]
fn may_run(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn may_run(_: &std::fs::Metadata) -> bool {
    true
}

pub fn mujrim_cli_candidates(executable: &Path, current_dir: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut push = |path: PathBuf| {
        if !candidates.iter().any(|existing| existing == &path) {
            candidates.push(path);
        }
    };
    for root in mujrim_protocols::catalog::engine_search_roots(executable, current_dir) {
        let mujrim_dir = root.join(mujrim_protocols::catalog::mujrim_engines_directory());
        let arch = mujrim_protocols::catalog::RuntimePlatform::current().directory_name();
        let name = mujrim_cli_name();
        push(mujrim_dir.join(name));
        push(mujrim_dir.join("bin").join(&arch).join(name));
        if let Some(beside) = root.parent() {
            push(beside.join(mujrim_cli_name()));
        }
    }
    let name = mujrim_cli_name();
    if let Some(dir) = executable.parent() {
        push(dir.join(name));
        if let Some(parent) = dir.parent() {
            push(parent.join(name));
        }
    }
    candidates
}

pub fn cli_supports_train(path: &Path) -> bool {
    Command::new(path)
        .args(["train", "catalog"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn discover_mujrim_cli_from_environment() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let cwd = std::env::current_dir().ok()?;
    mujrim_cli_candidates(&exe, &cwd)
        .into_iter()
        .find(|path| is_runnable_cli(path) && cli_supports_train(path))
}

pub fn cli_args(command: &AteedCliCommand) -> Vec<String> {
    match command {
        AteedCliCommand::Fetch { id, url, output } => {
            let mut args = vec!["train".into(), "fetch".into(), "-o".into(), output.clone()];
            if let Some(id) = id {
                args.push("--id".into());
                args.push(id.clone());
            }
            if !url.is_empty() {
                args.push("--url".into());
                args.push(url.clone());
            }
            args
        }
        AteedCliCommand::Datagen {
            games,
            positions,
            depth,
            output,
            format,
        } => {
            let mut args = vec![
                "train".into(),
                "datagen".into(),
                "-g".into(),
                games.to_string(),
                "-d".into(),
                depth.to_string(),
                "-o".into(),
                output.clone(),
                "--format".into(),
                format.clone(),
            ];
            if let Some(positions) = positions {
                args.push("--positions".into());
                args.push(positions.to_string());
            }
            args
        }
        AteedCliCommand::Decode {
            input,
            output,
            format,
        } => vec![
            "train".into(),
            "decode".into(),
            "-i".into(),
            input.clone(),
            "-o".into(),
            output.clone(),
            "--format".into(),
            format.clone(),
        ],
        AteedCliCommand::Merge {
            data,
            mix,
            output,
            format,
        } => {
            let mut args = vec![
                "train".into(),
                "merge".into(),
                "--data".into(),
                data.clone(),
                "-o".into(),
                output.clone(),
                "--format".into(),
                format.clone(),
            ];
            if !mix.is_empty() {
                args.push("--mix".into());
                args.push(mix.clone());
            }
            args
        }
    }
}

static LIVE_CLI_PID: AtomicU32 = AtomicU32::new(0);
/// The process that was asked to end.
static STOPPED_CLI_PID: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliProcessSignal {
    Pause,
    Resume,
    Stop,
}

pub fn live_cli_pid() -> Option<u32> {
    match LIVE_CLI_PID.load(Ordering::SeqCst) {
        0 => None,
        pid => Some(pid),
    }
}

pub fn set_live_cli_pid(pid: Option<u32>) {
    LIVE_CLI_PID.store(pid.unwrap_or(0), Ordering::SeqCst);
}

/// Pause stays disabled this long after Play so the same click cannot SIGSTOP the child.
pub const DATAGEN_PAUSE_ARM_MS: u64 = 1_500;

pub fn datagen_pause_ready(started_ms: u64, now_ms: u64) -> bool {
    started_ms > 0 && now_ms.saturating_sub(started_ms) >= DATAGEN_PAUSE_ARM_MS
}

pub fn cli_signal_command(pid: u32, signal: CliProcessSignal) -> (&'static str, Vec<String>) {
    let flag = match signal {
        CliProcessSignal::Pause => "-STOP",
        CliProcessSignal::Resume => "-CONT",
        CliProcessSignal::Stop => "-TERM",
    };
    ("kill", vec![flag.to_owned(), pid.to_string()])
}

pub fn signal_live_cli(signal: CliProcessSignal) -> Result<(), String> {
    let pid = live_cli_pid().ok_or_else(|| "no live CLI process".to_string())?;
    if matches!(signal, CliProcessSignal::Stop) {
        STOPPED_CLI_PID.store(pid, Ordering::SeqCst);
    }
    #[cfg(unix)]
    {
        let send = |signal| {
            let (prog, args) = cli_signal_command(pid, signal);
            let status = Command::new(prog)
                .args(&args)
                .stderr(std::process::Stdio::null())
                .status()
                .map_err(|error| format!("failed to signal CLI: {error}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("kill {pid} failed"))
            }
        };
        send(signal)?;
        if matches!(signal, CliProcessSignal::Stop) {
            // A paused process only sees the request to end once it continues.
            // It may be gone already, which is what was asked for.
            let _ = send(CliProcessSignal::Resume);
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        Err("CLI process signals are only available on Unix".to_string())
    }
}

/// Gives each line of a stream, also one that is not clean text, until the stream ends.
fn each_line(stream: impl Read, mut on_line: impl FnMut(&str)) {
    let mut stream = BufReader::new(stream);
    let mut line = Vec::new();
    while stream
        .read_until(b'\n', &mut line)
        .is_ok_and(|read| read > 0)
    {
        on_line(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']));
        line.clear();
    }
}

pub fn run_mujrim_cli(
    cli: &Path,
    args: &[String],
    mut on_line: impl FnMut(&str),
) -> Result<i32, String> {
    let mut command = Command::new(cli);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("failed to start {}: {error}", cli.display()))?;
    let pid = child.id();
    set_live_cli_pid(Some(pid));
    let (output, errors) = (child.stdout.take(), child.stderr.take());
    // Read beside the other stream: the program stops when one of the two is full.
    let complaints = std::thread::spawn(move || {
        let mut lines = Vec::new();
        if let Some(errors) = errors {
            each_line(errors, |line| {
                if !line.is_empty() {
                    lines.push(line.to_owned());
                }
            });
        }
        lines
    });
    if let Some(output) = output {
        each_line(output, &mut on_line);
    }
    for line in complaints.join().unwrap_or_default() {
        on_line(&line);
    }
    let status = child.wait();
    // Another process may have taken its place by now.
    is_taken(&LIVE_CLI_PID, pid);
    let status = status.map_err(|error| format!("CLI wait failed: {error}"))?;
    if is_taken(&STOPPED_CLI_PID, pid) {
        return Ok(0);
    }
    Ok(status.code().unwrap_or(1))
}

/// Takes `pid` out of `place`. `false` when another one stands there.
fn is_taken(place: &AtomicU32, pid: u32) -> bool {
    place
        .compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

pub fn plan_job(
    kind: AteedJobKind,
    sources: &[AteedDataSource],
    cli_available: bool,
) -> Result<AteedJobPlan, String> {
    if !cli_available {
        return Err("The program mujrim was not found, so this cannot run.".to_owned());
    }
    match kind {
        AteedJobKind::Fetch => {
            let http = sources
                .iter()
                .filter(|source| source.kind == AteedSourceKind::Http)
                .count();
            if http == 0 {
                return Err("Add a download first.".to_string());
            }
            Ok(AteedJobPlan {
                kind,
                summary: "Downloading and converting".to_owned(),
            })
        }
        AteedJobKind::Datagen => {
            let positions = datagen_batch_size(sources);
            if positions == 0 {
                return Err("Give the number of positions to add.".to_string());
            }
            Ok(AteedJobPlan {
                kind,
                summary: format!("Playing for {positions} positions"),
            })
        }
        AteedJobKind::Decode => {
            if sources
                .iter()
                .all(|source| source.kind != AteedSourceKind::LocalFile)
            {
                return Err("Add a file first.".to_string());
            }
            Ok(AteedJobPlan {
                kind,
                summary: "Converting".to_owned(),
            })
        }
        AteedJobKind::Merge => {
            let locals = sources
                .iter()
                .filter(|source| source.kind == AteedSourceKind::LocalFile)
                .count();
            if locals < 2 {
                return Err("Add at least two files first.".to_string());
            }
            Ok(AteedJobPlan {
                kind,
                summary: format!("Mixing {locals} files"),
            })
        }
    }
}

pub fn monitor_from_progress(progress: &updater::progress::JobProgress) -> AteedMonitorTick {
    AteedMonitorTick {
        kind: progress.kind,
        progress: (progress.pct / 100.0).clamp(0.0, 1.0),
        nps: progress.nps.unwrap_or(0),
        games: progress.game.unwrap_or(progress.games.unwrap_or(0)),
        positions: progress.positions.unwrap_or(0),
        wdl: (
            progress.white.unwrap_or(0),
            progress.draw.unwrap_or(0),
            progress.black.unwrap_or(0),
        ),
    }
}

#[cfg(test)]
mod tests {
    /// The app runs one job at a time, and so must the tests that start one.
    #[cfg(unix)]
    static ONE_JOB: std::sync::Mutex<()> = std::sync::Mutex::new(());

    use super::*;
    use std::path::Path;

    #[test]
    fn only_a_file_that_may_run_is_a_program() {
        let folder = std::env::temp_dir().join(format!("mujrim-may-run-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let program = folder.join("mujrim");
        assert!(!is_runnable_cli(&folder));
        assert!(!is_runnable_cli(&program));
        std::fs::write(&program, "").expect("file");
        assert_eq!(is_runnable_cli(&program), cfg!(not(unix)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("permissions");
            assert!(is_runnable_cli(&program));
        }
        std::fs::remove_dir_all(&folder).expect("clean up");
    }

    #[test]
    fn a_source_must_fit_its_kind() {
        let fits = |kind, value| validate_source(kind, value).is_ok();
        assert!(fits(AteedSourceKind::Http, "https://example.test/data.txt"));
        assert!(!fits(AteedSourceKind::Http, "ftp://x"));
        assert!(fits(AteedSourceKind::LocalFile, "data.txt"));
        assert!(!fits(AteedSourceKind::LocalFile, "https://x"));
        assert!(fits(AteedSourceKind::Datagen, "16"));
        assert!(!fits(AteedSourceKind::Datagen, "0"));
        assert!(validate_weighted_source(AteedSourceKind::LocalFile, "a.txt", 0).is_err());
        assert_eq!(parse_count("1,000,000"), 1_000_000);
        assert_eq!(parse_count("1_000_000"), 1_000_000);
        assert_eq!(parse_count(""), 0);
    }

    #[test]
    fn a_job_starts_only_with_what_it_needs() {
        let source = |kind, value| validate_weighted_source(kind, value, 1).unwrap();
        let http = [source(AteedSourceKind::Http, "https://example.test/a")];
        let files = [
            source(AteedSourceKind::LocalFile, "a.txt"),
            validate_weighted_source(AteedSourceKind::LocalFile, "b.plain", 2).unwrap(),
        ];
        let batch = [source(AteedSourceKind::Datagen, "1000000")];
        let can = |kind, sources: &[AteedDataSource]| plan_job(kind, sources, true).is_ok();
        assert!(can(AteedJobKind::Fetch, &http));
        assert!(!can(AteedJobKind::Fetch, &files));
        assert!(can(AteedJobKind::Decode, &files));
        assert!(!can(AteedJobKind::Decode, &http));
        assert!(can(AteedJobKind::Merge, &files));
        assert!(!can(AteedJobKind::Merge, &files[..1]));
        assert!(can(AteedJobKind::Datagen, &batch));
        assert!(!can(AteedJobKind::Datagen, &[]));
        let missing = plan_job(AteedJobKind::Fetch, &http, false).unwrap_err();
        assert!(missing.contains("mujrim was not found"), "{missing}");
        assert_eq!(local_mix(&files), ("a.txt,b.plain".into(), "1,2".into()));
        assert_eq!(datagen_batch_size(&batch), 1_000_000);
    }

    #[test]
    fn signals_reach_the_running_job_by_its_number() {
        for (signal, option) in [
            (CliProcessSignal::Pause, "-STOP"),
            (CliProcessSignal::Resume, "-CONT"),
            (CliProcessSignal::Stop, "-TERM"),
        ] {
            assert_eq!(
                cli_signal_command(4242, signal),
                ("kill", vec![option.to_owned(), "4242".to_owned()])
            );
        }
        assert!(!datagen_pause_ready(0, 1_000));
        assert!(!datagen_pause_ready(1_000, 1_400));
        assert!(datagen_pause_ready(1_000, 1_000 + DATAGEN_PAUSE_ARM_MS));
    }

    #[test]
    fn self_play_adds_to_the_data_folder() {
        let resolved = resolve_datagen_output("data.txt");
        assert!(
            Path::new(&resolved).ends_with("gendata/data.txt"),
            "{resolved}"
        );
        assert!(Path::new(&resolved).is_absolute(), "{resolved}");
        let kept = std::env::temp_dir().join("gendata").join("data.txt");
        let kept = kept.display().to_string();
        assert_eq!(resolve_datagen_output(&kept), kept);
        assert!(is_legacy_datagen_path("/opt/mujrim/data.txt"));
        assert!(!is_legacy_datagen_path("dumps/sf.plain"));
        let rewritten = rewrite_datagen_command(AteedCliCommand::Datagen {
            games: 8,
            positions: Some(8),
            depth: 6,
            output: "data.txt".into(),
            format: "text".into(),
        });
        let AteedCliCommand::Datagen { output, .. } = rewritten else {
            panic!("{rewritten:?}");
        };
        assert_eq!(output, resolved);
        assert_eq!(dataset_format_for_path("games.binpack.gz"), "binpack");
    }

    #[test]
    fn progress_of_self_play_is_read() {
        let tick = monitor_from_progress(&updater::progress::JobProgress::datagen_batch(
            updater::progress::DatagenBatch {
                game: 4,
                games: 16,
                positions: 80,
                nps: 9_000,
                throughput: 1.5,
                white: 2,
                draw: 1,
                black: 1,
                pass: 70,
                drop: 5,
                bytes: 2048,
                hist: [0; updater::progress::HIST_BUCKETS],
            },
        ));
        assert_eq!((tick.games, tick.positions, tick.nps), (4, 80, 9_000));
        assert_eq!(tick.wdl, (2, 1, 1));
        assert!((tick.progress - 0.25).abs() < 0.01);
    }

    #[test]
    fn migrate_datagen_moves_legacy_cwd_files_into_gendata() {
        let root = std::env::temp_dir().join(format!(
            "mujrim-gendata-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).expect("temp dir");
        let legacy = root.join("data.txt");
        let position = |score: i32| format!("{}|{score}|0.5\n", mujrim_study::opening::START_FEN);
        std::fs::write(&legacy, position(0)).expect("legacy file");
        std::fs::write(root.join("data.txt.job"), b"kind=datagen\n").expect("sidecar");
        let moved = migrate_datagen_into_gendata(&root).expect("migrate");
        assert!(moved.iter().any(|path| path.ends_with("data.txt")));
        assert!(!legacy.exists());
        assert!(root.join("gendata").join("data.txt").is_file());
        assert!(root.join("gendata").join("data.txt.job").is_file());

        std::fs::write(root.join("data.txt"), position(1)).expect("second leftover");
        let relocated = migrate_datagen_into_gendata(&root).expect("relocate leftover");
        assert!(!root.join("data.txt").exists());
        assert!(root.join("gendata").join("data.txt").is_file());
        assert!(
            relocated.iter().any(|path| path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("data.txt.stale-"))),
            "{relocated:?}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn files_of_the_person_stay_where_they_are() {
        let root = super::super::storage::data_dir().join("home");
        std::fs::create_dir_all(&root).expect("a folder");
        let own = [
            ("data.txt", "milk, eggs\n"),
            ("data.txt.bak", "a|0|0.5\n"),
            ("data.txt.zip", "PK"),
        ];
        for (name, text) in own {
            std::fs::write(root.join(name), text).expect("a file");
        }
        assert!(
            migrate_datagen_into_gendata(&root)
                .expect("looked")
                .is_empty()
        );
        assert!(own.iter().all(|(name, _)| root.join(name).is_file()));
        assert!(!root.join(GENDATA_DIR).exists());
    }

    #[test]
    fn cli_discovery_and_argv_stay_local() {
        let root = std::env::temp_dir().join(format!(
            "mujrim-cli-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let write_cli = |path: &Path| {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, []).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = std::fs::metadata(path).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(path, perms).unwrap();
            }
        };
        let sibling = root.join(mujrim_cli_name());
        write_cli(&sibling);
        let engines = root
            .join("engines")
            .join(mujrim_protocols::catalog::mujrim_engines_directory())
            .join(mujrim_cli_name());
        write_cli(&engines);
        let ui = root.join("mujrim-hub");
        std::fs::write(&ui, []).unwrap();
        let first = |executable: &Path, folder: &Path| {
            mujrim_cli_candidates(executable, folder)
                .into_iter()
                .find(|path| is_runnable_cli(path))
        };
        let found = first(&ui, &root).expect("discover engines CLI");
        assert_eq!(found, engines);
        assert!(
            mujrim_cli_candidates(&ui, &root)
                .iter()
                .all(|path| path.ends_with(mujrim_cli_name()))
        );
        let isolated = std::env::temp_dir().join(format!(
            "mujrim-cli-empty-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        std::fs::create_dir_all(&isolated).unwrap();
        let lonely_ui = isolated.join("bin").join("mujrim-hub");
        std::fs::create_dir_all(lonely_ui.parent().unwrap()).unwrap();
        std::fs::write(&lonely_ui, []).unwrap();
        assert!(first(&lonely_ui, &isolated).is_none());
        let _ = std::fs::remove_dir_all(&isolated);
        let args = cli_args(&AteedCliCommand::Fetch {
            id: Some("lc0-training".into()),
            url: "https://example.test/a".into(),
            output: "data.txt".into(),
        });
        assert_eq!(
            args,
            [
                "train",
                "fetch",
                "-o",
                "data.txt",
                "--id",
                "lc0-training",
                "--url",
                "https://example.test/a"
            ]
        );
        let merge = cli_args(&AteedCliCommand::Merge {
            data: "a.txt,b.plain".into(),
            mix: "2,1".into(),
            output: "mix.txt".into(),
            format: "text".into(),
        });
        assert!(merge.contains(&"--mix".to_string()));
        assert!(merge.contains(&"2,1".to_string()));
        let datagen = cli_args(&AteedCliCommand::Datagen {
            games: 1_000_000,
            positions: Some(1_000_000),
            depth: 6,
            output: "data.txt".into(),
            format: "text".into(),
        });
        assert!(datagen.contains(&"--positions".to_string()));
        assert!(datagen.contains(&"1000000".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn made_datasets_get_a_name_that_is_free() {
        let folder =
            std::env::temp_dir().join(format!("mujrim-new-dataset-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let dataset = folder.join("data.txt").to_string_lossy().into_owned();
        let named = |source: &str| new_dataset_path(&dataset, source);
        let at = |name: &str| folder.join(name).to_string_lossy().into_owned();
        assert_eq!(
            named("https://example.org/a/training.1.gz?raw=1"),
            at("training.1.txt")
        );
        assert_eq!(named("/games/club.pgn"), at("club.txt"));
        std::fs::write(folder.join("club.txt"), "mine").unwrap();
        assert_eq!(named("/games/club.pgn"), at("club-2.txt"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn stopping_a_paused_job_ends_its_process() {
        let _one = ONE_JOB.lock().unwrap_or_else(|e| e.into_inner());
        let (send, started) = std::sync::mpsc::channel();
        let job = std::thread::spawn(move || {
            run_mujrim_cli(
                Path::new("/bin/sh"),
                &["-c".to_owned(), "echo ready; exec sleep 600".to_owned()],
                |_| send.send(()).unwrap(),
            )
        });
        started.recv().unwrap();
        let pid = live_cli_pid().expect("a running job");
        signal_live_cli(CliProcessSignal::Pause).unwrap();
        signal_live_cli(CliProcessSignal::Stop).unwrap();
        assert_eq!(job.join().unwrap(), Ok(0));
        let (program, mut args) = cli_signal_command(pid, CliProcessSignal::Stop);
        args[0] = "-0".to_owned();
        let alive = Command::new(program).args(&args).output().unwrap();
        assert!(!alive.status.success(), "process {pid} is still there");
        assert_eq!(live_cli_pid(), None);
    }

    #[test]
    fn a_process_that_ended_leaves_the_next_one_in_its_place() {
        let place = AtomicU32::new(7);
        assert!(!is_taken(&place, 6));
        assert_eq!(place.load(Ordering::SeqCst), 7);
        assert!(is_taken(&place, 7));
        assert_eq!(place.load(Ordering::SeqCst), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_noisy_program_is_read_to_its_end() {
        let _one = ONE_JOB.lock().unwrap_or_else(|e| e.into_inner());
        // More complaints than a pipe holds, and a line that is not UTF-8.
        let script =
            "head -c 300000 /dev/zero | tr '\\0' 'x' >&2; printf 'a\\377b\\nlast\\n'; exit 3";
        let mut lines = Vec::new();
        let code = run_mujrim_cli(
            Path::new("/bin/sh"),
            &["-c".to_owned(), script.to_owned()],
            |line| lines.push(line.to_owned()),
        );
        assert_eq!(code, Ok(3));
        assert_eq!(lines[..2], ["a\u{fffd}b", "last"]);
        assert_eq!(lines[2].len(), 300_000);
        assert_eq!(live_cli_pid(), None);
    }

    #[cfg(unix)]
    #[test]
    fn run_mujrim_cli_streams_stub_progress() {
        let _one = ONE_JOB.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!(
            "mujrim-stub-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        std::fs::write(
            &path,
            "#!/bin/sh\necho 'progress kind=train pct=50.0 epoch=1 epochs=2 loss=0.4'\nexit 0\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        let mut lines = Vec::new();
        let code =
            run_mujrim_cli(&path, &[], |line| lines.push(line.to_owned())).expect("run stub");
        let _ = std::fs::remove_file(&path);
        assert_eq!(code, 0);
        assert!(
            lines
                .iter()
                .any(|line| updater::progress::parse_progress_line(line).is_some())
        );
    }

    #[test]
    fn tournament_index_scan_indexes_and_dedupes() {
        types::init();
        let stamp = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        );
        let root = std::env::temp_dir().join(format!("mujrim-ateed-studio-{stamp}"));
        let db_dir = root.join("library");
        let nnue = root.join("nnue");
        let mut db = mujrim_study::database::StudyDatabase::open(&db_dir).expect("db");
        db.save_tournament(&mujrim_study::tournament_store::StoredTournament {
            id: format!("t-scan-{stamp}"),
            name: "scan".into(),
            format: mujrim_study::tournament::TournamentFormat::RoundRobin,
            created_at: 1,
            status: mujrim_study::tournament_store::EventStatus::Finished,
            entrants: Vec::new(),
            results: Vec::new(),
            games: vec![mujrim_study::tournament_store::StoredTournamentGame {
                game_index: 0,
                round: 1,
                white: "A".into(),
                black: "B".into(),
                white_score: 1.0,
                initial_fen: mujrim_study::opening::START_FEN.into(),
                moves: vec!["e2e4".into(), "e7e5".into()],
                termination: None,
            }],
            setup: None,
        })
        .expect("save");
        let games = event_games(&db).expect("games");
        let prompt = scan_event_games(&games, &nnue).expect("new games");
        assert_eq!(prompt.new_games, 1);
        let (dataset, summary) = index_event_games(&games, &nnue).expect("index");
        assert!(summary.starts_with("Added 1 games"), "{summary}");
        assert!(std::path::Path::new(&dataset).is_file());
        assert!(scan_event_games(&games, &nnue).is_none());
        let mut sources = Vec::new();
        ensure_local_source(&mut sources, &dataset);
        ensure_local_source(&mut sources, &dataset);
        assert_eq!(sources.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }
}
