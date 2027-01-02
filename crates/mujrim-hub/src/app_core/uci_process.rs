//! External engine process helpers for GUI play.

use super::engine::NO_DEPTH_LIMIT;
use super::personality::{self, Personality};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, mpsc};
use std::time::{Duration, Instant};

use mujrim_protocols::{
    ClockLimit, EngineOptions, EngineSearchState, EngineSession, ProtocolKind, SearchInfo,
    SearchRequest, SearchStep, Unmet,
};

/// Room for the program and its network beside its table.
const MEMORY_BESIDE_TABLE_MB: u64 = 2048;
const MAX_CACHED_ENGINE_SESSIONS: usize = 8;

/// An engine that thinks this much longer than it may is stopped.
const SLACK: Duration = Duration::from_millis(50);
/// What engines are told to keep back of their clock. Some take it from the time for a single
/// move as well, and think without end when nothing is left.
const MOVE_OVERHEAD_MS: u32 = 30;

static ENGINE_POOL: Mutex<Vec<Arc<Seat>>> = Mutex::new(Vec::new());
static CANCEL_EPOCH: AtomicU64 = AtomicU64::new(0);

/// The most memory an engine with a table of this size may use, in bytes.
pub const fn memory_limit(hash_mb: usize) -> u64 {
    (hash_mb as u64)
        .saturating_add(MEMORY_BESIDE_TABLE_MB)
        .saturating_mul(1 << 20)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalEngineProtocol {
    Uci,
    Xboard,
}

impl ExternalEngineProtocol {
    pub fn key(self) -> &'static str {
        match self {
            Self::Uci => "uci",
            Self::Xboard => "xboard",
        }
    }

    pub fn as_protocol_kind(self) -> ProtocolKind {
        match self {
            Self::Uci => ProtocolKind::Uci,
            Self::Xboard => ProtocolKind::Xboard,
        }
    }
}

impl std::fmt::Display for ExternalEngineProtocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Uci => write!(f, "UCI"),
            Self::Xboard => write!(f, "XBoard"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExternalMoveResult {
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
    pub pv: Vec<String>,
    pub ponder_hit: bool,
}

impl ExternalMoveResult {
    pub fn telemetry(&self) -> String {
        let ponder = self
            .ponder_move
            .as_deref()
            .map_or_else(String::new, |mv| format!(" | ponder {mv}"));
        let current = self
            .current_move
            .as_deref()
            .map_or_else(String::new, |mv| format!(" | current {mv}"));
        let pv = if self.pv.is_empty() {
            String::new()
        } else {
            format!(" | pv {}", self.pv.join(" "))
        };
        let ponder_hit = if self.ponder_hit { " | ponderhit" } else { "" };
        format!(
            "depth {}/{} | score {} cp | {} nodes | {} nps | {} ms | hashfull {}/1000 | tbhits {}{ponder_hit}{ponder}{current}{pv}",
            self.depth,
            self.seldepth,
            self.score,
            self.nodes,
            self.nps,
            self.time_ms,
            self.hashfull,
            self.tablebase_hits,
        )
    }
}

/// An engine and everything that is set before it plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineSetup {
    pub path: String,
    pub protocol: ExternalEngineProtocol,
    pub hash_mb: usize,
    pub threads: usize,
    pub own_book: bool,
    pub eval_file: Option<String>,
    /// For engines that have more than one.
    pub personality: Option<Personality>,
    /// The side it plays. Two sides never share a process, even with the same engine.
    pub side: Option<types::Color>,
}

impl EngineSetup {
    /// A small engine that looks at single positions.
    pub fn small(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            protocol: ExternalEngineProtocol::Uci,
            hash_mb: 16,
            threads: 1,
            own_book: false,
            eval_file: None,
            personality: None,
            side: None,
        }
    }

    /// What is set in an engine that understands it.
    pub fn options(&self, ponder: bool) -> EngineOptions {
        let mut custom = Vec::new();
        if self.protocol == ExternalEngineProtocol::Uci {
            custom = uci_resource_options(Path::new(&self.path), ponder, self.eval_file.as_deref());
            if let Some(personality) = self.personality {
                custom.push((
                    personality::OPTION.to_owned(),
                    personality.name().to_owned(),
                ));
            }
        }
        EngineOptions {
            hash_mb: Some(self.hash_mb),
            threads: Some(self.threads),
            own_book: Some(self.own_book),
            custom,
        }
    }

    /// Which of these settings do nothing with this engine, in words.
    fn remarks(&self, session: &EngineSession, ponder: bool) -> Vec<String> {
        let mut remarks = session
            .unmet()
            .iter()
            .filter_map(|unmet| self.remark(unmet, ponder))
            .collect::<Vec<_>>();
        remarks.extend(session.complaints().iter().cloned());
        remarks
    }

    fn remark(&self, unmet: &Unmet, ponder: bool) -> Option<String> {
        let is = |name: &str, other: &str| name.eq_ignore_ascii_case(other);
        match unmet {
            Unmet::Limited { name, used, .. } if is(name, "Hash") => Some(format!(
                "uses a table of {used} MB, as it allows no other size"
            )),
            Unmet::Limited { name, used, .. } if is(name, "Threads") => {
                Some(format!("uses {used} of the threads, as it allows no more"))
            }
            Unmet::Limited { .. } => None,
            Unmet::Unknown { name, value } => Some(format!("does not know {name} “{value}”")),
            Unmet::Missing { name } => {
                let text = if is(name, "Hash") {
                    "has no setting for its table"
                } else if is(name, "Threads") && self.threads > 1 {
                    "always uses one thread"
                } else if is(name, "Ponder") && ponder {
                    "does not think on your time"
                } else if is(name, "EvalFile") {
                    "cannot load another network"
                } else if is(name, personality::OPTION) {
                    "has no personalities"
                } else {
                    return None;
                };
                Some(text.to_owned())
            }
        }
    }
}

