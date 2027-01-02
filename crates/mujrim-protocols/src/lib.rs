#![doc = env!("CARGO_PKG_DESCRIPTION")]

use std::collections::{HashSet, VecDeque};
use std::fmt::{Display, Formatter};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub mod binary_arch;
pub mod catalog;
pub mod lc0_backend;
pub mod likeness;
pub mod uci_options;

pub use binary_arch::{BinaryArch, detect_binary_arch, is_host_native_binary};
pub use lc0_backend::{
    LC0_BUNDLED_WEIGHTS_NAME, LC0_WEIGHT_NAMES, Lc0DeviceKind, Lc0Launch, detect_device_kind,
    discover_lc0_weights, discover_lc0_weights_for_device, plan_launch, planned_lc0_weights,
};
pub use uci_options::{
    AdvertisedUciOption, UciOptionKind, Unmet, parse_uci_option_line, route_options,
};

/// Lets the engine at `path` take the place of this program, with its input and output. Returns only
/// when that fails, and with the end of the engine on systems that cannot replace a program. After a
/// failure on Unix a closed pipe ends this program, so it should say why and stop.
pub fn hand_over(path: &Path, args: &[String]) -> Result<std::process::ExitStatus, String> {
    let (path, args) = &likeness::launch(path, args)?;
    let mut command = Command::new(path);
    command.args(args);
    let failed = |error: std::io::Error| format!("failed to start '{}': {error}", path.display());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(failed(command.exec()))
    }
    #[cfg(not(unix))]
    {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(failed)?;
        // The engine ends with this program, however that ends.
        let _job = process_safety::KillOnCloseJob::attach(&child, None);
        child
            .wait()
            .map_err(|error| format!("failed to wait for '{}': {error}", path.display()))
    }
}

const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(20);
/// An engine that needs long to get ready says so line by line. A whole answer may take this many
/// times as long as one line of it.
const LINES_OF_PATIENCE: u32 = 6;
const SHUTDOWN_GRACE: Duration = Duration::from_millis(250);
const RESOURCE_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Asking the system for the memory of an engine takes longer than reading a line of it.
const MEMORY_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How long to wait for what an engine said before it ended.
const LAST_WORDS: Duration = Duration::from_millis(500);
const STDERR_TAIL_LINES: usize = 16;
const STDERR_LINE_BYTES: usize = 512;

#[cfg(windows)]
mod process_safety {
    use std::ffi::c_void;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr;

    type Handle = *mut c_void;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    const JOB_OBJECT_LIMIT_JOB_MEMORY: u32 = 0x0000_0200;

    #[repr(C)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(
            job: Handle,
            information_class: i32,
            information: *const c_void,
            information_length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn CloseHandle(object: Handle) -> i32;
        fn K32GetProcessMemoryInfo(
            process: Handle,
            counters: *mut ProcessMemoryCounters,
            size: u32,
        ) -> i32;
    }

    pub struct KillOnCloseJob(usize);

    impl KillOnCloseJob {
        pub fn attach(child: &Child, memory_limit_bytes: Option<u64>) -> io::Result<Self> {
            // SAFETY: Windows owns the returned handle; all structures match the
            // documented ABI and the handle is closed by `Drop`.
            unsafe {
                let job = CreateJobObjectW(ptr::null(), ptr::null());
                if job.is_null() {
                    return Err(io::Error::last_os_error());
                }

                let mut limits: JobObjectExtendedLimitInformation = zeroed();
                limits.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if let Some(limit) = memory_limit_bytes {
                    limits.basic_limit_information.limit_flags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
                    limits.job_memory_limit = limit.min(usize::MAX as u64) as usize;
                }
                if SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&raw const limits).cast(),
                    size_of::<JobObjectExtendedLimitInformation>() as u32,
                ) == 0
                    || AssignProcessToJobObject(job, child.as_raw_handle().cast()) == 0
                {
                    let error = io::Error::last_os_error();
                    CloseHandle(job);
                    return Err(error);
                }
                Ok(Self(job as usize))
            }
        }
    }

    impl Drop for KillOnCloseJob {
        fn drop(&mut self) {
            // SAFETY: this object exclusively owns the job handle.
            unsafe {
                CloseHandle(self.0 as Handle);
            }
        }
    }

    pub fn working_set_bytes(child: &Child) -> io::Result<u64> {
        // SAFETY: `child` owns a live process handle and the output structure
        // matches the documented PROCESS_MEMORY_COUNTERS layout.
        unsafe {
            let mut counters: ProcessMemoryCounters = zeroed();
            counters.cb = size_of::<ProcessMemoryCounters>() as u32;
            if K32GetProcessMemoryInfo(child.as_raw_handle().cast(), &raw mut counters, counters.cb)
                == 0
            {
                Err(io::Error::last_os_error())
            } else {
                Ok(counters.working_set_size as u64)
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        use std::thread;
        use std::time::{Duration, Instant};

        #[test]
        fn closing_job_terminates_assigned_process() {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut child = Command::new("cmd.exe")
                .args(["/C", "ping -n 30 127.0.0.1 >NUL"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .expect("spawn job test child");
            let job = KillOnCloseJob::attach(&child, None).expect("attach job");

            drop(job);

            let deadline = Instant::now() + Duration::from_secs(2);
            while child.try_wait().expect("query child").is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            assert!(child.try_wait().expect("query child").is_some());
        }
    }
}

#[cfg(not(windows))]
mod process_safety {
    use std::io;
    use std::process::Child;

    pub struct KillOnCloseJob;

    impl KillOnCloseJob {
        pub fn attach(_child: &Child, _memory_limit_bytes: Option<u64>) -> io::Result<Self> {
            Ok(Self)
        }
    }

    pub fn working_set_bytes(_child: &Child) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "working-set monitoring is unavailable on this platform",
        ))
    }
}

/// A program that ends together with those it has started. An engine may start the build that suits
/// the processor, and on Windows that one goes on when only the first is killed.
pub struct Household {
    pub child: Child,
    job: Option<process_safety::KillOnCloseJob>,
}

