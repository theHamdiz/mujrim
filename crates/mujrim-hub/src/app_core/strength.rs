//! Matches that measure one engine against another, and the way a trained network gets from its
//! checkpoint into the installed engine.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use mujrim_benchmarker::strength::{EngineSpec, GameProgressEvent, run_match};
use mujrim_study::rating::{EventElo, event_elo};
use serde::{Deserialize, Serialize};

use super::engine_check::{self, EngineHealth};
use super::storage;
use super::tournament_setup::{TimeControlPreset, TournamentSetup};
use super::training::{Checkpoint, NETWORK, Workshop};
use super::{logic, uci_process};

/// The installed engine that plays with the networks trained here.
pub const ATEED_ENGINE: &str = "mujrim-ateed";

/// An engine as one side of a test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contender {
    pub name: String,
    pub path: PathBuf,
    /// The checkpoint whose network it plays with, if it is not installed.
    pub network: Option<PathBuf>,
}

impl std::fmt::Display for Contender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestPlan {
    pub candidate: Contender,
    pub reference: Contender,
    /// Two games each, with the colours swapped.
    pub pairs: u32,
    pub boards: u32,
    pub time: TimeControlPreset,
}

/// Points of the candidate so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub wins: usize,
    pub draws: usize,
    pub losses: usize,
}

impl Tally {
    pub const fn games(self) -> usize {
        self.wins + self.draws + self.losses
    }

    pub fn elo(self) -> EventElo {
        event_elo(self.wins, self.draws, self.losses)
    }

    /// The candidate is stronger, even if luck was against the reference.
    pub fn is_certain_gain(self) -> bool {
        match self.elo() {
            EventElo::Difference { elo, margin } => elo > margin,
            EventElo::OneSided { won } => won,
            EventElo::TooFewGames => false,
        }
    }

    pub fn text(self) -> String {
        format!("+{} ={} −{}", self.wins, self.draws, self.losses)
    }

    fn add(&mut self, score: f64) {
        if score > 0.75 {
            self.wins += 1;
        } else if score < 0.25 {
            self.losses += 1;
        } else {
            self.draws += 1;
        }
    }
}

/// A finished or stopped test, as it is kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRecord {
    /// Seconds since 1970.
    pub started: i64,
    pub candidate: String,
    pub reference: String,
    pub time_control: String,
    pub planned: usize,
    pub tally: Tally,
    #[serde(default)]
    pub error: Option<String>,
    /// The network that was tested, to offer it for use.
    #[serde(default)]
    pub network: Option<PathBuf>,
}

