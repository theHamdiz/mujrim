//! What an engine event needs beside its games: the field, the check before it starts, and the way
//! it is stored, read again and deleted.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use mujrim_study::database::StudyDatabase;
use mujrim_study::tournament::TournamentFormat;
use mujrim_study::tournament_store::StoredTournament;

use super::engine::QuickTournamentEngine;
use super::tournament_live::{
    self, EventPhase, LiveTournamentHandle, LiveTournamentSnapshot, Pace,
};
use super::tournament_resume::ActiveTournamentCheckpoint;
use super::tournament_setup::TournamentSetup;
use super::{engine_check, logic};

/// An id that no event has. Every event has a folder of its own, however fast they follow.
pub fn new_id(taken: impl Fn(&str) -> bool) -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs());
    (seconds..)
        .map(|seconds| format!("t-{seconds}"))
        .find(|id| !taken(id))
        .unwrap_or_default()
}

fn created_at(id: &str) -> i64 {
    id.strip_prefix("t-")
        .and_then(|seconds| seconds.parse().ok())
        .unwrap_or(0)
}

/// The chosen engines in the order of the setup, which decides who meets whom and in which file it
/// is kept.
pub fn field(
    setup: &TournamentSetup,
    known: &[QuickTournamentEngine],
) -> Result<Vec<QuickTournamentEngine>, String> {
    setup.validate()?;
    let engines = setup
        .selected_engine_paths
        .iter()
        .filter_map(|path| {
            known
                .iter()
                .find(|engine| logic::engine_is_selected(std::slice::from_ref(path), &engine.path))
                .cloned()
        })
        .collect::<Vec<_>>();
    if engines.len() < setup.selected_engine_paths.len() {
        return Err(
            "A chosen engine is no longer in the engines folder. Choose the field again."
                .to_owned(),
        );
    }
    Ok(engines)
}

/// The first engine that cannot play with this table and these threads, and why.
pub fn unfit(field: &[(String, PathBuf)], hash_mb: usize, threads: usize) -> Option<String> {
    field.iter().find_map(|(name, path)| {
        let error = engine_check::check_for_event(path, hash_mb, threads).err()?;
        let reason = mujrim_study::tournament::short_reason(&error);
        Some(format!("{name} cannot play this event: {reason}"))
    })
}

/// The event as it stands before its first game, or before the next one if it goes on.
pub fn prepare(
    setup: &TournamentSetup,
    engines: &[QuickTournamentEngine],
    resumed: Option<&StoredTournament>,
) -> LiveTournamentHandle {
    let handle = LiveTournamentHandle::new(setup.format);
    if let Ok(mut snap) = handle.snapshot.lock() {
        snap.engine_names = engines.iter().map(|engine| engine.name.clone()).collect();
        if let Some(stored) = resumed {
            logic::seed_live_snapshot_from_stored(&mut snap, stored, setup.games_per_encounter);
        }
        snap.games_per_encounter = setup.games_per_encounter;
        snap.total_matches = mujrim_study::tournament::planned_pairings(
            engines.len(),
            setup.format,
            setup.swiss_rounds,
        );
        snap.pace = Pace::starting(snap.unique_played_count(), tournament_live::now_unix_ms());
        snap.running = true;
        snap.paused = false;
        snap.finished = false;
        snap.cancelled = false;
        snap.status_line = "Starting the engines.".to_owned();
        snap.refresh_standings();
    }
    handle
}

/// Keeps the event in the library, and remembers it as the one to go on with after a crash.
pub fn store(
    library: Option<&mut StudyDatabase>,
    id: &str,
    rules: &TournamentSetup,
    snap: &LiveTournamentSnapshot,
) -> Result<Option<StoredTournament>, String> {
    if snap.running || snap.phase() == EventPhase::Interrupted {
        ActiveTournamentCheckpoint::from_live(id.to_owned(), rules, snap).save();
    } else {
        ActiveTournamentCheckpoint::clear();
    }
    let Some(library) = library else {
        return Ok(None);
    };
    let mut event = logic::persist_live_tournament(library, id, created_at(id), snap, rules)?;
    add_recovered_games(library, &mut event);
    Ok(Some(event))
}

/// Deletes the event with the files of its games. Returns why some of these files stayed.
pub fn delete(
    library: Option<&mut StudyDatabase>,
    id: &str,
    format: TournamentFormat,
) -> Result<Option<String>, String> {
    if let Some(library) = library {
        library.delete_tournament(id)?;
    }
    if ActiveTournamentCheckpoint::load().is_some_and(|last| last.id == id) {
        ActiveTournamentCheckpoint::clear();
    }
    let folder = logic::tournament_checkpoint_dir(format, id);
    Ok(match std::fs::remove_dir_all(&folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Some(error.to_string()),
        _ => None,
    })
}