impl Household {
    pub fn spawn(command: &mut Command) -> std::io::Result<Self> {
        let mut child = command.spawn()?;
        match process_safety::KillOnCloseJob::attach(&child, None) {
            Ok(job) => Ok(Self {
                child,
                job: Some(job),
            }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    /// Ends all of them, which closes their output as well.
    pub fn end(&mut self) {
        self.job = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolKind {
    Uci,
    Xboard,
}

impl Display for ProtocolKind {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Uci => write!(f, "uci"),
            Self::Xboard => write!(f, "xboard"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EngineOptions {
    pub hash_mb: Option<usize>,
    pub threads: Option<usize>,
    pub own_book: Option<bool>,
    /// Additional UCI options, applied after the common options above.
    pub custom: Vec<(String, String)>,
}

/// Remaining clock + increment for a UCI `go wtime/btime/winc/binc` search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockLimit {
    pub white_ms: u64,
    pub black_ms: u64,
    pub white_inc_ms: u64,
    pub black_inc_ms: u64,
}

#[derive(Clone, Debug)]
pub struct SearchRequest {
    /// Initial FEN for the position history. The name of a variant may stand in front.
    pub fen: String,
    /// UCI moves played from `fen`, preserving repetition history for matches.
    pub moves: Vec<String>,
    pub depth: i32,
    pub movetime: Option<Duration>,
    pub node_limit: Option<u64>,
    /// When set (and nodes/movetime are unset), emit a real-time clock `go`.
    pub clock: Option<ClockLimit>,
}

impl SearchRequest {
    pub fn depth_only(fen: String, depth: i32) -> Self {
        Self {
            fen,
            moves: Vec::new(),
            depth,
            movetime: None,
            node_limit: None,
            clock: None,
        }
    }
}

/// One MultiPV / alternate line captured during a search.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MultiPvLine {
    pub multipv: u32,
    pub score: i32,
    pub depth: i32,
    pub pv: Vec<String>,
}

/// Puts a new line in its place. A move that had another place until now changes with the line
/// that stood there, so that no move is listed twice.
fn take_line(lines: &mut Vec<MultiPvLine>, line: MultiPvLine) {
    let place = lines.iter().position(|known| known.multipv == line.multipv);
    let before = lines
        .iter()
        .position(|known| known.multipv != line.multipv && known.pv.first() == line.pv.first());
    match (place, before) {
        (Some(place), Some(before)) => {
            lines[before] = MultiPvLine {
                multipv: lines[before].multipv,
                ..std::mem::replace(&mut lines[place], line)
            };
        }
        (Some(only), None) => lines[only] = line,
        (None, Some(only)) => lines[only] = line,
        (None, None) => lines.push(line),
    }
    lines.sort_by_key(|known| known.multipv);
}

#[derive(Clone, Debug, Default)]
pub struct SearchInfo {
    pub best_move: String,
    pub ponder_move: Option<String>,
    pub depth: i32,
    pub seldepth: i32,
    pub score: i32,
    pub nodes: u64,
    pub nps: u64,
    pub time_ms: u64,
    pub hashfull: u16,
    pub tablebase_hits: u64,
    pub current_move: Option<String>,
    pub current_move_number: u32,
    pub pv: Vec<String>,
    /// Latest multipv index seen on an info line (1-based; 0 means unspecified).
    pub multipv: u32,
    /// Accumulated MultiPV lines for the active search, keyed by multipv rank.
    pub multipv_lines: Vec<MultiPvLine>,
    pub message: Option<String>,
}

pub trait ProtocolDriver {
    fn initialize(&mut self, io: &mut EngineIo) -> Result<(), String>;
    fn configure(&mut self, io: &mut EngineIo, options: &EngineOptions) -> Result<(), String>;
    fn new_game(&mut self, io: &mut EngineIo) -> Result<(), String>;
    fn set_position(
        &mut self,
        io: &mut EngineIo,
        fen: &str,
        moves: &[String],
    ) -> Result<(), String>;
    fn start_search(&mut self, io: &mut EngineIo, req: &SearchRequest) -> Result<(), String>;
    fn start_ponder(&mut self, _io: &mut EngineIo, _req: &SearchRequest) -> Result<(), String> {
        Err("pondering is not supported by this protocol".to_owned())
    }
    fn ponder_hit(&mut self, _io: &mut EngineIo) -> Result<(), String> {
        Err("ponderhit is not supported by this protocol".to_owned())
    }
    fn stop_search(&mut self, _io: &mut EngineIo) -> Result<(), String> {
        Err("stopping an active search is not supported by this protocol".to_owned())
    }
    fn supports_stop(&self) -> bool {
        false
    }
    fn parse_output_line(&mut self, line: &str, info: &mut SearchInfo) -> Option<String>;
    /// What the engine could not do as the last configuration asked.
    fn unmet(&self) -> &[Unmet] {
        &[]
    }
    /// What the engine itself said against the last configuration.
    fn complaints(&self) -> &[String] {
        &[]
    }

    fn quit(&mut self, io: &mut EngineIo) -> Result<(), String> {
        io.send("quit")
    }
}

/// A line of an engine and the moment it came.
struct OutputLine {
    text: String,
    at: Instant,
}

pub struct EngineIo {
    child: Child,
    _kill_on_close: process_safety::KillOnCloseJob,
    stdin: ChildStdin,
    stdout_rx: Receiver<OutputLine>,
    /// A line that came while somebody waited for output, still to be read.
    waiting: Option<OutputLine>,
    /// When the line that was read last had come.
    last_line_at: Instant,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    /// The last line with an error in it.
    last_complaint: Option<String>,
    read_timeout: Duration,
    memory_limit_bytes: Option<u64>,
    /// When its memory was looked at last.
    memory_seen: Option<Instant>,
}

impl EngineIo {
    fn spawn_bounded(
        path: &Path,
        args: &[String],
        memory_limit_bytes: Option<u64>,
    ) -> Result<Self, String> {
        let (path, args) = &likeness::launch(path, args)?;
        let mut command = Command::new(path);
        command.args(args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        // Elsewhere an engine ends when its input is closed.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            // In a container this program may be process 1 itself.
            let parent = std::process::id();
            // SAFETY: runs in the child after fork and before exec.
            unsafe {
                command.pre_exec(move || {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    if libc::getppid().cast_unsigned() != parent {
                        libc::_exit(127);
                    }
                    Ok(())
                });
            }
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to spawn engine '{}': {e}", path.display()))?;

        let kill_on_close = match process_safety::KillOnCloseJob::attach(&child, memory_limit_bytes)
        {
            Ok(job) => job,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed to contain engine process: {error}"));
            }
        };
        let stdin = child.stdin.take().ok_or("failed to open engine stdin")?;
        let stdout = child.stdout.take().ok_or("failed to open engine stdout")?;
        let stderr = child.stderr.take().ok_or("failed to open engine stderr")?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || pump_stdout(stdout, tx));
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL_LINES)));
        let stderr_sink = Arc::clone(&stderr_tail);
        std::thread::spawn(move || pump_stderr(stderr, &stderr_sink));
        register_engine_pid(child.id());

        Ok(Self {
            child,
            _kill_on_close: kill_on_close,
            stdin,
            stdout_rx: rx,
            waiting: None,
            last_line_at: Instant::now(),
            stderr_tail,
            last_complaint: None,
            read_timeout: DEFAULT_READ_TIMEOUT,
            memory_limit_bytes,
            memory_seen: None,
        })
    }

    pub fn send(&mut self, cmd: &str) -> Result<(), String> {
        writeln!(self.stdin, "{cmd}")
            .and_then(|()| self.stdin.flush())
            .map_err(|error| self.last_words(&error))
    }

    /// Why a command did not reach the engine. One that ended by itself has often said why, in
    /// lines that nobody has read yet.
    fn last_words(&mut self, error: &std::io::Error) -> String {
        let deadline = Instant::now() + LAST_WORDS;
        loop {
            let line = match self.waiting.take() {
                Some(line) => Ok(line),
                None => self
                    .stdout_rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now())),
            };
            match line {
                Ok(line) => {
                    let _ = self.accept(line);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return self.obituary(),
                Err(mpsc::RecvTimeoutError::Timeout) => return format!("write error: {error}"),
            }
        }
    }

    fn accept(&mut self, line: OutputLine) -> Result<String, String> {
        self.last_line_at = line.at;
        self.enforce_memory_limit()?;
        if let Some(complaint) = complaint(&line.text) {
            self.last_complaint = Some(complaint.to_owned());
        }
        Ok(line.text)
    }

    /// Waits until the engine has written something, but no longer than `limit`.
    fn wait_for_output(&mut self, limit: Duration) {
        if self.waiting.is_none() {
            match self.stdout_rx.recv_timeout(limit) {
                Ok(line) => self.waiting = Some(line),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                // The next read reports why the engine is gone.
                Err(mpsc::RecvTimeoutError::Disconnected) => {}
            }
        }
    }

    pub fn read_line(&mut self) -> Result<String, String> {
        if let Some(line) = self.waiting.take() {
            return self.accept(line);
        }
        let deadline = Instant::now() + self.read_timeout;
        loop {
            self.enforce_memory_limit()?;
            let now = Instant::now();
            if now >= deadline {
                return Err(format!(
                    "read timeout after {} ms",
                    self.read_timeout.as_millis()
                ));
            }
            let wait = RESOURCE_POLL_INTERVAL.min(deadline.saturating_duration_since(now));
            match self.stdout_rx.recv_timeout(wait) {
                Ok(line) => return self.accept(line),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(self.obituary()),
            }
        }
    }

    /// Reads on until the engine says `end`, and shows `hear` what it says before.
    fn read_until(&mut self, end: &str, mut hear: impl FnMut(&str)) -> Result<(), String> {
        let limit = self.read_timeout * LINES_OF_PATIENCE;
        let asked = Instant::now();
        loop {
            if asked.elapsed() > limit {
                return Err(format!("no '{end}' after {} ms", limit.as_millis()));
            }
            let line = self.read_line()?;
            if line == end {
                return Ok(());
            }
            hear(&line);
        }
    }

    /// Why there is no more output: what the engine said last against itself, if it did.
    fn obituary(&mut self) -> String {
        let status = self
            .child
            .try_wait()
            .ok()
            .flatten()
            .map_or_else(|| "unknown status".to_owned(), |status| status.to_string());
        let tail = self
            .stderr_tail
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let said = self.last_complaint.iter().chain(tail.iter());
        let said = said.map(String::as_str).collect::<Vec<_>>().join(" | ");
        if said.is_empty() {
            format!("engine closed stdout ({status})")
        } else {
            format!("engine closed stdout ({status}): {said}")
        }
    }

    pub fn try_read_line(&mut self) -> Result<Option<String>, String> {
        self.enforce_memory_limit()?;
        if let Some(line) = self.waiting.take() {
            return self.accept(line).map(Some);
        }
        match self.stdout_rx.try_recv() {
            Ok(line) => self.accept(line).map(Some),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(self.obituary()),
        }
    }

    pub fn set_read_timeout(&mut self, timeout: Duration) {
        self.read_timeout = timeout;
    }

    fn set_memory_limit_bytes(&mut self, limit: Option<u64>) {
        self.memory_limit_bytes = limit;
        self.memory_seen = None;
    }

    fn enforce_memory_limit(&mut self) -> Result<(), String> {
        let Some(limit) = self.memory_limit_bytes else {
            return Ok(());
        };
        if self
            .memory_seen
            .is_some_and(|seen| seen.elapsed() < MEMORY_POLL_INTERVAL)
        {
            return Ok(());
        }
        self.memory_seen = Some(Instant::now());
        let Ok(working_set) = process_safety::working_set_bytes(&self.child) else {
            return Ok(());
        };
        if working_set <= limit {
            return Ok(());
        }

        let _ = self.child.kill();
        let _ = self.child.wait();
        Err(format!(
            "engine working set exceeded limit: {} MiB > {} MiB",
            working_set / (1024 * 1024),
            limit / (1024 * 1024),
        ))
    }
}