impl TestRecord {
    pub fn is_complete(&self) -> bool {
        self.tally.games() >= self.planned
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Records {
    #[serde(default)]
    tests: Vec<TestRecord>,
}

fn records_path() -> PathBuf {
    storage::data_dir().join("strength-tests.toml")
}

/// All tests so far, the newest first.
pub fn load_records() -> Vec<TestRecord> {
    let text = fs::read_to_string(records_path()).unwrap_or_default();
    toml::from_str::<Records>(&text).unwrap_or_default().tests
}

pub fn save_records(tests: &[TestRecord]) -> Result<(), String> {
    let records = Records {
        tests: tests.to_vec(),
    };
    let path = records_path();
    let save = || -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let text = toml::to_string(&records).map_err(std::io::Error::other)?;
        let new = path.with_extension("new");
        fs::write(&new, text)?;
        fs::rename(&new, &path)
    };
    save().map_err(|error| format!("The results could not be saved: {error}"))
}

/// Plays the test. `on_game` hears the score after each game.
pub fn run(
    plan: &TestPlan,
    stop: Arc<AtomicBool>,
    on_game: impl Fn(Tally) + Send + Sync + 'static,
) -> (Tally, Option<String>) {
    let spec = |side: &Contender| -> Result<EngineSpec, String> {
        let (path, args) = logic::resolve_tournament_engine_launch(&side.path)?;
        Ok(EngineSpec {
            name: side.name.clone(),
            args,
            uci_options: uci_process::uci_resource_options(&path, false, None),
            path,
        })
    };
    let (candidate, reference) = match (spec(&plan.candidate), spec(&plan.reference)) {
        (Ok(candidate), Ok(reference)) => (candidate, reference),
        (Err(error), _) | (_, Err(error)) => return (Tally::default(), Some(error)),
    };
    let tally = Arc::new(Mutex::new((Tally::default(), HashMap::new())));
    let name = candidate.name.clone();
    let shared = tally.clone();
    let mut config = TournamentSetup {
        time_control: plan.time,
        ..TournamentSetup::default()
    }
    .to_match_config();
    let engine_mb = config.max_engine_memory_mb;
    config.pairs = plan.pairs.max(1) as usize;
    config.concurrency = plan.boards.max(1) as usize;
    config.max_match_memory_mb = 2 * engine_mb * config.concurrency;
    config.stop_flag = Some(stop);
    config.game_progress = Some(Arc::new(move |event| {
        let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
        match event {
            GameProgressEvent::Started {
                game_key, white, ..
            } => {
                guard.1.insert(game_key, white == name);
            }
            GameProgressEvent::Finished {
                game_key,
                white_score,
                termination,
                ..
            } => {
                let Some(white) = guard.1.remove(&game_key) else {
                    return;
                };
                if termination.is_scored() {
                    guard.0.add(if white {
                        white_score
                    } else {
                        1.0 - white_score
                    });
                    on_game(guard.0);
                }
            }
            GameProgressEvent::Ply { .. } | GameProgressEvent::Thinking { .. } => {}
        }
    }));
    let summary = run_match(candidate, reference, None, config);
    let tally = tally.lock().unwrap_or_else(PoisonError::into_inner).0;
    (tally, summary.error)
}

/// Puts a copy of `engine` beside a network of its own, so that it can play against the
/// installed one. Returns the copy.
pub fn engine_with_network(
    engine: &Path,
    network: &Path,
    folder: &Path,
) -> Result<PathBuf, String> {
    let named = |error: std::io::Error| format!("The test engine could not be made: {error}");
    let name = engine
        .file_name()
        .ok_or("The engine has no file name.")?
        .to_owned();
    let networks = folder.join("nnue");
    fs::create_dir_all(&networks).map_err(named)?;
    // The trainer deletes old checkpoints, so the network is kept here as well.
    share(network, &networks.join(NETWORK)).map_err(named)?;
    share(engine, &folder.join(&name)).map_err(named)?;
    for level in ["avx2", "avx512"] {
        let mut variant = engine.as_os_str().to_owned();
        variant.push(format!(".{level}"));
        let variant = PathBuf::from(variant);
        if let (true, Some(name)) = (variant.is_file(), variant.file_name()) {
            share(&variant, &folder.join(name)).map_err(named)?;
        }
    }
    Ok(folder.join(name))
}

/// The side that plays with the network of a checkpoint, in a copy of the installed `engine`.
pub fn from_checkpoint(
    engine: &Path,
    workshop: &Workshop,
    run: &str,
    saved: &Checkpoint,
) -> Result<Contender, String> {
    let folder = workshop
        .tests_folder()
        .join(format!("{run}-{:06}", saved.superbatch));
    Ok(Contender {
        name: format!("Ateed · {run} · superbatch {}", saved.superbatch),
        path: engine_with_network(engine, &saved.network(), &folder)?,
        network: Some(folder.join("nnue").join(NETWORK)),
    })
}

/// Both names lead to the same file where the disk allows it. Otherwise it is copied.
fn share(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::remove_file(to) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let from = from.canonicalize()?;
    fs::hard_link(&from, to).or_else(|_| fs::copy(&from, to).map(|_| ()))
}

fn installed_network(engine: &Path) -> PathBuf {
    // Where the engine looks first. An app of macOS is replaced as a whole by an update, so what
    // is made for the engines inside it lies with its downloads.
    mujrim_protocols::catalog::app_data_folder(engine)
        .map_or_else(|| engine.with_file_name("nnue"), |data| data.join("nnue"))
        .join(NETWORK)
}

fn earlier_network(engine: &Path) -> PathBuf {
    installed_network(engine).with_extension("nnue.earlier")
}

/// Keeps what the engine played with before. An empty file stands for the network in the engine
/// itself, which has no file.
fn remember(engine: &Path, before: Option<&Path>) -> std::io::Result<()> {
    let earlier = earlier_network(engine);
    match before {
        Some(network) => fs::rename(network, earlier),
        None => fs::write(earlier, []),
    }
}

/// Whether [`go_back`] has a network to return to.
pub fn has_earlier_network(engine: &Path) -> bool {
    earlier_network(engine).is_file()
}

/// Makes the installed engine play with `network`. If it does not work with it, everything stays
/// as it was.
pub fn use_network(engine: &Path, network: &Path) -> Result<(), String> {
    let named = |error: std::io::Error| format!("The network could not be installed: {error}");
    let place = installed_network(engine);
    if let Some(folder) = place.parent() {
        fs::create_dir_all(folder).map_err(named)?;
    }
    let new = place.with_extension("nnue.new");
    fs::copy(network, &new).map_err(named)?;
    let before = place.with_extension("nnue.before");
    let had_one = place.is_file();
    if had_one {
        fs::rename(&place, &before).map_err(named)?;
    }
    let worked = had_one || matches!(engine_check::check(engine), EngineHealth::Ready(_));
    fs::rename(&new, &place).map_err(named)?;
    if let EngineHealth::Failed(reason) = engine_check::check(engine) {
        if had_one {
            fs::rename(&before, &place).map_err(named)?;
        } else {
            fs::remove_file(&place).map_err(named)?;
        }
        return Err(format!(
            "The engine does not work with this network, so nothing was changed: {reason}"
        ));
    }
    if worked {
        remember(engine, had_one.then_some(&*before)).map_err(named)?;
    }
    Ok(())
}

/// Swaps the network in use with the one before it.
pub fn go_back(engine: &Path) -> Result<(), String> {
    let named =
        |error: std::io::Error| format!("The earlier network could not be restored: {error}");
    let place = installed_network(engine);
    let earlier = earlier_network(engine);
    let aside = place.with_extension("nnue.new");
    let had_one = place.is_file();
    if had_one {
        fs::rename(&place, &aside).map_err(named)?;
    }
    if earlier.metadata().map_err(named)?.len() == 0 {
        fs::remove_file(&earlier).map_err(named)?;
    } else {
        fs::rename(&earlier, &place).map_err(named)?;
    }
    remember(engine, had_one.then_some(&*aside)).map_err(named)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gain_counts_only_beyond_its_margin() {
        let tally = |wins, draws, losses| Tally {
            wins,
            draws,
            losses,
        };
        assert!(!tally(3, 0, 0).is_certain_gain(), "too few games");
        assert!(!tally(26, 50, 24).is_certain_gain(), "within the margin");
        assert!(tally(60, 30, 10).is_certain_gain());
        assert!(!tally(10, 30, 60).is_certain_gain());
        assert!(tally(20, 0, 0).is_certain_gain());
    }

    #[test]
    fn records_come_back_as_they_were() {
        let record = TestRecord {
            started: 1_700_000_000,
            candidate: "Ateed · first 10".to_owned(),
            reference: "Mujrim v60".to_owned(),
            time_control: "ten_seconds".to_owned(),
            planned: 100,
            tally: Tally {
                wins: 4,
                draws: 5,
                losses: 6,
            },
            error: None,
            network: Some(PathBuf::from("/n/ateed.nnue")),
        };
        assert!(load_records().is_empty());
        save_records(std::slice::from_ref(&record)).unwrap();
        assert_eq!(load_records(), [record]);
    }

    #[cfg(unix)]
    #[test]
    fn a_network_for_an_engine_in_an_app_of_macos_stays_outside_of_it() {
        let engine =
            "Mujrim Hub.app/Contents/Resources/engines/mujrim/bin/macos-aarch64/mujrim-ateed";
        let place = installed_network(Path::new(engine));
        assert!(place.ends_with("Library/Application Support/Mujrim/nnue/ateed.nnue"));
        let place = installed_network(Path::new("/opt/mujrim/mujrim-ateed"));
        assert_eq!(place, Path::new("/opt/mujrim/nnue/ateed.nnue"));
    }

    #[cfg(unix)]
    mod with_engines {
        use super::super::*;
        use crate::app_core::storage::test_support::{KNIGHTS, engine};

        /// Plays only if its network says "good".
        fn picky() -> PathBuf {
            let start = "grep -q good \"$(dirname \"$0\")/nnue/ateed.nnue\" || exit 4\n";
            engine("picky", &format!("{start}{KNIGHTS}"))
        }

        /// Has a network of its own, as the engine of a package does.
        fn complete() -> PathBuf {
            let start = "n=\"$(dirname \"$0\")/nnue/ateed.nnue\"\n[ ! -f \"$n\" ] || grep -q good \"$n\" || exit 4\n";
            engine("complete", &format!("{start}{KNIGHTS}"))
        }

        #[test]
        fn an_engine_goes_back_to_the_network_inside_it() {
            let engine = complete();
            let in_use = || fs::read_to_string(installed_network(&engine)).ok();
            assert!(use_network(&engine, &network("bad inside", "bad")).is_err());
            assert!(in_use().is_none() && !has_earlier_network(&engine));
            use_network(&engine, &network("good inside", "good")).unwrap();
            assert!(has_earlier_network(&engine));
            go_back(&engine).unwrap();
            assert_eq!(in_use(), None);
            go_back(&engine).unwrap();
            assert_eq!(in_use().as_deref(), Some("good"));
            go_back(&engine).unwrap();
            assert_eq!(in_use(), None);
        }

        fn network(name: &str, content: &str) -> PathBuf {
            let path = storage::data_dir().join(name);
            fs::create_dir_all(storage::data_dir()).unwrap();
            fs::write(&path, content).unwrap();
            path
        }

        #[test]
        fn a_test_counts_every_game_for_the_candidate() {
            let side = |name: &str| Contender {
                name: name.to_owned(),
                path: engine(name, KNIGHTS),
                network: None,
            };
            let plan = TestPlan {
                candidate: side("one"),
                reference: side("two"),
                pairs: 2,
                boards: 2,
                time: TimeControlPreset::TenSeconds,
            };
            let heard = Arc::new(Mutex::new(0));
            let count = heard.clone();
            let (tally, error) = run(&plan, Arc::default(), move |tally| {
                *count.lock().unwrap() = tally.games();
            });
            assert_eq!(error, None);
            assert_eq!(tally.games(), 4, "{tally:?}");
            assert_eq!(*heard.lock().unwrap(), 4);
        }

        #[test]
        fn a_checkpoint_plays_as_an_engine_of_its_own() {
            let engine = picky();
            let folder = storage::data_dir().join("test-engine");
            let good = network("good", "good");
            let copy = engine_with_network(&engine, &good, &folder).unwrap();
            assert!(copy.starts_with(&folder));
            assert!(matches!(engine_check::check(&copy), EngineHealth::Ready(_)));
            assert!(matches!(
                engine_check::check(&engine),
                EngineHealth::Failed(_)
            ));
            engine_with_network(&engine, &good, &folder).expect("made again");
        }

        #[test]
        fn a_network_is_only_used_if_the_engine_plays_with_it() {
            let engine = picky();
            let in_use = || fs::read_to_string(installed_network(&engine)).ok();
            let bad = network("bad", "bad");
            assert!(
                use_network(&engine, &bad)
                    .unwrap_err()
                    .contains("nothing was changed")
            );
            assert_eq!(in_use(), None);
            use_network(&engine, &network("good", "good 1")).unwrap();
            assert!(!has_earlier_network(&engine));
            use_network(&engine, &network("better", "good 2")).unwrap();
            assert!(use_network(&engine, &bad).is_err());
            assert_eq!(in_use().as_deref(), Some("good 2"));
            go_back(&engine).unwrap();
            assert_eq!(in_use().as_deref(), Some("good 1"));
            go_back(&engine).unwrap();
            assert_eq!(in_use().as_deref(), Some("good 2"));
        }
    }
}
