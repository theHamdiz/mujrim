//! A new event from the results of a finished one.

use std::path::PathBuf;

use super::tournament_live::StandingRow;
use super::tournament_setup::TournamentSetup;

/// How many of the best engines a new event can take over.
///
/// A large field offers its better half, a smaller one its best five and three.
pub fn follow_up_sizes(field: usize) -> Vec<usize> {
    match field.div_ceil(2) {
        half if half > 5 => vec![half],
        _ => [5, 3].into_iter().filter(|size| *size < field).collect(),
    }
}

pub fn follow_up_names(standings: &[StandingRow], size: usize) -> Vec<String> {
    standings
        .iter()
        .take(size)
        .map(|row| row.name.clone())
        .collect()
}

/// The name of an event without the endings that earlier follow-ups added.
pub fn base_event_name(current: &str) -> &str {
    [" · Top ", " · Final ", " · Remaining"]
        .iter()
        .filter_map(|ending| current.find(ending))
        .min()
        .map_or(current, |end| &current[..end])
        .trim()
}

pub fn follow_up_event_name(current: &str, size: usize) -> String {
    format!("{} · Top {size}", base_event_name(current))
}

/// Keeps clock, hash, threads and format, and starts with another field.
pub fn apply_field(setup: &mut TournamentSetup, event: String, engine_paths: Vec<PathBuf>) {
    setup.event = event;
    setup.selected_engine_paths = engine_paths;
    setup.completed_pairings.clear();
    setup.sanitize_for_gui();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::tournament_setup::TimeControlPreset;
    use mujrim_study::rating::EventElo;

    #[test]
    fn a_follow_up_takes_fewer_engines_than_there_were() {
        assert_eq!(follow_up_sizes(19), [10]);
        assert_eq!(follow_up_sizes(11), [6]);
        assert_eq!(follow_up_sizes(10), [5, 3]);
        assert_eq!(follow_up_sizes(5), [3]);
        assert_eq!(follow_up_sizes(4), [3]);
        assert!(follow_up_sizes(3).is_empty());
        assert!(follow_up_sizes(0).is_empty());
    }

    #[test]
    fn follow_ups_take_the_best_and_do_not_pile_up_names() {
        let standings = (1..=6)
            .map(|rank| StandingRow {
                rank,
                name: format!("E{rank}"),
                played: 4,
                wins: 2,
                draws: 1,
                losses: 1,
                points: 2.5,
                byes: 0,
                elo: EventElo::TooFewGames,
            })
            .collect::<Vec<_>>();
        assert_eq!(follow_up_names(&standings, 3), ["E1", "E2", "E3"]);
        assert_eq!(follow_up_event_name("Cup", 5), "Cup · Top 5");
        assert_eq!(follow_up_event_name("Cup · Top 10", 5), "Cup · Top 5");
        assert_eq!(base_event_name("Cup · Final 5 · Remaining"), "Cup");
    }

    #[test]
    fn another_field_keeps_the_settings() {
        let mut setup = TournamentSetup {
            event: "Cup".into(),
            time_control: TimeControlPreset::FivePlusThree,
            hash_mb: 96,
            engine_threads: 2,
            selected_engine_paths: ["a", "b", "c", "d"].map(PathBuf::from).to_vec(),
            completed_pairings: vec![mujrim_study::tournament::Pairing {
                white: 0,
                black: 1,
                round: 1,
            }],
            ..TournamentSetup::default()
        };
        // A small computer has fewer threads to give.
        setup.sanitize_for_gui();
        let threads = setup.engine_threads;
        let field = ["a", "b", "c"].map(PathBuf::from).to_vec();
        apply_field(&mut setup, "Cup · Top 3".into(), field.clone());
        assert_eq!(setup.event, "Cup · Top 3");
        assert_eq!(setup.selected_engine_paths, field);
        assert_eq!((setup.hash_mb, setup.engine_threads), (96, threads));
        assert_eq!(setup.time_control, TimeControlPreset::FivePlusThree);
        assert!(setup.completed_pairings.is_empty());
    }
}