/// Hands on every line until there are no more or `take` wants none. Older engines write names and
/// paths in the code page of their system, so a line need not be UTF-8.
fn each_line(output: impl Read, mut take: impl FnMut(&str) -> bool) {
    let mut reader = BufReader::new(output);
    let mut line = Vec::new();
    while reader
        .read_until(b'\n', &mut line)
        .is_ok_and(|read| read > 0)
        && take(String::from_utf8_lossy(&line).trim_end())
    {
        line.clear();
    }
}

fn pump_stdout(stdout: ChildStdout, tx: mpsc::Sender<OutputLine>) {
    each_line(stdout, |line| {
        let (text, at) = (line.to_owned(), Instant::now());
        tx.send(OutputLine { text, at }).is_ok()
    });
}

fn pump_stderr(stderr: ChildStderr, tail: &Mutex<VecDeque<String>>) {
    each_line(stderr, |line| {
        record_stderr_line(tail, line);
        true
    });
}

fn record_stderr_line(tail: &Mutex<VecDeque<String>>, line: &str) {
    let mut line = line.trim_end().to_string();
    line.truncate(line.floor_char_boundary(STDERR_LINE_BYTES));
    let mut tail = tail.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if tail.len() == STDERR_TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(line);
}

impl Drop for EngineIo {
    fn drop(&mut self) {
        let pid = self.child.id();
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        let deadline = Instant::now() + SHUTDOWN_GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => {
                    unregister_engine_pid(pid);
                    return;
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        unregister_engine_pid(pid);
    }
}

fn live_engine_pids() -> &'static Mutex<HashSet<u32>> {
    static PIDS: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
    PIDS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn register_engine_pid(pid: u32) {
    live_engine_pids()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(pid);
}

fn unregister_engine_pid(pid: u32) {
    live_engine_pids()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&pid);
}