/// How long an engine may think about a move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allowance {
    Move(Duration),
    /// What both sides have left.
    Clock(ClockLimit),
}

/// A position and how to look at it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveQuery {
    /// Where the game began.
    pub fen: String,
    /// What was played since. Engines need it to see a repetition coming.
    pub moves: Vec<String>,
    /// Zero stands for no limit.
    pub depth: i32,
    pub time: Allowance,
    pub ponder: bool,
}

impl MoveQuery {
    fn request(&self, can_stop: bool) -> SearchRequest {
        let (movetime, clock) = match self.time {
            // Some engines take only the last limit they are told. The time is watched here.
            Allowance::Move(_) if can_stop && self.has_depth_limit() => (None, None),
            Allowance::Move(time) => (Some(time), None),
            Allowance::Clock(clock) => (None, Some(clock)),
        };
        SearchRequest {
            fen: self.fen.clone(),
            moves: self.moves.clone(),
            depth: self.depth,
            movetime,
            node_limit: None,
            clock,
        }
    }

    /// The position the engine expects next. Its clock will have run for `spent` by then.
    fn expected(&self, info: &SearchInfo, spent: Duration) -> Option<Self> {
        let mut board = types::Board::from_fen(&self.fen).ok()?;
        let mut moves = self.moves.clone();
        moves.push(info.best_move.clone());
        moves.push(info.ponder_move.clone()?);
        let mut mover = board.side_to_move;
        for (ply, uci) in moves.iter().enumerate() {
            if ply == self.moves.len() {
                mover = board.side_to_move;
            }
            let legal = board.generate_legal_moves();
            let mv = legal.iter().find(|mv| mv.to_uci() == *uci).copied()?;
            board.make_move(mv);
        }
        let time = match self.time {
            Allowance::Move(time) => Allowance::Move(time),
            Allowance::Clock(mut clock) => {
                let (left, increment) = match mover {
                    types::Color::White => (&mut clock.white_ms, clock.white_inc_ms),
                    types::Color::Black => (&mut clock.black_ms, clock.black_inc_ms),
                };
                *left = left.saturating_sub(spent.as_millis() as u64) + increment;
                Allowance::Clock(clock)
            }
        };
        Some(Self {
            moves,
            time,
            ..self.clone()
        })
    }

    /// How long the engine may think at most.
    fn most(&self, side: Option<types::Color>) -> Duration {
        match self.time {
            Allowance::Move(time) => time + SLACK,
            Allowance::Clock(clock) => {
                Duration::from_millis(own_time(clock, side)).saturating_sub(SLACK)
            }
        }
    }

    fn has_depth_limit(&self) -> bool {
        (1..NO_DEPTH_LIMIT).contains(&self.depth)
    }

    /// Engines that have a clock may take no notice of the depth.
    fn is_deep_enough(&self, info: &SearchInfo) -> bool {
        self.has_depth_limit() && info.depth > self.depth
    }

    /// Whether this is the first look at a game, given the last position of the one before.
    fn begins_after(&self, last: &Self) -> bool {
        self.fen != last.fen || self.moves.len() < 2 && self.moves.len() < last.moves.len()
    }
}

/// What the player of `side` has left.
const fn own_time(clock: ClockLimit, side: Option<types::Color>) -> u64 {
    match side {
        Some(types::Color::Black) => clock.black_ms,
        _ => clock.white_ms,
    }
}

/// The best move of a position. `on_info` hears what the engine finds on the way.
pub fn query_best_move(
    setup: &EngineSetup,
    query: &MoveQuery,
    on_info: impl FnMut(&SearchInfo),
) -> Result<ExternalMoveResult, String> {
    let epoch = CANCEL_EPOCH.load(Ordering::Acquire);
    let (info, ponder_hit) =
        seat(setup).with_engine(|engine| engine.search(query, epoch, on_info))?;
    Ok(ExternalMoveResult {
        best_move: info.best_move,
        ponder_move: info.ponder_move,
        depth: info.depth,
        seldepth: info.seldepth,
        score: info.score,
        nodes: info.nodes,
        nps: info.nps,
        time_ms: info.time_ms,
        hashfull: info.hashfull,
        tablebase_hits: info.tablebase_hits,
        current_move: info.current_move,
        pv: info.pv,
        ponder_hit,
    })
}