/// The setup to go on with an event that was left before its end. The games of its unfinished
/// encounters go, since those are played again.
pub fn to_go_on(
    stored: &mut StoredTournament,
    known: &[QuickTournamentEngine],
) -> Result<TournamentSetup, String> {
    let mut setup = TournamentSetup::default();
    logic::restore_setup_from_event(&mut setup, stored, known)?;
    logic::keep_finished_encounters(stored, &setup.completed_pairings, setup.games_per_encounter);
    Ok(setup)
}

/// The events of the library, with what their files hold beyond it.
pub fn read_history(library: &mut StudyDatabase, running: Option<&str>) -> Vec<StoredTournament> {
    let last = ActiveTournamentCheckpoint::load();
    let mut history = library.list_tournaments().unwrap_or_default();
    if let Some(last) = &last
        && !history.iter().any(|event| event.id == last.id)
        && last.setup.selected_engine_paths.len() >= 2
    {
        history.insert(
            0,
            logic::stored_from_engine_paths(
                &last.id,
                &last.event,
                last.parsed_format(),
                created_at(&last.id),
                &last.setup.selected_engine_paths,
                &[],
            ),
        );
    }
    for event in &mut history {
        // The running event is written down by the one who runs it.
        if running == Some(event.id.as_str()) {
            continue;
        }
        let before = (event.games.len(), event.entrants.len(), event.status);
        let settings_known = event.setup.is_some();
        if !settings_known && let Some(last) = last.as_ref().filter(|last| last.id == event.id) {
            event.setup = last.setup.to_text();
        }
        logic::hydrate_stored_tournament_from_disk(event);
        if before != (event.games.len(), event.entrants.len(), event.status)
            || settings_known != event.setup.is_some()
        {
            let _ = library.save_tournament(event);
        }
    }
    history
}

pub fn read_event(library: &StudyDatabase, id: &str) -> Option<StoredTournament> {
    let mut event = library.load_tournament(id).ok().flatten()?;
    add_recovered_games(library, &mut event);
    Some(event)
}

fn add_recovered_games(library: &StudyDatabase, event: &mut StoredTournament) {
    if event.games.is_empty() {
        event.games = library.recover_tournament_games(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_events_never_share_an_id() {
        let first = new_id(|_| false);
        let second = new_id(|id| id == first);
        assert_ne!(first, second);
        assert!(created_at(&second) > created_at(&first));
        assert_eq!(created_at("an old name"), 0);
    }

    #[test]
    fn an_engine_that_is_gone_is_not_left_out_in_silence() {
        let known = ["a", "b"].map(|name| QuickTournamentEngine {
            name: name.to_owned(),
            path: PathBuf::from(name),
            search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
        });
        let mut setup = TournamentSetup {
            selected_engine_paths: vec!["b".into(), "a".into()],
            ..TournamentSetup::default()
        };
        let names = field(&setup, &known).expect("both engines");
        assert_eq!(names[0].name, "b", "the order of the setup");
        setup.selected_engine_paths.push("c".into());
        assert!(field(&setup, &known).is_err());
    }

    #[test]
    fn an_event_is_stored_to_go_on_with_and_deleted_whole() {
        let mut library = StudyDatabase::open(logic::study_database_path()).expect("a library");
        let setup = TournamentSetup {
            event: "Cup".to_owned(),
            selected_engine_paths: vec!["a".into(), "b".into()],
            ..TournamentSetup::default()
        };
        let engines = ["a", "b"].map(|name| QuickTournamentEngine {
            name: name.to_owned(),
            path: PathBuf::from(name),
            search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
        });
        let snap = prepare(&setup, &engines, None).clone_snapshot();
        let stored = store(Some(&mut library), "t-5", &setup, &snap)
            .expect("no error")
            .expect("the event");
        assert!(stored.status.is_resumable());
        assert_eq!(Some(&stored), read_event(&library, "t-5").as_ref());
        assert_eq!(stored.created_at, 5);
        assert!(ActiveTournamentCheckpoint::load().is_some_and(|last| last.id == "t-5"));
        assert_eq!(read_history(&mut library, None).len(), 1);
        let left = delete(Some(&mut library), "t-5", setup.format).expect("deleted");
        assert_eq!(left, None);
        assert!(ActiveTournamentCheckpoint::load().is_none());
        assert!(read_history(&mut library, None).is_empty());
    }
}