/// Force-kill every engine process spawned through `EngineSession` / `EngineIo`.
pub fn kill_all_engine_processes() {
    let pids: Vec<u32> = live_engine_pids()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .drain()
        .collect();
    for pid in pids {
        #[cfg(unix)]
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
        #[cfg(windows)]
        {
            let _ = pid;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineSearchState {
    Idle,
    Searching,
    Pondering,
}

/// One step of an in-flight search, including incremental `info` lines.
#[derive(Clone, Debug)]
pub enum SearchStep {
    Pending,
    Info(SearchInfo),
    Done(SearchInfo),
}

/// How often a running search looks whether it should be interrupted.
const INTERRUPT_POLL_INTERVAL: Duration = Duration::from_millis(8);

enum SearchPoll {
    Pending,
    Done(SearchInfo),
}

fn forward_search_step(step: SearchStep, on_info: &mut impl FnMut(&SearchInfo)) -> SearchPoll {
    match step {
        SearchStep::Pending => SearchPoll::Pending,
        SearchStep::Info(info) => {
            on_info(&info);
            SearchPoll::Pending
        }
        SearchStep::Done(info) => SearchPoll::Done(info),
    }
}

pub struct EngineSession {
    io: EngineIo,
    driver: Box<dyn ProtocolDriver + Send>,
    protocol: ProtocolKind,
    search_state: EngineSearchState,
    pending_info: SearchInfo,
    /// When the engine was told to search.
    search_began: Instant,
    think_time: Duration,
}

impl EngineSession {
    pub fn spawn(path: &Path, protocol: ProtocolKind) -> Result<Self, String> {
        Self::spawn_with_args(path, &[], protocol)
    }

    pub fn spawn_with_args(
        path: &Path,
        args: &[String],
        protocol: ProtocolKind,
    ) -> Result<Self, String> {
        Self::spawn_with_args_and_memory_limit(path, args, protocol, None)
    }

    pub fn spawn_with_args_and_memory_limit(
        path: &Path,
        args: &[String],
        protocol: ProtocolKind,
        memory_limit_bytes: Option<u64>,
    ) -> Result<Self, String> {
        Self::spawn_configured(path, args, protocol, memory_limit_bytes, None)
    }

    pub fn spawn_configured(
        path: &Path,
        args: &[String],
        protocol: ProtocolKind,
        memory_limit_bytes: Option<u64>,
        read_timeout: Option<Duration>,
    ) -> Result<Self, String> {
        let mut io = EngineIo::spawn_bounded(path, args, memory_limit_bytes)?;
        if let Some(timeout) = read_timeout {
            io.set_read_timeout(timeout);
        }
        let mut driver: Box<dyn ProtocolDriver + Send> = match protocol {
            ProtocolKind::Uci => Box::new(UciDriver::default()),
            ProtocolKind::Xboard => Box::new(XboardDriver::default()),
        };
        driver.initialize(&mut io)?;
        Ok(Self {
            io,
            driver,
            protocol,
            search_state: EngineSearchState::Idle,
            pending_info: SearchInfo::default(),
            search_began: Instant::now(),
            think_time: Duration::ZERO,
        })
    }

    /// How long the last search took on the clock of a game: from the moment the command to search
    /// was written until the line with the move came. Whatever happened between that line and
    /// its reader is not the engine's time.
    pub const fn think_time(&self) -> Duration {
        self.think_time
    }

    pub fn set_read_timeout(&mut self, timeout: Duration) {
        self.io.set_read_timeout(timeout);
    }

    pub fn set_memory_limit_bytes(&mut self, limit: Option<u64>) {
        self.io.set_memory_limit_bytes(limit);
    }

    pub fn process_id(&self) -> u32 {
        self.io.child.id()
    }

    pub fn configure(&mut self, options: &EngineOptions) -> Result<(), String> {
        self.require_idle("configure the engine")?;
        self.driver.configure(&mut self.io, options)
    }

    /// What the engine could not do as it was configured.
    pub fn unmet(&self) -> &[Unmet] {
        self.driver.unmet()
    }

    /// What the engine itself said against its configuration.
    pub fn complaints(&self) -> &[String] {
        self.driver.complaints()
    }

    pub fn new_game(&mut self) -> Result<(), String> {
        self.require_idle("start a new game")?;
        self.driver.new_game(&mut self.io)
    }

    pub const fn search_state(&self) -> EngineSearchState {
        self.search_state
    }

    pub fn start_search(&mut self, req: &SearchRequest) -> Result<(), String> {
        self.begin_search(req, false)
    }

    pub fn start_ponder(&mut self, req: &SearchRequest) -> Result<(), String> {
        self.begin_search(req, true)
    }

    fn begin_search(&mut self, req: &SearchRequest, ponder: bool) -> Result<(), String> {
        self.require_idle(if ponder {
            "start pondering"
        } else {
            "start a search"
        })?;
        self.driver
            .set_position(&mut self.io, &req.fen, &req.moves)?;
        if ponder {
            self.driver.start_ponder(&mut self.io, req)?;
            self.search_state = EngineSearchState::Pondering;
        } else {
            self.driver.start_search(&mut self.io, req)?;
            self.search_state = EngineSearchState::Searching;
        }
        self.search_began = Instant::now();
        self.pending_info = SearchInfo::default();
        Ok(())
    }

    pub fn ponder_hit(&mut self) -> Result<(), String> {
        if self.search_state != EngineSearchState::Pondering {
            return Err("cannot send ponderhit without an active ponder search".to_owned());
        }
        self.driver.ponder_hit(&mut self.io)?;
        self.search_began = Instant::now();
        self.search_state = EngineSearchState::Searching;
        Ok(())
    }

    pub fn poll_search(&mut self) -> Result<Option<SearchInfo>, String> {
        self.require_active("poll a search")?;
        loop {
            match self.poll_search_step()? {
                SearchStep::Pending => return Ok(None),
                SearchStep::Info(_) => {}
                SearchStep::Done(info) => return Ok(Some(info)),
            }
        }
    }

    /// Waits until the engine has written something, but no longer than `limit`. Between two polls
    /// this costs nothing and misses nothing.
    pub fn wait_for_output(&mut self, limit: Duration) {
        self.io.wait_for_output(limit);
    }

    /// One non-blocking read: idle, an updated `info` snapshot, or `bestmove`.
    pub fn poll_search_step(&mut self) -> Result<SearchStep, String> {
        self.require_active("poll a search")?;
        let line = match self.io.try_read_line() {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(SearchStep::Pending),
            Err(error) => {
                self.reset_search_state();
                return Err(error);
            }
        };
        if let Some(result) = self.consume_search_line(&line) {
            return Ok(SearchStep::Done(result));
        }
        Ok(SearchStep::Info(self.pending_info.clone()))
    }

    pub fn wait_for_bestmove(&mut self) -> Result<SearchInfo, String> {
        self.require_active("wait for bestmove")?;
        loop {
            let line = match self.io.read_line() {
                Ok(line) => line,
                Err(error) => {
                    self.reset_search_state();
                    return Err(error);
                }
            };
            if let Some(result) = self.consume_search_line(&line) {
                return Ok(result);
            }
        }
    }

    pub fn stop_search(&mut self) -> Result<SearchInfo, String> {
        self.require_active("stop a search")?;
        if let Err(error) = self.driver.stop_search(&mut self.io) {
            self.reset_search_state();
            return Err(error);
        }
        self.wait_for_bestmove()
    }

    pub fn search(&mut self, req: &SearchRequest) -> Result<SearchInfo, String> {
        self.start_search(req)?;
        self.wait_for_bestmove()
    }

    pub const fn protocol(&self) -> ProtocolKind {
        self.protocol
    }

    pub fn supports_stop(&self) -> bool {
        self.driver.supports_stop()
    }

    /// Run a search, sending the protocol stop command if `interrupt` becomes true.
    ///
    /// UCI uses `stop` (engine still replies `bestmove`). XBoard uses `?`.
    /// If the protocol cannot interrupt, this falls back to a blocking search.
    pub fn search_interruptible(
        &mut self,
        req: &SearchRequest,
        interrupt: impl Fn() -> bool,
    ) -> Result<SearchInfo, String> {
        self.search_interruptible_with_info(req, interrupt, |_| {})
    }

    pub fn search_interruptible_with_info(
        &mut self,
        req: &SearchRequest,
        interrupt: impl Fn() -> bool,
        mut on_info: impl FnMut(&SearchInfo),
    ) -> Result<SearchInfo, String> {
        if !self.supports_stop() {
            return self.search(req);
        }
        self.start_search(req)?;
        loop {
            if interrupt() {
                return self.stop_search();
            }
            match forward_search_step(self.poll_search_step()?, &mut on_info) {
                SearchPoll::Pending => self.io.wait_for_output(INTERRUPT_POLL_INTERVAL),
                SearchPoll::Done(info) => return Ok(info),
            }
        }
    }

    fn consume_search_line(&mut self, line: &str) -> Option<SearchInfo> {
        let best = self
            .driver
            .parse_output_line(line, &mut self.pending_info)?;
        self.pending_info.best_move = best;
        self.think_time = self
            .io
            .last_line_at
            .saturating_duration_since(self.search_began);
        self.search_state = EngineSearchState::Idle;
        Some(std::mem::take(&mut self.pending_info))
    }

    fn require_idle(&self, operation: &str) -> Result<(), String> {
        if self.search_state == EngineSearchState::Idle {
            Ok(())
        } else {
            Err(format!(
                "cannot {operation} while engine is {:?}",
                self.search_state
            ))
        }
    }

    fn require_active(&self, operation: &str) -> Result<(), String> {
        if self.search_state == EngineSearchState::Idle {
            Err(format!("cannot {operation} while engine is idle"))
        } else {
            Ok(())
        }
    }

    fn reset_search_state(&mut self) {
        self.search_state = EngineSearchState::Idle;
        self.pending_info = SearchInfo::default();
    }
}

pub fn analyze_once(
    path: &Path,
    protocol: ProtocolKind,
    options: &EngineOptions,
    req: &SearchRequest,
) -> Result<SearchInfo, String> {
    let mut session = EngineSession::spawn(path, protocol)?;
    session.configure(options)?;
    session.search(req)
}

#[derive(Default)]
struct UciDriver {
    advertised: Vec<AdvertisedUciOption>,
    unmet: Vec<Unmet>,
    complaints: Vec<String>,
    /// The name of the variant it was told to play. Empty for chess.
    variant: String,
    chess960: bool,
}

/// What a line says against an option that was set.
fn complaint(line: &str) -> Option<&str> {
    let said = match line.strip_prefix("info string") {
        Some(said) => said.trim(),
        // Results of a search come by the thousand.
        None if line.starts_with("info ") || line.starts_with("option ") => return None,
        None => line.trim(),
    };
    let plain = said.to_ascii_lowercase();
    let signs = [
        "error",
        "no such option",
        "unknown option",
        "unknown command",
        "invalid",
        "failed",
    ];
    signs
        .iter()
        .any(|sign| plain.contains(sign))
        .then_some(said)
}

/// The name of a variant in front of a FEN, as in `atomic rnbqkbnr/… w KQkq - 0 1`, and the FEN
/// that engines read.
pub fn split_variant(fen: &str) -> (&str, &str) {
    let fen = fen.trim();
    match fen.split_once(char::is_whitespace) {
        Some((name, rest)) if !name.contains('/') && rest.contains('/') => {
            (name, rest.trim_start())
        }
        _ => ("", fen),
    }
}

/// Whether castling begins elsewhere than in chess, which engines have to be told.
fn castles_from_elsewhere(fen: &str) -> bool {
    let mut fields = fen.split_whitespace();
    let rows = fields.next().unwrap_or_default();
    // Crazyhouse has the pieces in hand behind the board, and a mark behind each promoted piece.
    let rows = rows.split('[').next().unwrap_or_default();
    let rights = fields.nth(1).unwrap_or_default();
    let first_row = |row: Option<&str>| {
        let pieces = row.unwrap_or_default().chars().filter(|sign| *sign != '~');
        let squares = pieces.flat_map(|piece| {
            let empty = piece.to_digit(10).map_or(0, |count| count as usize);
            std::iter::repeat_n(' ', empty).chain((empty == 0).then_some(piece))
        });
        squares.collect::<Vec<_>>()
    };
    let (black, white) = (
        first_row(rows.split('/').next()),
        first_row(rows.rsplit('/').next()),
    );
    // A right that no rook supports says nothing.
    let other = |row: &[char], king, rook, corner: usize| {
        let Some(home) = row.iter().position(|piece| *piece == king) else {
            return false;
        };
        let side = if corner == 0 {
            0..home
        } else {
            home..row.len()
        };
        row[side].contains(&rook) && (home != 4 || row.get(corner) != Some(&rook))
    };
    rights.chars().any(|right| match right {
        'K' => other(&white, 'K', 'R', 7),
        'Q' => other(&white, 'K', 'R', 0),
        'k' => other(&black, 'k', 'r', 7),
        'q' => other(&black, 'k', 'r', 0),
        _ => right.is_ascii_alphabetic(),
    })
}

impl UciDriver {
    /// Whether the engine offers this option, and this choice of it if it has choices.
    fn offers(&self, name: &str, choice: &str) -> bool {
        self.advertised.iter().any(|option| {
            option.name.eq_ignore_ascii_case(name)
                && (option.choices.is_empty()
                    || option
                        .choices
                        .iter()
                        .any(|one| one.eq_ignore_ascii_case(choice)))
        })
    }

    /// Tells the engine which game the next position belongs to, if that changed.
    fn set_rules(
        &mut self,
        io: &mut EngineIo,
        variant: &str,
        chess960: bool,
    ) -> Result<(), String> {
        if self.variant != variant {
            let name = if variant.is_empty() { "chess" } else { variant };
            if !self.offers("UCI_Variant", name) {
                return Err(format!("it does not play {name}"));
            }
            io.send(&uci_setoption_command("UCI_Variant", name)?)?;
            variant.clone_into(&mut self.variant);
        }
        if self.chess960 != chess960 {
            if !self.offers("UCI_Chess960", "true") {
                return Err("it does not play Chess960".to_owned());
            }
            io.send(&uci_setoption_command(
                "UCI_Chess960",
                &chess960.to_string(),
            )?)?;
            self.chess960 = chess960;
        }
        Ok(())
    }

    fn parse_info_line(&self, line: &str, info: &mut SearchInfo) {
        let mut tokens = line.split_whitespace();
        if tokens.next() != Some("info") {
            return;
        }
        while let Some(token) = tokens.next() {
            match token {
                "depth" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.depth = v;
                    }
                }
                "seldepth" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.seldepth = v;
                    }
                }
                "score" => {
                    let kind = tokens.next();
                    let value = tokens.next().and_then(|value| value.parse::<i32>().ok());
                    match (kind, value) {
                        (Some("cp"), Some(score)) => info.score = score,
                        (Some("mate"), Some(mate)) => {
                            info.score = if mate > 0 {
                                29_000 - mate
                            } else {
                                -29_000 - mate
                            };
                        }
                        _ => {}
                    }
                }
                "nodes" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.nodes = v;
                    }
                }
                "nps" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.nps = v;
                    }
                }
                "time" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.time_ms = v;
                    }
                }
                "hashfull" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.hashfull = v;
                    }
                }
                "tbhits" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.tablebase_hits = v;
                    }
                }
                "currmove" => info.current_move = tokens.next().map(ToOwned::to_owned),
                "currmovenumber" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.current_move_number = v;
                    }
                }
                "multipv" => {
                    if let Some(v) = tokens.next().and_then(|value| value.parse().ok()) {
                        info.multipv = v;
                    }
                }
                "pv" => {
                    info.pv.clear();
                    info.pv.extend(tokens.map(ToOwned::to_owned));
                    let rank = if info.multipv == 0 { 1 } else { info.multipv };
                    let line = MultiPvLine {
                        multipv: rank,
                        score: info.score,
                        depth: info.depth,
                        pv: info.pv.clone(),
                    };
                    take_line(&mut info.multipv_lines, line);
                    break;
                }
                "string" => {
                    info.message = Some(tokens.collect::<Vec<_>>().join(" "));
                    break;
                }
                _ => {}
            }
        }
    }
}