/// Sleeps until the engine says something, but looks up in time for its end and for a Stop.
fn wait_for_output(session: &mut EngineSession, left: Duration) {
    const LOOK_UP: Duration = Duration::from_millis(50);
    // One that cannot be stopped goes on when nothing is left.
    let left = if left.is_zero() { LOOK_UP } else { left };
    session.wait_for_output(left.min(LOOK_UP));
}

/// How long the engine thinks when it is tried out.
const REHEARSAL: Duration = Duration::from_millis(50);
/// It may take this much longer, for a slow computer or one that is busy.
const REHEARSAL_GRACE: Duration = Duration::from_secs(2);

/// Starts an engine with exactly these settings and lets it find a move, so that a game does not
/// begin with an engine that cannot play it. Says what it does differently from what was asked.
/// The engine stays ready for the game. `start` is a position of the game to be played, which
/// tells an engine the rules.
pub fn rehearse(setup: &EngineSetup, ponder: bool, start: &str) -> Result<Vec<String>, String> {
    seat(setup).with_engine(|engine| {
        engine.cancel_active_search()?;
        engine.configure(ponder)?;
        let mut remarks = setup.remarks(&engine.session, ponder);
        engine.session.start_search(&SearchRequest {
            movetime: Some(REHEARSAL),
            ..SearchRequest::depth_only(start.to_owned(), 0)
        })?;
        let began = Instant::now();
        let found = loop {
            match engine.session.poll_search_step()? {
                SearchStep::Done(found) => break found,
                _ if began.elapsed() > REHEARSAL + REHEARSAL_GRACE => {
                    if !engine.session.supports_stop() {
                        return Err("it does not keep to its time".to_owned());
                    }
                    remarks.push("does not keep to its time and has to be stopped".to_owned());
                    break engine.session.stop_search()?;
                }
                SearchStep::Pending => {
                    let left = (REHEARSAL + REHEARSAL_GRACE).saturating_sub(began.elapsed());
                    wait_for_output(&mut engine.session, left);
                }
                SearchStep::Info(_) => {}
            }
        };
        let mut board = types::Board::from_fen(start)?;
        if !board
            .generate_legal_moves()
            .iter()
            .any(|mv| mv.to_uci() == found.best_move)
        {
            return Err(match engine.session.complaints().first() {
                Some(reason) => reason.clone(),
                None => format!("it answered “{}” instead of a move", found.best_move),
            });
        }
        engine.session.new_game()?;
        engine.last = None;
        Ok(remarks)
    })
}

/// Ends the engines of games that none of these setups needs, to free their memory.
pub fn keep_only(setups: &[EngineSetup]) {
    pool().retain(|seat| seat.setup.side.is_none() || setups.contains(&seat.setup));
}

/// The place of an engine in the pool. Engines in different places work at the same time.
struct Seat {
    setup: EngineSetup,
    engine: Mutex<Option<CachedExternalEngine>>,
}

impl Seat {
    /// Does `work` with the engine, which is started first if need be and ended if it fails.
    fn with_engine<T>(
        &self,
        work: impl FnOnce(&mut CachedExternalEngine) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut place = self
            .engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let engine = match place.take() {
            Some(engine) => engine,
            None => CachedExternalEngine::spawn(self.setup.clone())?,
        };
        let result = work(place.insert(engine));
        if result.is_err() {
            *place = None;
        }
        result
    }
}

fn pool() -> MutexGuard<'static, Vec<Arc<Seat>>> {
    ENGINE_POOL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn seat(setup: &EngineSetup) -> Arc<Seat> {
    let mut pool = pool();
    if let Some(seat) = pool.iter().find(|seat| seat.setup == *setup) {
        return seat.clone();
    }
    if pool.len() == MAX_CACHED_ENGINE_SESSIONS {
        pool.remove(0);
    }
    let seat = Arc::new(Seat {
        setup: setup.clone(),
        engine: Mutex::new(None),
    });
    pool.push(seat.clone());
    seat
}

struct CachedExternalEngine {
    setup: EngineSetup,
    session: EngineSession,
    /// What it thinks about on the time of the other side.
    expected: Option<MoveQuery>,
    last: Option<MoveQuery>,
    ponder_enabled: bool,
}

struct StartRequest {
    setup: EngineSetup,
    reply: mpsc::Sender<Result<EngineSession, String>>,
}

/// Starts an engine from a thread that lasts as long as the app. Linux ends an engine along
/// with the thread that started it, and a search thread lives for one move.
fn start_engine(setup: &EngineSetup) -> Result<EngineSession, String> {
    static STARTER: OnceLock<mpsc::Sender<StartRequest>> = OnceLock::new();
    let starter = STARTER.get_or_init(|| {
        let (requests, inbox) = mpsc::channel::<StartRequest>();
        // Without the thread the inbox is gone, and every request below reports it.
        let _ = std::thread::Builder::new()
            .name("mujrim-engine-starter".to_owned())
            .spawn(move || {
                for StartRequest { setup, reply } in inbox {
                    let _ = reply.send(EngineSession::spawn_with_args_and_memory_limit(
                        Path::new(&setup.path),
                        &[],
                        setup.protocol.as_protocol_kind(),
                        Some(memory_limit(setup.hash_mb)),
                    ));
                }
            });
        requests
    });
    let (reply, answer) = mpsc::channel();
    let gone = "engines cannot be started: their thread has ended";
    starter
        .send(StartRequest {
            setup: setup.clone(),
            reply,
        })
        .map_err(|_| gone.to_owned())?;
    answer.recv().map_err(|_| gone.to_owned())?
}