fn uci_setoption_command(name: &str, value: &str) -> Result<String, String> {
    let name = name.trim();
    let value = value.trim();
    if name.is_empty() {
        return Err("UCI option name cannot be empty".to_string());
    }
    if name.chars().any(char::is_control) || value.chars().any(char::is_control) {
        return Err("UCI option names and values cannot contain control characters".to_string());
    }
    Ok(format!("setoption name {name} value {value}"))
}

fn uci_position_command(fen: &str, moves: &[String]) -> String {
    let mut command = format!("position fen {fen}");
    if !moves.is_empty() {
        command.push_str(" moves ");
        command.push_str(&moves.join(" "));
    }
    command
}

fn uci_initialization_commands() -> [&'static str; 2] {
    // A leading no-op makes startup tolerant of clients that emit a UTF-8 BOM
    // before their first redirected command.
    ["", "uci"]
}

impl ProtocolDriver for UciDriver {
    fn initialize(&mut self, io: &mut EngineIo) -> Result<(), String> {
        for command in uci_initialization_commands() {
            io.send(command)?;
        }
        io.read_until("uciok", |line| {
            self.advertised
                .extend(uci_options::parse_uci_option_line(line));
        })?;
        io.send("isready")?;
        io.read_until("readyok", |_| {})
    }

    fn configure(&mut self, io: &mut EngineIo, options: &EngineOptions) -> Result<(), String> {
        let routed = route_options(
            &self.advertised,
            options.hash_mb,
            options.threads,
            options.own_book,
            &options.custom,
        );
        self.unmet = routed.unmet;
        self.complaints.clear();
        for (name, value) in routed.commands {
            io.send(&uci_setoption_command(&name, &value)?)?;
        }
        io.send("isready")?;
        io.read_until("readyok", |line| {
            self.complaints
                .extend(complaint(line).map(ToOwned::to_owned));
        })
    }

    fn new_game(&mut self, io: &mut EngineIo) -> Result<(), String> {
        io.send("ucinewgame")?;
        io.send("isready")?;
        io.read_until("readyok", |_| {})
    }

    fn set_position(
        &mut self,
        io: &mut EngineIo,
        fen: &str,
        moves: &[String],
    ) -> Result<(), String> {
        let (variant, fen) = split_variant(fen);
        self.set_rules(io, variant, castles_from_elsewhere(fen))?;
        io.send(&uci_position_command(fen, moves))
    }

    fn start_search(&mut self, io: &mut EngineIo, req: &SearchRequest) -> Result<(), String> {
        io.send(&uci_go_command(req))
    }

    fn start_ponder(&mut self, io: &mut EngineIo, req: &SearchRequest) -> Result<(), String> {
        io.send(&uci_ponder_command(req))
    }

    fn ponder_hit(&mut self, io: &mut EngineIo) -> Result<(), String> {
        io.send("ponderhit")
    }

    fn stop_search(&mut self, io: &mut EngineIo) -> Result<(), String> {
        io.send(protocol_stop_command(ProtocolKind::Uci).expect("uci stop"))
    }

    fn supports_stop(&self) -> bool {
        true
    }

    fn unmet(&self) -> &[Unmet] {
        &self.unmet
    }

    fn complaints(&self) -> &[String] {
        &self.complaints
    }

    fn parse_output_line(&mut self, line: &str, info: &mut SearchInfo) -> Option<String> {
        if line.starts_with("info ") {
            self.parse_info_line(line, info);
            return None;
        }
        if line.starts_with("bestmove ") {
            let mut tokens = line.split_whitespace();
            let _ = tokens.next();
            let best_move = tokens.next().map(ToOwned::to_owned);
            if tokens.next() == Some("ponder") {
                info.ponder_move = tokens.next().map(ToOwned::to_owned);
            }
            return best_move;
        }
        None
    }
}

/// What an XBoard engine announces about itself. What it leaves out has the value that the
/// protocol gives it.
#[derive(Debug, Default, PartialEq, Eq)]
struct XboardFeatures {
    setboard: bool,
    usermove: bool,
    memory: bool,
    smp: bool,
    ping: bool,
    done: Option<bool>,
}

impl XboardFeatures {
    /// Reads a line such as `feature ping=1 myname="A B" done=1`, and answers each feature.
    fn read(&mut self, line: &str) -> Vec<String> {
        let mut answers = Vec::new();
        let mut rest = line.trim_start_matches("feature").trim_start();
        while let Some((name, after)) = rest.split_once('=') {
            let (value, next) = match after.strip_prefix('"') {
                Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
                None => after.split_once(' ').unwrap_or((after, "")),
            };
            rest = next.trim_start();
            let (name, on) = (name.trim(), value == "1");
            let accepted = match name {
                "setboard" => set(&mut self.setboard, on),
                "usermove" => set(&mut self.usermove, on),
                "memory" => set(&mut self.memory, on),
                "smp" => set(&mut self.smp, on),
                "ping" => set(&mut self.ping, on),
                "done" => {
                    self.done = Some(on);
                    continue;
                }
                // Moves are written with coordinates.
                "san" => !on,
                _ => true,
            };
            let answer = if accepted { "accepted" } else { "rejected" };
            answers.push(format!("{answer} {name}"));
        }
        answers
    }
}

fn set(feature: &mut bool, on: bool) -> bool {
    *feature = on;
    true
}

/// How long an engine may take to begin with its features. Old engines have none.
const XBOARD_FEATURES: Duration = Duration::from_secs(2);

#[derive(Default)]
struct XboardDriver {
    features: XboardFeatures,
    unmet: Vec<Unmet>,
    black_moves: bool,
}

impl XboardDriver {
    fn parse_post_line(&self, line: &str, info: &mut SearchInfo) {
        // Typical post format: "<depth> <score> <time> <nodes> <pv...>"
        let mut it = line.split_whitespace();
        let depth = it.next().and_then(|s| s.parse::<i32>().ok());
        let score = it.next().and_then(|s| s.parse::<i32>().ok());
        let time = it.next().and_then(|s| s.parse::<u64>().ok());
        let nodes = it.next().and_then(|s| s.parse::<u64>().ok());
        if let Some(d) = depth {
            info.depth = d;
        }
        if let Some(s) = score {
            info.score = s;
        }
        if let Some(n) = nodes {
            info.nodes = n;
        }
        if let Some(centiseconds) = time {
            info.time_ms = centiseconds.saturating_mul(10);
        }
        info.pv.clear();
        info.pv.extend(it.map(ToOwned::to_owned));
    }
}

impl ProtocolDriver for XboardDriver {
    fn initialize(&mut self, io: &mut EngineIo) -> Result<(), String> {
        io.send("xboard")?;
        io.send("protover 2")?;
        let asked = Instant::now();
        let limit = io.read_timeout * LINES_OF_PATIENCE;
        while self.features.done != Some(true) {
            // An engine that said "done=0" asked for time, which the read limit gives it.
            let line = if self.features.done == Some(false) {
                if asked.elapsed() > limit {
                    return Err(format!("no 'done=1' after {} ms", limit.as_millis()));
                }
                io.read_line()?
            } else {
                let left = XBOARD_FEATURES.saturating_sub(asked.elapsed());
                if left.is_zero() {
                    break;
                }
                io.wait_for_output(left);
                match io.try_read_line()? {
                    Some(line) => line,
                    None => break,
                }
            };
            if line.starts_with("feature ") {
                for answer in self.features.read(&line) {
                    io.send(&answer)?;
                }
            }
        }
        for command in ["new", "easy", "post"] {
            io.send(command)?;
        }
        Ok(())
    }

    fn configure(&mut self, io: &mut EngineIo, options: &EngineOptions) -> Result<(), String> {
        self.unmet.clear();
        let wanted = [
            ("memory", "Hash", options.hash_mb, self.features.memory),
            ("cores", "Threads", options.threads, self.features.smp),
        ];
        for (command, name, value, known) in wanted {
            match value {
                Some(value) if known => io.send(&format!("{command} {value}"))?,
                Some(_) => self.unmet.push(Unmet::Missing {
                    name: name.to_owned(),
                }),
                None => {}
            }
        }
        for (name, _) in &options.custom {
            self.unmet.push(Unmet::Missing { name: name.clone() });
        }
        Ok(())
    }

    fn new_game(&mut self, io: &mut EngineIo) -> Result<(), String> {
        for command in ["new", "easy", "post"] {
            io.send(command)?;
        }
        Ok(())
    }

    fn set_position(
        &mut self,
        io: &mut EngineIo,
        fen: &str,
        moves: &[String],
    ) -> Result<(), String> {
        let (variant, fen) = split_variant(fen);
        if !variant.is_empty() {
            return Err(format!("it does not play {variant}"));
        }
        if castles_from_elsewhere(fen) {
            return Err("it does not play Chess960".to_owned());
        }
        let black_begins = fen.split_whitespace().nth(1) == Some("b");
        self.black_moves = black_begins != (moves.len() % 2 == 1);
        io.send("force")?;
        io.send(&format!("setboard {fen}"))?;
        let prefix = if self.features.usermove {
            "usermove "
        } else {
            ""
        };
        for mv in moves {
            io.send(&format!("{prefix}{mv}"))?;
        }
        Ok(())
    }

    fn start_search(&mut self, io: &mut EngineIo, req: &SearchRequest) -> Result<(), String> {
        for command in xboard_limits(req, self.black_moves) {
            io.send(&command)?;
        }
        io.send("go")
    }

    fn unmet(&self) -> &[Unmet] {
        &self.unmet
    }

    fn stop_search(&mut self, io: &mut EngineIo) -> Result<(), String> {
        io.send(protocol_stop_command(ProtocolKind::Xboard).expect("xboard stop"))
    }

    fn supports_stop(&self) -> bool {
        true
    }

    fn parse_output_line(&mut self, line: &str, info: &mut SearchInfo) -> Option<String> {
        if let Some(rest) = line.strip_prefix("move ") {
            return rest.split_whitespace().next().map(ToString::to_string);
        }

        if line
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c == '-')
        {
            self.parse_post_line(line, info);
        }
        None
    }
}

/// The limits of a search in the words of XBoard. Its clocks count hundredths of a second.
fn xboard_limits(req: &SearchRequest, black_moves: bool) -> Vec<String> {
    let mut limits = Vec::new();
    if let Some(movetime) = req.movetime {
        limits.push(format!("st {}", movetime.as_millis().div_ceil(1000).max(1)));
    } else if let Some(clock) = req.clock {
        let white = (clock.white_ms, clock.white_inc_ms);
        let black = (clock.black_ms, clock.black_inc_ms);
        let ((own, increment), (other, _)) = if black_moves {
            (black, white)
        } else {
            (white, black)
        };
        let seconds = own / 1000;
        limits.push(format!(
            "level 0 {}:{:02} {}",
            seconds / 60,
            seconds % 60,
            increment / 1000
        ));
        limits.push(format!("time {}", (own / 10).max(1)));
        limits.push(format!("otim {}", (other / 10).max(1)));
    }
    if limits.is_empty() || (1..DEEPEST).contains(&req.depth) {
        limits.push(format!("sd {}", req.depth.max(1)));
    }
    limits
}

pub fn protocol_stop_command(kind: ProtocolKind) -> Option<&'static str> {
    match kind {
        ProtocolKind::Uci => Some("stop"),
        ProtocolKind::Xboard => Some("?"),
    }
}

fn uci_go_command(req: &SearchRequest) -> String {
    uci_go_command_with_prefix(req, "go")
}

fn uci_ponder_command(req: &SearchRequest) -> String {
    uci_go_command_with_prefix(req, "go ponder")
}

/// From here on a depth is no limit beside a time.
const DEEPEST: i32 = 64;