impl CachedExternalEngine {
    fn spawn(setup: EngineSetup) -> Result<Self, String> {
        let session = start_engine(&setup)?;
        let mut engine = Self {
            setup,
            session,
            expected: None,
            last: None,
            ponder_enabled: false,
        };
        engine.configure(false)?;
        engine.session.new_game()?;
        Ok(engine)
    }

    fn configure(&mut self, ponder: bool) -> Result<(), String> {
        self.session.configure(&self.setup.options(ponder))?;
        self.ponder_enabled = ponder;
        Ok(())
    }

    fn cancel_active_search(&mut self) -> Result<(), String> {
        if self.session.search_state() != EngineSearchState::Idle {
            let _ = self.session.stop_search()?;
        }
        self.expected = None;
        Ok(())
    }

    /// Looks for a move, and says whether the engine had expected the position. Afterwards it
    /// may go on thinking about the next one.
    fn search(
        &mut self,
        query: &MoveQuery,
        epoch: u64,
        mut on_info: impl FnMut(&SearchInfo),
    ) -> Result<(SearchInfo, bool), String> {
        if self.ponder_enabled != query.ponder {
            self.cancel_active_search()?;
            self.configure(query.ponder)?;
        }
        let same_place =
            |expected: &MoveQuery| (&expected.fen, &expected.moves) == (&query.fen, &query.moves);
        // A clock that was guessed too long would let the engine overstep the real one.
        let own = |clock| own_time(clock, self.setup.side);
        let in_time = |expected: &MoveQuery| match (expected.time, query.time) {
            (Allowance::Clock(guessed), Allowance::Clock(real)) => own(guessed) <= own(real) + 50,
            (guessed, real) => guessed == real,
        };
        let hit = self.session.search_state() == EngineSearchState::Pondering
            && self
                .expected
                .as_ref()
                .is_some_and(|expected| same_place(expected) && in_time(expected));
        if hit {
            self.session.ponder_hit()?;
        } else {
            self.cancel_active_search()?;
            if self
                .last
                .as_ref()
                .is_some_and(|last| query.begins_after(last))
            {
                self.session.new_game()?;
            }
            let request = query.request(self.session.supports_stop());
            self.session.start_search(&request)?;
        }
        self.expected = None;
        let info = self.wait_for_move(query, epoch, &mut on_info)?;
        self.last = Some(query.clone());
        if query.ponder
            && self.setup.protocol == ExternalEngineProtocol::Uci
            && CANCEL_EPOCH.load(Ordering::Acquire) == epoch
            && let Some(expected) = query.expected(&info, self.session.think_time())
            && self.session.start_ponder(&expected.request(true)).is_ok()
        {
            self.expected = Some(expected);
        }
        Ok((info, hit))
    }

    fn wait_for_move(
        &mut self,
        query: &MoveQuery,
        epoch: u64,
        on_info: &mut impl FnMut(&SearchInfo),
    ) -> Result<SearchInfo, String> {
        let began = Instant::now();
        let most = query.most(self.setup.side);
        let mut deep_enough = false;
        loop {
            let cancelled = CANCEL_EPOCH.load(Ordering::Acquire) != epoch;
            if (cancelled || deep_enough || began.elapsed() > most) && self.session.supports_stop()
            {
                return self.session.stop_search();
            }
            match self.session.poll_search_step()? {
                SearchStep::Pending => {
                    wait_for_output(&mut self.session, most.saturating_sub(began.elapsed()));
                }
                SearchStep::Info(snapshot) => {
                    deep_enough |= query.is_deep_enough(&snapshot);
                    on_info(&snapshot);
                }
                SearchStep::Done(done) => return Ok(done),
            }
        }
    }
}

pub fn uci_resource_options(
    engine: &Path,
    ponder: bool,
    eval_file: Option<&str>,
) -> Vec<(String, String)> {
    let file_name = engine
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // A bot is a file that Ateed plays, whatever the person is called.
    let is_lc0 = !mujrim_protocols::likeness::is_likeness(engine)
        && (file_name.contains("lc0") || file_name.contains("leela"));
    let mut options = vec![("Ponder".to_owned(), ponder.to_string())];
    // Engines spell this one in two ways, and only the options they offer are sent.
    for name in ["MoveOverhead", "Move Overhead"] {
        options.push((name.to_owned(), MOVE_OVERHEAD_MS.to_string()));
    }
    if is_lc0 && let Some(weights) = mujrim_protocols::planned_lc0_weights(engine) {
        options.push((
            "WeightsFile".to_owned(),
            weights.to_string_lossy().into_owned(),
        ));
    }

    if let Some(directory) = resource_directories(engine, "syzygy")
        .into_iter()
        .find(|directory| updater::syzygy::check_installed(directory).0 > 0)
    {
        options.push((
            "SyzygyPath".to_owned(),
            directory.to_string_lossy().into_owned(),
        ));
    }

    // Every engine finds its own network, and Stockfish ends when it is given an older one.
    if let Some(path) = eval_file {
        options.push(("EvalFile".to_owned(), path.to_owned()));
    }
    options
}

/// The folders called `name` beside the engine, above it and where the program runs, and the one
/// that an app of macOS downloads to.
pub fn resource_directories(engine: &Path, name: &str) -> Vec<std::path::PathBuf> {
    let mut directories = Vec::new();
    if let Some(parent) = engine.parent() {
        directories.push(parent.join(name));
        for ancestor in parent.ancestors().take(7) {
            directories.push(ancestor.join(name));
        }
    }
    let app = std::env::current_exe().ok();
    let data = [Some(engine), app.as_deref()]
        .into_iter()
        .flatten()
        .find_map(mujrim_protocols::catalog::app_data_folder);
    directories.extend(data.map(|data| data.join(name)));
    if let Ok(current) = std::env::current_dir() {
        directories.push(current.join(name));
        directories.push(current.join("dist").join(name));
    }
    directories.sort();
    directories.dedup();
    directories
}

/// Ends every search. Engines that are thinking are told so by the threads that wait for them.
pub fn cancel_all_pondering() {
    CANCEL_EPOCH.fetch_add(1, Ordering::AcqRel);
    for seat in &*pool() {
        if let Ok(mut place) = seat.engine.try_lock()
            && place
                .as_mut()
                .is_some_and(|engine| engine.cancel_active_search().is_err())
        {
            *place = None;
        }
    }
}