fn uci_go_command_with_prefix(req: &SearchRequest, prefix: &str) -> String {
    use std::fmt::Write;
    let mut cmd = String::from(prefix);
    // Writing to a string does not fail.
    let _ = if let Some(nodes) = req.node_limit {
        write!(cmd, " nodes {}", nodes.max(1))
    } else if let Some(movetime) = req.movetime {
        write!(cmd, " movetime {}", movetime.as_millis().max(1))
    } else if let Some(clock) = req.clock {
        write!(
            cmd,
            " wtime {} btime {} winc {} binc {}",
            clock.white_ms.max(1),
            clock.black_ms.max(1),
            clock.white_inc_ms,
            clock.black_inc_ms
        )
    } else {
        write!(cmd, " depth {}", req.depth.max(1))
    };
    let timed = req.node_limit.is_none() && (req.movetime.is_some() || req.clock.is_some());
    if timed && (1..DEEPEST).contains(&req.depth) {
        let _ = write!(cmd, " depth {}", req.depth);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uci_info_line_parse_cp() {
        let drv = UciDriver::default();
        let mut info = SearchInfo::default();
        drv.parse_info_line(
            "info depth 12 seldepth 18 score cp 45 nodes 12345 nps 900000 time 27 hashfull 12 tbhits 3 currmove e2e4 currmovenumber 4 pv e2e4 e7e5",
            &mut info,
        );
        assert_eq!(info.depth, 12);
        assert_eq!(info.score, 45);
        assert_eq!(info.nodes, 12345);
        assert_eq!(info.nps, 900000);
        assert_eq!(info.seldepth, 18);
        assert_eq!(info.time_ms, 27);
        assert_eq!(info.hashfull, 12);
        assert_eq!(info.tablebase_hits, 3);
        assert_eq!(info.current_move.as_deref(), Some("e2e4"));
        assert_eq!(info.current_move_number, 4);
        assert_eq!(info.pv, ["e2e4", "e7e5"]);
    }

    #[test]
    fn uci_and_xboard_advertise_stop_commands() {
        assert_eq!(protocol_stop_command(ProtocolKind::Uci), Some("stop"));
        assert_eq!(protocol_stop_command(ProtocolKind::Xboard), Some("?"));
        assert!(UciDriver::default().supports_stop());
        assert!(XboardDriver::default().supports_stop());
    }

    #[test]
    fn search_step_carries_incremental_and_final_info() {
        let info = SearchInfo {
            depth: 8,
            best_move: "e2e4".into(),
            ..SearchInfo::default()
        };
        match SearchStep::Info(info.clone()) {
            SearchStep::Info(snapshot) => assert_eq!(snapshot.depth, 8),
            other => panic!("expected info, got {other:?}"),
        }
        match SearchStep::Done(info) {
            SearchStep::Done(done) => assert_eq!(done.best_move, "e2e4"),
            other => panic!("expected done, got {other:?}"),
        }
        assert!(matches!(SearchStep::Pending, SearchStep::Pending));
    }

    #[test]
    fn search_info_steps_are_forwarded_to_the_callback() {
        let info = SearchInfo {
            depth: 11,
            score: 42,
            pv: vec!["e2e4".into()],
            ..SearchInfo::default()
        };
        let mut seen = Vec::new();
        assert!(matches!(
            forward_search_step(SearchStep::Pending, &mut |_| {}),
            SearchPoll::Pending
        ));
        assert!(matches!(
            forward_search_step(SearchStep::Info(info.clone()), &mut |snapshot| {
                seen.push((snapshot.depth, snapshot.score, snapshot.pv.clone()));
            }),
            SearchPoll::Pending
        ));
        assert_eq!(seen, vec![(11, 42, vec!["e2e4".to_owned()])]);
        match forward_search_step(SearchStep::Done(info), &mut |_| {}) {
            SearchPoll::Done(done) => assert_eq!(done.depth, 11),
            SearchPoll::Pending => panic!("done step must finish the search"),
        }
    }

    #[test]
    fn test_uci_info_line_accumulates_multipv() {
        let drv = UciDriver::default();
        let mut info = SearchInfo::default();
        drv.parse_info_line(
            "info depth 10 multipv 1 score cp 30 pv e2e4 e7e5",
            &mut info,
        );
        drv.parse_info_line(
            "info depth 10 multipv 2 score cp 20 pv d2d4 d7d5",
            &mut info,
        );
        assert_eq!(info.multipv_lines.len(), 2);
        assert_eq!(info.multipv_lines[0].multipv, 1);
        assert_eq!(info.multipv_lines[0].pv, ["e2e4", "e7e5"]);
        assert_eq!(info.multipv_lines[1].multipv, 2);
        assert_eq!(info.multipv_lines[1].score, 20);
    }

    #[test]
    fn a_move_that_changes_its_place_is_not_listed_twice() {
        let driver = UciDriver::default();
        let mut info = SearchInfo::default();
        for line in [
            "info depth 10 multipv 1 score cp 30 pv e2e4 e7e5",
            "info depth 10 multipv 2 score cp 20 pv d2d4 d7d5",
            "info depth 10 multipv 3 score cp 10 pv c2c4 e7e5",
            "info depth 11 multipv 1 score cp 30 pv e2e4 c7c5",
            "info depth 11 multipv 2 score cp 25 pv c2c4 c7c5",
        ] {
            driver.parse_info_line(line, &mut info);
        }
        let listed: Vec<_> = info
            .multipv_lines
            .iter()
            .map(|line| (line.multipv, line.depth, line.pv[0].as_str()))
            .collect();
        assert_eq!(listed, [(1, 11, "e2e4"), (2, 11, "c2c4"), (3, 10, "d2d4")]);
    }

    #[test]
    fn test_uci_info_line_parse_mate() {
        let drv = UciDriver::default();
        let mut info = SearchInfo::default();
        drv.parse_info_line("info depth 10 score mate 3 nodes 1000", &mut info);
        assert_eq!(info.depth, 10);
        assert_eq!(info.score, 28_997);
        assert_eq!(info.nodes, 1000);
    }

    #[test]
    fn test_uci_bestmove_parse_ponder() {
        let mut driver = UciDriver::default();
        let mut info = SearchInfo::default();
        let best = driver.parse_output_line("bestmove e2e4 ponder e7e5", &mut info);
        assert_eq!(best.as_deref(), Some("e2e4"));
        assert_eq!(info.ponder_move.as_deref(), Some("e7e5"));
    }

    #[test]
    fn test_xboard_parse_post_line() {
        let drv = XboardDriver::default();
        let mut info = SearchInfo::default();
        drv.parse_post_line("14 36 1234 987654 e2e4 e7e5", &mut info);
        assert_eq!(info.depth, 14);
        assert_eq!(info.score, 36);
        assert_eq!(info.nodes, 987654);
    }

    #[test]
    fn xboard_features_are_read_and_answered() {
        let mut features = XboardFeatures::default();
        let answers =
            features.read("feature setboard=1 san=1 myname=\"Old Fish 3\" usermove=0 smp=1 done=1");
        assert_eq!(
            answers,
            [
                "accepted setboard",
                "rejected san",
                "accepted myname",
                "accepted usermove",
                "accepted smp"
            ]
        );
        assert!(features.setboard && features.smp);
        assert!(!features.usermove && !features.memory);
        assert_eq!(features.done, Some(true));
    }

    #[cfg(unix)]
    #[test]
    fn a_uci_engine_is_told_which_game_it_plays() {
        let heard = std::env::temp_dir().join(format!("mujrim-variants-{}", std::process::id()));
        let engine = format!(
            r#"while read -r line; do echo "$line" >> '{}'; case "$line" in
uci) echo 'option name UCI_Variant type combo default chess var chess var atomic'
echo 'option name UCI_Chess960 type check default false'; echo uciok;;
isready) echo readyok;; go*) echo 'bestmove e2e4';; quit) exit;; esac; done"#,
            heard.display()
        );
        let arguments = ["-c".to_owned(), engine];
        let start = Path::new("/bin/sh");
        let mut session = EngineSession::spawn_with_args(start, &arguments, ProtocolKind::Uci)
            .expect("the engine starts");
        let chess = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let atomic = format!("atomic {chess}");
        let shuffled = "bnrbkqnr/pppppppp/8/8/8/8/PPPPPPPP/BNRBKQNR w KQkq - 0 1";
        for fen in [chess, &atomic, &atomic, shuffled, chess] {
            let request = SearchRequest::depth_only(fen.to_owned(), 1);
            session.search(&request).expect("a move");
        }
        let horde = SearchRequest::depth_only(format!("horde {chess}"), 1);
        let refused = session.search(&horde).expect_err("it has no such game");
        assert_eq!(refused, "it does not play horde");
        drop(session);
        let told = std::fs::read_to_string(&heard).expect("what it heard");
        let _ = std::fs::remove_file(&heard);
        let position = |fen: &str| format!("position fen {fen}");
        let wanted = [
            position(chess),
            "setoption name UCI_Variant value atomic".to_owned(),
            position(chess),
            position(chess),
            "setoption name UCI_Variant value chess".to_owned(),
            "setoption name UCI_Chess960 value true".to_owned(),
            position(shuffled),
            "setoption name UCI_Chess960 value false".to_owned(),
            position(chess),
        ];
        let told = told
            .lines()
            .filter(|line| line.contains("UCI_") || line.starts_with("pos"));
        assert_eq!(told.collect::<Vec<_>>(), wanted);
    }

    #[test]
    fn chess960_is_known_by_its_castling() {
        let castles = |fen| castles_from_elsewhere(fen);
        assert!(castles("1r2k1r1/8/8/8/8/8/8/1R2K1R1 w GBgb - 0 1"));
        assert!(castles("r2k3r/8/8/8/8/8/8/R2K3R w KQkq - 0 1"));
        assert!(!castles("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1"));
        assert!(!castles("4k3/8/8/8/8/8/8/4K3 w KQkq - 0 1"));
        assert!(!castles("4k3/8/8/8/8/8/8/4K3 w - - 0 1"));
        let promoted = "r1b1k2r/pppp1ppp/8/8/8/8/PPPP1PPP/R1Q~1K2R[Qn] w KQkq - 0 1";
        assert!(!castles(promoted));
        assert!(castles(&promoted.replace("1K2R", "K3R")));
    }

    #[test]
    fn xboard_gets_the_clock_of_the_side_that_moves() {
        let request = SearchRequest {
            clock: Some(ClockLimit {
                white_ms: 180_000,
                black_ms: 65_500,
                white_inc_ms: 2_000,
                black_inc_ms: 2_000,
            }),
            ..SearchRequest::depth_only(String::new(), 64)
        };
        assert_eq!(
            xboard_limits(&request, true),
            ["level 0 1:05 2", "time 6550", "otim 18000"]
        );
        assert_eq!(xboard_limits(&request, false)[1], "time 18000");
        let fixed = SearchRequest {
            movetime: Some(Duration::from_millis(1_200)),
            depth: 9,
            ..request
        };
        assert_eq!(xboard_limits(&fixed, false), ["st 2", "sd 9"]);
        let deep = SearchRequest::depth_only(String::new(), 7);
        assert_eq!(xboard_limits(&deep, false), ["sd 7"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_xboard_engine_is_told_what_it_understands() {
        let heard = std::env::temp_dir().join(format!("mujrim-xboard-{}", std::process::id()));
        let engine = format!(
            r#"while read -r line; do echo "$line" >> '{}'; case "$line" in
protover*) echo 'feature setboard=1 usermove=1 memory=1 myname="A B" done=1';;
go) echo '3 25 10 400 e7e5'; echo 'move e7e5';; quit) exit;;
esac; done"#,
            heard.display()
        );
        let args = ["-c".to_owned(), engine];
        let mut session =
            EngineSession::spawn_with_args(Path::new("/bin/sh"), &args, ProtocolKind::Xboard)
                .expect("an engine");
        session
            .configure(&EngineOptions {
                hash_mb: Some(64),
                threads: Some(2),
                ..EngineOptions::default()
            })
            .expect("options");
        let missing = Unmet::Missing {
            name: "Threads".to_owned(),
        };
        assert_eq!(session.unmet(), [missing]);
        let request = SearchRequest {
            moves: vec!["e2e4".to_owned()],
            movetime: Some(Duration::from_secs(1)),
            ..SearchRequest::depth_only("start w - - 0 1".to_owned(), 64)
        };
        let found = session.search(&request).expect("a move");
        assert_eq!((found.best_move.as_str(), found.score), ("e7e5", 25));
        drop(session);
        let told = std::fs::read_to_string(&heard).expect("a note");
        let _ = std::fs::remove_file(&heard);
        assert!(
            told.contains("memory 64\nforce\nsetboard start w - - 0 1\nusermove e2e4\nst 1\ngo\n"),
            "{told}"
        );
        assert!(!told.contains("cores"), "{told}");
    }

    #[test]
    fn test_protocol_display() {
        assert_eq!(ProtocolKind::Uci.to_string(), "uci");
        assert_eq!(ProtocolKind::Xboard.to_string(), "xboard");
    }

    #[test]
    fn custom_uci_option_command_supports_paths_with_spaces() {
        assert_eq!(
            uci_setoption_command("EvalFile", r"C:\Networks\Reckless v60.nnue").unwrap(),
            r"setoption name EvalFile value C:\Networks\Reckless v60.nnue"
        );
    }

    #[test]
    fn custom_uci_option_rejects_protocol_injection() {
        assert!(uci_setoption_command("EvalFile\nisready", "network.nnue").is_err());
        assert!(uci_setoption_command("EvalFile", "network.nnue\nquit").is_err());
    }

    #[test]
    fn uci_position_command_preserves_history() {
        let moves = vec!["e2e4".to_string(), "e7e5".to_string()];
        assert_eq!(
            uci_position_command("start-fen", &moves),
            "position fen start-fen moves e2e4 e7e5"
        );
        assert_eq!(
            uci_position_command("start-fen", &[]),
            "position fen start-fen"
        );
    }

    #[test]
    fn uci_initialization_starts_with_a_portable_no_op() {
        assert_eq!(uci_initialization_commands(), ["", "uci"]);
    }

    #[test]
    fn a_search_has_one_limit_unless_a_depth_was_chosen() {
        let request = SearchRequest {
            fen: String::new(),
            moves: Vec::new(),
            depth: 64,
            movetime: Some(Duration::from_millis(250)),
            node_limit: Some(1_000),
            clock: None,
        };

        assert_eq!(uci_go_command(&request), "go nodes 1000");

        let request = SearchRequest {
            node_limit: None,
            ..request
        };
        assert_eq!(uci_go_command(&request), "go movetime 250");

        let request = SearchRequest {
            movetime: None,
            clock: Some(ClockLimit {
                white_ms: 180_000,
                black_ms: 179_000,
                white_inc_ms: 2_000,
                black_inc_ms: 2_000,
            }),
            ..request
        };
        assert_eq!(
            uci_go_command(&request),
            "go wtime 180000 btime 179000 winc 2000 binc 2000"
        );

        let request = SearchRequest {
            clock: None,
            ..request
        };
        assert_eq!(uci_go_command(&request), "go depth 64");

        let request = SearchRequest {
            movetime: Some(Duration::from_secs(3)),
            depth: 12,
            ..request
        };
        assert_eq!(uci_go_command(&request), "go movetime 3000 depth 12");
    }

    #[test]
    fn what_an_engine_says_against_an_option_is_kept() {
        for (line, said) in [
            ("No such option: Foo", Some("No such option: Foo")),
            (
                "info string ERROR: The network file x.nnue was not loaded successfully.",
                Some("ERROR: The network file x.nnue was not loaded successfully."),
            ),
            ("info string Using 2 threads", None),
        ] {
            assert_eq!(complaint(line), said);
        }
    }

    #[test]
    fn uci_ponder_command_preserves_the_selected_hard_limit() {
        let request = SearchRequest {
            fen: String::new(),
            moves: vec!["e2e4".to_owned(), "e7e5".to_owned()],
            depth: 32,
            movetime: None,
            node_limit: Some(50_000),
            clock: None,
        };
        assert_eq!(uci_ponder_command(&request), "go ponder nodes 50000");

        let request = SearchRequest {
            node_limit: None,
            movetime: Some(Duration::from_millis(750)),
            ..request
        };
        assert_eq!(
            uci_ponder_command(&request),
            "go ponder movetime 750 depth 32"
        );
    }

    #[test]
    fn stderr_tail_is_bounded_and_utf8_safe() {
        let tail = Mutex::new(VecDeque::new());
        for index in 0..(STDERR_TAIL_LINES + 3) {
            record_stderr_line(&tail, &format!("line-{index}"));
        }
        record_stderr_line(&tail, &"é".repeat(STDERR_LINE_BYTES));

        let tail = tail.lock().unwrap();
        assert_eq!(tail.len(), STDERR_TAIL_LINES);
        assert_eq!(tail.front().unwrap(), "line-4");
        assert!(tail.back().unwrap().len() <= STDERR_LINE_BYTES);
        assert!(
            tail.back()
                .unwrap()
                .is_char_boundary(tail.back().unwrap().len())
        );
        drop(tail);
    }

    #[test]
    fn dropping_io_does_not_wait_forever_for_unresponsive_child() {
        const CHILD_MARKER: &str = "MUJRIM_PROTOCOL_DROP_TEST_CHILD";
        if std::env::var_os(CHILD_MARKER).is_some() {
            std::thread::sleep(Duration::from_secs(5));
            return;
        }

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::dropping_io_does_not_wait_forever_for_unresponsive_child",
            ])
            .env(CHILD_MARKER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let kill_on_close = process_safety::KillOnCloseJob::attach(&child, None).unwrap();
        let stdin = child.stdin.take().unwrap();
        let (_tx, rx) = mpsc::channel();
        let io = EngineIo {
            child,
            _kill_on_close: kill_on_close,
            stdin,
            stdout_rx: rx,
            waiting: None,
            last_line_at: Instant::now(),
            stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
            last_complaint: None,
            read_timeout: DEFAULT_READ_TIMEOUT,
            memory_limit_bytes: None,
            memory_seen: None,
        };
        let start = Instant::now();
        drop(io);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    fn shell_engine(script: &str, seconds: u64) -> Result<EngineSession, String> {
        let arguments = ["-c".to_owned(), script.to_owned()];
        let patience = Some(Duration::from_secs(seconds));
        EngineSession::spawn_configured(
            Path::new("/bin/sh"),
            &arguments,
            ProtocolKind::Uci,
            None,
            patience,
        )
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_may_write_in_an_old_code_page() {
        let mut session = shell_engine(
            r#"while read -r line; do case "$line" in
uci) printf 'id author J\366rg\n'; echo uciok;; isready) echo readyok;; quit) exit;;
go*) printf 'B\374cher\n' >&2; printf 'info string B\374cher\n'
echo 'still here' >&2; echo 'bestmove e2e4';; esac; done"#,
            10,
        )
        .expect("an engine");
        let chess = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        for _ in 0..2 {
            let request = SearchRequest::depth_only(chess.to_owned(), 1);
            assert_eq!(session.search(&request).expect("a move").best_move, "e2e4");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_that_only_talks_is_given_up() {
        let talk = "while echo 'option name Error type string'; do sleep 0.01; done";
        let error = shell_engine(talk, 1).err().expect("it never gets ready");
        assert!(error.contains("no 'uciok'"), "{error}");
    }

    /// Programs in a container often have the number 1, which elsewhere means that the parent is
    /// gone.
    #[cfg(target_os = "linux")]
    #[test]
    fn engines_start_from_the_first_process_of_a_container() {
        const NAME: &str = "tests::engines_start_from_the_first_process_of_a_container";
        if std::process::id() == 1 {
            shell_engine("echo uciok; echo readyok; read -r line", 10).expect("an engine");
            return;
        }
        let contained = |program: &Path, arguments: &[&str]| {
            let mut command = Command::new("unshare");
            command.args(["--user", "--pid", "--fork"]).arg(program);
            command.args(arguments).output()
        };
        // Not every system lets a person make a container.
        if !contained(Path::new("true"), &[]).is_ok_and(|made| made.status.success()) {
            return;
        }
        let this = std::env::current_exe().expect("this test");
        let ran = contained(&this, &["--exact", NAME]).expect("a container");
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_comes_too_late_reports_what_the_engine_said() {
        let run = |script: &str| {
            let args = vec!["-c".to_owned(), script.to_owned()];
            EngineIo::spawn_bounded(Path::new("/bin/sh"), &args, None).expect("a shell")
        };
        // A process that another test starts just now holds the pipe open until it has begun.
        let refused = |io: &mut EngineIo, command: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match io.send(command) {
                    Err(error) => return error,
                    Ok(()) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(()) => panic!("nobody reads '{command}', but it was sent"),
                }
            }
        };
        let mut io = run("echo ready; echo 'info string ERROR not enough memory'");
        assert_eq!(io.read_line().as_deref(), Ok("ready"));
        io.child.wait().expect("it ends");
        let error = refused(&mut io, "isready");
        assert!(error.contains("not enough memory"), "{error}");

        let mut io = run("exit 3");
        io.child.wait().expect("it ends");
        let error = refused(&mut io, "uci");
        assert!(error.contains("closed stdout"), "{error}");
    }

    /// A program that starts another one, which keeps the output open.
    #[test]
    fn a_household_ends_together() {
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("cmd.exe");
            command.args(["/C", "ping -n 30 127.0.0.1"]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("sleep");
            command.arg("30");
            command
        };
        command.stdin(Stdio::null()).stdout(Stdio::piped());
        let mut household = Household::spawn(&mut command).expect("it starts");
        let output = household.child.stdout.take().expect("its output");
        let reader = std::thread::spawn(move || BufReader::new(output).lines().count());
        let began = Instant::now();
        household.end();
        reader.join().expect("the output is closed");
        assert!(began.elapsed() < Duration::from_secs(10));
        assert!(household.child.try_wait().expect("a status").is_some());
    }

    #[cfg(windows)]
    #[test]
    fn engine_io_enforces_working_set_limit() {
        let args = vec!["/C".to_string(), "ping -n 30 127.0.0.1 >NUL".to_string()];
        let mut io =
            EngineIo::spawn_bounded(Path::new("cmd.exe"), &args, None).expect("spawn test child");
        io.set_memory_limit_bytes(Some(1));

        let error = io.read_line().expect_err("one-byte limit must stop child");

        assert!(error.contains("working set exceeded limit"));
        assert!(io.child.try_wait().expect("query child").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_is_charged_only_for_the_time_it_took() {
        // Answers a tenth of a second after it is asked.
        let engine = r#"while read -r line; do case "$line" in
uci) echo uciok;; isready) echo readyok;; quit) exit;;
go*) sleep 0.1; echo "info depth 1 score cp 1 nodes 1 pv e2e4"; echo "bestmove e2e4";;
esac; done"#;
        let args = ["-c".to_owned(), engine.to_owned()];
        let mut session =
            EngineSession::spawn_with_args(Path::new("/bin/sh"), &args, ProtocolKind::Uci)
                .expect("an engine");
        let request = SearchRequest::depth_only(
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_owned(),
            1,
        );
        let started = Instant::now();
        let busy = Duration::from_secs(2);
        let slow_reader = |_: &SearchInfo| std::thread::sleep(busy);
        let info = session
            .search_interruptible_with_info(&request, || false, slow_reader)
            .expect("a move");
        assert_eq!(info.best_move, "e2e4");
        assert!(started.elapsed() >= busy);
        let charged = session.think_time();
        assert!(charged >= Duration::from_millis(90), "{charged:?}");
        assert!(charged < busy, "{charged:?}");
    }
}