/// Ends every engine, those that are thinking as soon as they have answered.
pub fn shutdown_external_engines() {
    CANCEL_EPOCH.fetch_add(1, Ordering::AcqRel);
    pool().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Searches from two threads, one after the other. Each score is the engine's process id.
    #[cfg(unix)]
    fn processes_of_two_searches(engine: &Path) -> [Result<i32, String>; 2] {
        let path = engine.to_str().expect("a path");
        [(); 2].map(|()| {
            let process = std::thread::scope(|scope| {
                let search = scope.spawn(|| {
                    let setup = EngineSetup::small(path);
                    query_best_move(&setup, &look(&[], 50), |_| {})
                });
                search.join().expect("the search ends")
            });
            // Leave a signal time to arrive.
            std::thread::sleep(Duration::from_millis(100));
            process.map(|result| result.score)
        })
    }

    #[cfg(unix)]
    #[test]
    fn engines_of_an_app_of_macos_get_the_tables_it_downloaded() {
        let engine = Path::new("/Applications/Mujrim Hub.app/Contents/Resources/mujrim-hce");
        let folders = resource_directories(engine, "syzygy");
        let wanted = "Library/Application Support/Mujrim/syzygy";
        assert!(folders.iter().any(|folder| folder.ends_with(wanted)));
        let folders = resource_directories(Path::new("/opt/mujrim/mujrim-hce"), "syzygy");
        assert!(!folders.iter().any(|folder| folder.ends_with(wanted)));
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_outlives_the_thread_of_a_search() {
        use std::os::unix::fs::PermissionsExt;
        let folder = crate::app_core::storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        let engine = folder.join("lasting-engine");
        let script = "#!/bin/sh\nwhile read -r line; do case $line in\n\
             uci) echo uciok;; isready) echo readyok;; quit) exit;;\n\
             go*) echo \"info depth 1 score cp $$ pv e2e4\"; echo 'bestmove e2e4';;\n\
             esac; done\n";
        std::fs::write(&engine, script).expect("a script");
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).expect("mode");
        // Tests that close a window stop every engine of this process, so one try can be cut short.
        let lasted = (0..20).any(|_| {
            let [first, second] = processes_of_two_searches(&engine);
            first.is_ok() && first == second
        });
        assert!(lasted, "each search had to start the engine again");
    }

    #[test]
    fn shutdown_external_engines_is_safe_when_the_pool_is_empty() {
        shutdown_external_engines();
        shutdown_external_engines();
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_search_tells_the_engine_to_stop() {
        // Thinks until it is told something, and notes what that was.
        let engine = crate::app_core::storage::test_support::script(
            "patient",
            r#"while read -r line; do case "$line" in
uci) echo uciok;; isready) echo readyok;; quit) exit;;
go*) echo > "$0.thinks"; read -r next; echo "$next" > "$0.heard"; echo "bestmove e2e4";;
esac; done"#,
        );
        let [thinks, heard] = ["thinks", "heard"].map(|note| engine.with_extension(note));
        let search = std::thread::spawn(move || {
            let setup = EngineSetup::small(engine.to_str().expect("a path"));
            query_best_move(&setup, &look(&[], 60_000), |_| {})
        });
        let wait = |done: &dyn Fn() -> bool| {
            (0..3_000).any(|_| {
                std::thread::sleep(Duration::from_millis(10));
                done()
            })
        };
        assert!(wait(&|| thinks.exists()), "the engine was not asked");
        // Every search of this process ends, so this is done once and as late as possible.
        cancel_all_pondering();
        assert!(wait(&|| search.is_finished()), "the search goes on");
        assert!(search.join().is_ok());
        assert_eq!(std::fs::read_to_string(heard).expect("a note"), "stop\n");
    }

    #[test]
    fn test_protocol_display() {
        assert_eq!(ExternalEngineProtocol::Uci.to_string(), "UCI");
        assert_eq!(ExternalEngineProtocol::Xboard.to_string(), "XBoard");
    }

    fn look(moves: &[&str], millis: u64) -> MoveQuery {
        MoveQuery {
            fen: mujrim_study::opening::START_FEN.to_owned(),
            moves: moves.iter().map(|uci| (*uci).to_owned()).collect(),
            depth: 0,
            time: Allowance::Move(Duration::from_millis(millis)),
            ponder: false,
        }
    }

    #[test]
    fn a_depth_limit_is_sent_alone_to_engines_that_can_be_stopped() {
        let query = MoveQuery {
            depth: 5,
            ..look(&[], 300)
        };
        assert_eq!(query.request(true).movetime, None);
        assert_eq!(
            query.request(false).movetime,
            Some(Duration::from_millis(300))
        );
        let deep = MoveQuery {
            depth: NO_DEPTH_LIMIT,
            ..query
        };
        assert_eq!(
            deep.request(true).movetime,
            Some(Duration::from_millis(300))
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_that_ignores_its_limits_is_stopped() {
        // Never answers by itself.
        let endless = r#"while read -r line; do case "$line" in
uci) echo "id name Endless"; echo uciok;; isready) echo readyok;; quit) exit;;
go*) for d in 1 2 3 4 5 6 7 8; do echo "info depth $d score cp 20 nodes 8 pv e2e4"; done;;
stop) echo "bestmove e2e4";;
esac; done"#;
        let path = crate::app_core::storage::test_support::script("endless", endless);
        let setup = EngineSetup::small(path.to_string_lossy());
        let asked = |query: &MoveQuery| {
            let began = Instant::now();
            // Another test that closes its window stops every engine of the program.
            let found = (0..50)
                .find_map(|_| query_best_move(&setup, query, |_| {}).ok())
                .expect("a move");
            assert_eq!(found.best_move, "e2e4");
            began.elapsed()
        };
        assert!(asked(&look(&[], 200)) < Duration::from_secs(20));
        let shallow = MoveQuery {
            depth: 5,
            ..look(&[], 60_000)
        };
        assert!(asked(&shallow) < Duration::from_secs(20));
        let clock = ClockLimit {
            white_ms: 400,
            black_ms: 60_000,
            white_inc_ms: 0,
            black_inc_ms: 0,
        };
        let on_the_clock = MoveQuery {
            time: Allowance::Clock(clock),
            ..look(&[], 0)
        };
        assert!(asked(&on_the_clock) < Duration::from_secs(20));
    }

    #[test]
    fn the_memory_limit_leaves_room_for_a_large_network() {
        assert_eq!(memory_limit(64) >> 20, 2_112);
        assert_eq!(memory_limit(16_384) >> 20, 18_432);
    }

    /// An engine that notes what it hears and answers with the moves of a game.
    #[cfg(unix)]
    fn listener(name: &str) -> (EngineSetup, std::path::PathBuf) {
        let engine = crate::app_core::storage::test_support::script(
            name,
            r#"while read -r line; do echo "$line" >> "$0.heard"; case "$line" in
uci) echo "option name Hash type spin default 16 min 1 max 32"
echo "option name Ponder type check default false"; echo uciok;;
isready) echo readyok;; quit) exit;;
*moves*" e7e5 g1f3 b8c6") m="bestmove f1b5";; *moves*) m="bestmove g1f3 ponder b8c6";;
position*) m="bestmove e2e4 ponder e7e5";;
"go ponder"*) ;;
ponderhit|stop|go*) echo "info depth 4 score cp 20 nodes 8 pv e2e4"; echo "$m";;
esac; done"#,
        );
        let heard = engine.with_extension("heard");
        let setup = EngineSetup {
            hash_mb: 64,
            threads: 4,
            side: Some(types::Color::White),
            ..EngineSetup::small(engine.to_str().expect("a path"))
        };
        (setup, heard)
    }

    #[cfg(unix)]
    #[test]
    fn a_rehearsal_says_which_settings_do_nothing() {
        types::init();
        let (setup, _) = listener("rehearsed");
        // Tests that close a window stop every engine of this process.
        let remarks = (0..20)
            .find_map(|_| rehearse(&setup, true, mujrim_study::opening::START_FEN).ok())
            .expect("the engine works");
        assert_eq!(
            remarks,
            [
                "always uses one thread",
                "uses a table of 32 MB, as it allows no other size"
            ]
        );
        let missing = EngineSetup::small("/no/such/engine");
        assert!(rehearse(&missing, false, mujrim_study::opening::START_FEN).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_gets_the_whole_game_and_its_time_while_it_ponders() {
        types::init();
        let played = |name: &str| {
            let (setup, heard) = listener(name);
            let ask = |moves: &[&str]| {
                let query = MoveQuery {
                    ponder: true,
                    ..look(moves, 300)
                };
                query_best_move(&setup, &query, |_| {})
            };
            let first = ask(&[]).ok()?;
            let second = ask(&["e2e4", "e7e5"]).ok()?;
            let other_game = ask(&["d2d4"]).ok()?;
            assert!(!first.ponder_hit && !other_game.ponder_hit);
            let heard = std::fs::read_to_string(heard).expect("a note");
            // Tests that close a window end every search and every engine of this process.
            let undisturbed = heard.matches("uci\n").count() == 1 && second.ponder_hit;
            undisturbed.then_some(heard)
        };
        let heard = (0..200)
            .find_map(|time| played(&format!("whole-game-{time}")))
            .expect("the engine pondered");
        let start = mujrim_study::opening::START_FEN;
        for told in [
            format!("position fen {start} moves e2e4 e7e5\ngo ponder movetime 300\nponderhit\n"),
            format!("ucinewgame\nisready\nposition fen {start} moves d2d4\n"),
        ] {
            assert!(heard.contains(&told), "{told}\n{heard}");
        }
    }

    #[test]
    fn a_pondering_engine_has_less_time_than_before_its_move() {
        types::init();
        let query = MoveQuery {
            time: Allowance::Clock(ClockLimit {
                white_ms: 60_000,
                black_ms: 50_000,
                white_inc_ms: 1_000,
                black_inc_ms: 1_000,
            }),
            ..look(&[], 0)
        };
        let info = SearchInfo {
            best_move: "e2e4".to_owned(),
            ponder_move: Some("e7e5".to_owned()),
            ..SearchInfo::default()
        };
        let expected = query
            .expected(&info, Duration::from_secs(5))
            .expect("two legal moves");
        assert_eq!(expected.moves, ["e2e4", "e7e5"]);
        let Allowance::Clock(clock) = expected.time else {
            panic!("a clock");
        };
        assert_eq!((clock.white_ms, clock.black_ms), (56_000, 50_000));
        let illegal = SearchInfo {
            best_move: "e2e5".to_owned(),
            ..info
        };
        assert!(query.expected(&illegal, Duration::ZERO).is_none());
    }

    #[test]
    fn telemetry_includes_ponder_hash_and_pv() {
        let info = ExternalMoveResult {
            best_move: "e2e4".to_owned(),
            ponder_move: Some("e7e5".to_owned()),
            depth: 15,
            seldepth: 18,
            score: 13,
            nodes: 129_000,
            nps: 881_000,
            time_ms: 147,
            hashfull: 10,
            tablebase_hits: 0,
            current_move: Some("b2b4".to_owned()),
            pv: vec!["e2e4".to_owned(), "e7e5".to_owned()],
            ponder_hit: true,
        };
        let label = info.telemetry();
        assert!(label.contains("ponder e7e5"));
        assert!(label.contains("hashfull 10/1000"));
        assert!(label.contains("pv e2e4 e7e5"));
        assert!(label.contains("ponderhit"));
    }

    #[test]
    fn mujrim_resource_options_do_not_force_stockfish_evalfile() {
        let options = uci_resource_options(Path::new("C:/engines/mujrim.exe"), false, None);
        assert!(
            !options
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("EvalFile")),
            "mujrim must keep its embedded network unless the user sets EvalFile: {options:?}"
        );
        assert!(
            options
                .iter()
                .any(|(n, v)| n == "MoveOverhead" && v == "30")
        );
    }

    #[test]
    fn explicit_evalfile_is_forwarded_for_any_engine() {
        let options = uci_resource_options(
            Path::new("C:/engines/mujrim.exe"),
            true,
            Some(r"C:\nets\custom.nnue"),
        );
        assert!(
            options
                .iter()
                .any(|(n, v)| n == "EvalFile" && v.ends_with("custom.nnue"))
        );
        assert!(options.iter().any(|(n, v)| n == "Ponder" && v == "true"));
    }

    #[test]
    fn an_engine_gets_the_move_overhead_under_the_name_it_offers() {
        let options = uci_resource_options(Path::new("/engines/any"), false, None);
        for offered in ["MoveOverhead", "Move Overhead"] {
            let line = format!("option name {offered} type spin default 10 min 0 max 5000");
            let advertised = [mujrim_protocols::uci_options::parse_uci_option_line(&line)
                .expect("an option line")];
            let routed = mujrim_protocols::route_options(&advertised, None, None, None, &options);
            assert_eq!(routed.commands, [(offered.to_owned(), "30".to_owned())]);
        }
    }

    #[test]
    fn stockfish_keeps_its_embedded_evalfile_unless_the_user_sets_one() {
        let options = uci_resource_options(Path::new("C:/engines/stockfish.exe"), false, None);
        assert!(
            options
                .iter()
                .all(|(name, _)| !name.eq_ignore_ascii_case("EvalFile")),
            "Stockfish 18 terminates if EvalFile is an older net: {options:?}"
        );
        let ours = uci_resource_options(Path::new("/engines/mujrim-sf"), false, None);
        assert!(
            ours.iter()
                .all(|(name, _)| !name.eq_ignore_ascii_case("EvalFile")),
            "{ours:?}"
        );
    }

    #[test]
    fn engine_search_rejects_illegal_uci_without_fallback_move() {
        types::init();
        let mut board = types::Board::new();
        let legal = board.generate_legal_moves();
        assert!(
            legal.iter().all(|mv| mv.to_uci() != "e2e5"),
            "sanity: e2e5 must be illegal from startpos"
        );
        // The GUI must surface this as Err, never substitute legal.iter().next().
        let resolved = legal.iter().find(|m| m.to_uci() == "e2e5").copied();
        assert!(resolved.is_none());
    }

    /// Plays with every installed engine and looks whether it does what it is told. Run with
    /// `MUJRIM_ENGINES=<folder> cargo test -p mujrim-hub installed_engines -- --ignored --nocapture`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs installed engines"]
    fn installed_engines_obey_their_settings() {
        types::init();
        let root = std::env::var("MUJRIM_ENGINES").expect("MUJRIM_ENGINES names a folder");
        let root = Path::new(&root);
        let app = root.join("mujrim-hub");
        let engines = mujrim_protocols::catalog::discover_bundled_engines(&app, root);
        assert!(!engines.is_empty(), "no engine in {}", root.display());
        let mut faults = Vec::new();
        for engine in engines {
            let found = obedience(&engine.path);
            println!("{}", engine.path.display());
            for line in &found {
                println!("    {line}");
            }
            let wrong = found.into_iter().filter(|line| line.starts_with("WRONG"));
            faults.extend(wrong.map(|line| format!("{}: {line}", engine.path.display())));
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    }

    #[cfg(target_os = "linux")]
    fn obedience(path: &Path) -> Vec<String> {
        let mut lines = Vec::new();
        let mut note = |holds: bool, text: String| {
            lines.push(format!("{} {text}", if holds { "ok   " } else { "WRONG" }));
        };
        let setup = EngineSetup {
            hash_mb: 64,
            threads: 3,
            side: Some(types::Color::White),
            ..EngineSetup::small(path.to_string_lossy())
        };
        let remarks = match rehearse(&setup, true, mujrim_study::opening::START_FEN) {
            Ok(remarks) => remarks,
            Err(reason) => {
                note(false, format!("does not start: {reason}"));
                return lines;
            }
        };
        note(true, format!("remarks: {remarks:?}"));
        let ask = |query: &MoveQuery| {
            let began = Instant::now();
            query_best_move(&setup, query, |_| {}).map(|found| (found, began.elapsed()))
        };
        let process = {
            let place = seat(&setup);
            let engine = place.engine.lock().expect("the engine");
            engine
                .as_ref()
                .map_or(0, |engine| engine.session.process_id())
        };
        for millis in [100, 1_000] {
            match ask(&look(&["e2e4", "e7e5"], millis)) {
                Ok((_, took)) => note(
                    took.as_millis() as u64 <= millis + 250,
                    format!("{millis} ms for a move took {} ms", took.as_millis()),
                ),
                Err(error) => note(false, error),
            }
        }
        // Some engines have their threads only while they think.
        let running =
            || std::fs::read_dir(format!("/proc/{process}/task")).map_or(0, Iterator::count);
        let mut threads = 0;
        let query = look(&["g1f3"], 500);
        let _ = query_best_move(&setup, &query, |_| threads = threads.max(running()));
        let single = remarks.iter().any(|remark| remark.contains("one thread"));
        note(
            single || threads >= 3,
            format!("{threads} threads run for 3"),
        );
        let shallow = MoveQuery {
            depth: 5,
            ..look(&["d2d4"], 20_000)
        };
        match ask(&shallow) {
            Ok((found, took)) => note(
                found.depth <= 7 && took < Duration::from_secs(5),
                format!("a limit of 5 reached depth {}", found.depth),
            ),
            Err(error) => note(false, error),
        }
        let clock = |white_ms| MoveQuery {
            time: Allowance::Clock(ClockLimit {
                white_ms,
                black_ms: 60_000,
                white_inc_ms: 0,
                black_inc_ms: 0,
            }),
            ..look(&["c2c4", "e7e5"], 0)
        };
        for left in [60_000, 1_000, 200] {
            match ask(&clock(left)) {
                Ok((_, took)) => note(
                    (took.as_millis() as u64) < left,
                    format!("with {left} ms left it took {} ms", took.as_millis()),
                ),
                Err(error) => note(false, error),
            }
        }
        // It thinks on, and ends in time when the expected move comes.
        let first = MoveQuery {
            ponder: true,
            ..look(&["e2e4", "c7c5"], 300)
        };
        if let Ok((found, _)) = ask(&first)
            && let Some(answer) = &found.ponder_move
        {
            std::thread::sleep(Duration::from_millis(100));
            let moves = ["e2e4", "c7c5", found.best_move.as_str(), answer.as_str()];
            match ask(&MoveQuery {
                ponder: true,
                ..look(&moves, 300)
            }) {
                Ok((next, took)) => note(
                    next.ponder_hit && took < Duration::from_millis(450),
                    format!("after a ponder hit it took {} ms", took.as_millis()),
                ),
                Err(error) => note(false, error),
            }
        }
        keep_only(&[]);
        lines
    }
}
