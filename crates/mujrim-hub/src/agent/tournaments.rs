//! Engine events. They are checked, stored and continued as on the Tournaments screen.

use std::path::PathBuf;
use std::time::Duration;

use mujrim_study::names;
use mujrim_study::rating::EventElo;
use mujrim_study::tournament::TournamentFormat;
use mujrim_study::tournament_store::{StoredTournament, StoredTournamentGame};
use serde_json::{Value, json};

use super::input::{Nothing, choice, input, tool};
use super::library::{ExportFormat, export_games};
use super::position::Line;
use super::{Tool, engines, open_library, progress, unconfirmed};
use crate::app_core::tournament_live::{self, LiveTournamentSnapshot, StandingRow, result_label};
use crate::app_core::tournament_setup::{SavedSetup, TimeControlPreset, TournamentSetup};
use crate::app_core::{background, events, logic};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.tournaments.list",
        Nothing,
        list,
        "List the events with their status and progress."
    ),
    tool!(
        "app.tournaments.read",
        Read,
        read,
        "Return an event with its settings, standings and games, or one game with its moves.",
    ),
    tool!(
        "app.tournaments.export",
        Export,
        export,
        "Write the games of an event to a file, or return them as text when no path is given.",
    ),
    tool!(
        "app.tournaments.run",
        Run,
        run,
        "Play an event between engines to its end. Every finished game is kept: the program can be \
         stopped at any time, and app.tournaments.resume goes on with the event. Progress is \
         written to the standard error.",
    ),
    tool!(
        "app.tournaments.resume",
        Resume,
        resume,
        "Go on with an interrupted event. Do not use it for one that is running in the window or \
         in another program.",
    ),
    tool!(
        "app.tournaments.delete",
        Delete,
        delete,
        "Delete an event with its results and games. Without \"confirm\": true it only returns \
         what would be deleted.",
    ),
];

choice!(Format {
    RoundRobin = "round_robin",
    DoubleRoundRobin = "double_round_robin",
    Swiss = "swiss",
    Knockout = "knockout",
});

impl Format {
    const fn format(self) -> TournamentFormat {
        match self {
            Self::RoundRobin => TournamentFormat::RoundRobin,
            Self::DoubleRoundRobin => TournamentFormat::DoubleRoundRobin,
            Self::Swiss => TournamentFormat::Swiss,
            Self::Knockout => TournamentFormat::Knockout,
        }
    }
}

choice!(Clocks {
    TenSeconds = "ten_seconds",
    OneMinute = "one_minute",
    ThreePlusTwo = "three_plus_two",
    FivePlusThree = "five_plus_three",
    FifteenPlusTen = "fifteen_plus_ten",
});

impl Clocks {
    pub const fn preset(self) -> TimeControlPreset {
        match self {
            Self::TenSeconds => TimeControlPreset::TenSeconds,
            Self::OneMinute => TimeControlPreset::OneMinute,
            Self::ThreePlusTwo => TimeControlPreset::ThreePlusTwo,
            Self::FivePlusThree => TimeControlPreset::FivePlusThree,
            Self::FifteenPlusTen => TimeControlPreset::FifteenPlusTen,
        }
    }
}

input!(Read {
    /// Id of the event, as in the list.
    id: String,
    /// Number of one game, to return it with its moves.
    game: Option<usize>,
});

input!(Export {
    /// Id of the event.
    id: String,
    /// The file to write.
    path: Option<PathBuf>,
    /// Format of the file. Default: by the ending of its name, else PGN.
    format: Option<ExportFormat>,
    /// Replace the file if it exists.
    confirm: Option<bool>,
});

input!(Run {
    /// The engines that take part: names, file names or paths.
    engines: Vec<String>,
    /// Name of the event. Default: "Mujrim Tournament".
    event: Option<String>,
    /// Where it is played, for the files of its games.
    site: Option<String>,
    /// Who meets whom. Default: round_robin.
    format: Option<Format>,
    /// Rounds of a Swiss event. Default: 4.
    swiss_rounds: Option<u32>,
    /// Pairs of games, one with each colour, when two engines meet. Default: 1, at most 50.
    pairs: Option<u32>,
    /// The clocks. Default: three_plus_two.
    time_control: Option<Clocks>,
    /// Games at the same time. Default: 1.
    concurrency: Option<u32>,
    /// Hash table of each engine in MB. Default: 128.
    hash_mb: Option<u32>,
    /// Threads of each engine. Default: 1.
    threads: Option<u32>,
    /// A game ends as a draw after this many half moves. Default: 400.
    max_plies: Option<u32>,
    /// Begin with different openings. Default: true.
    varied_openings: Option<bool>,
    /// End a game once both engines agree that it is won or drawn. Default: true.
    adjudicate: Option<bool>,
});

input!(Resume {
    /// Id of the event.
    id: String,
});

input!(Delete {
    /// Id of the event.
    id: String,
    /// Has to be true for anything to be deleted.
    confirm: Option<bool>,
});

const LOOK_EVERY: Duration = Duration::from_millis(100);

fn history() -> Result<Vec<StoredTournament>, String> {
    Ok(events::read_history(&mut open_library()?, None))
}

/// An event with everything that its files hold.
fn event(id: &str) -> Result<StoredTournament, String> {
    let known = history()?
        .into_iter()
        .find(|event| event.id == id)
        .ok_or_else(|| format!("there is no event '{id}'"))?;
    if !known.games.is_empty() {
        return Ok(known);
    }
    let read = events::read_event(&open_library()?, id);
    Ok(read.unwrap_or(known))
}

fn summary(event: &StoredTournament) -> Value {
    json!({
        "id": event.id,
        "name": event.name,
        "format": event.format.to_string(),
        "status": event.status.as_str(),
        "created_at": event.created_at,
        "engines": event.entrants.iter().map(|one| &one.name).collect::<Vec<_>>(),
        "games": event.games.len(),
        "planned_games": logic::planned_tournament_games(event),
        "progress": logic::event_progress_text(event, false),
        "can_go_on": can_go_on(event),
    })
}

fn can_go_on(event: &StoredTournament) -> bool {
    event.status.is_resumable() && event.games.len() < logic::planned_tournament_games(event)
}

fn list(_: Nothing) -> Result<Value, String> {
    Ok(json!({ "events": history()?.iter().map(summary).collect::<Vec<_>>() }))
}

pub fn elo_json(elo: EventElo) -> Value {
    match elo {
        EventElo::TooFewGames => Value::Null,
        EventElo::OneSided { won } => json!({ "every_game": if won { "won" } else { "lost" } }),
        EventElo::Difference { elo, margin } => {
            json!({ "difference": elo.round(), "margin": margin.round() })
        }
    }
}

fn standing(row: &StandingRow) -> Value {
    json!({
        "rank": row.rank,
        "engine": row.name,
        "points": row.points,
        "byes": row.byes,
        "played": row.played,
        "wins": row.wins,
        "draws": row.draws,
        "losses": row.losses,
        "elo_against_the_field": elo_json(row.elo),
    })
}

fn game_json(game: &StoredTournamentGame) -> Value {
    json!({
        "game": game.game_index,
        "round": game.round,
        "white": game.white,
        "black": game.black,
        "result": result_label(game.white_score),
        "end": game.termination.as_ref().map(|end| end.label()),
        "opening": names::of_game(&game.initial_fen, &game.moves).map(|named| named.name),
        "half_moves": game.moves.len(),
    })
}

fn settings_of(event: &StoredTournament) -> Option<SavedSetup> {
    event.setup.as_deref().and_then(SavedSetup::parse)
}

fn read(input: Read) -> Result<Value, String> {
    let event = event(&input.id)?;
    if let Some(number) = input.game {
        let game = event
            .games
            .iter()
            .find(|game| game.game_index == number)
            .ok_or_else(|| format!("the event has no game {number}"))?;
        let line = Line::new(Some(game.initial_fen.clone()), &game.moves)?;
        let mut answer = game_json(game);
        answer["fen"] = line.fen.into();
        answer["moves"] = line.moves.into();
        answer["san"] = line.san.into();
        return Ok(answer);
    }
    let names = event
        .entrants
        .iter()
        .map(|one| one.name.clone())
        .collect::<Vec<_>>();
    let played = logic::stored_to_played(&event.games);
    let standings = tournament_live::standings_from_played(&names, event.format, &played);
    let mut answer = summary(&event);
    answer["settings"] = json!(settings_of(&event));
    answer["standings"] = standings.iter().map(standing).collect();
    answer["game_list"] = event.games.iter().map(game_json).collect();
    Ok(answer)
}

fn export(input: Export) -> Result<Value, String> {
    let event = event(&input.id)?;
    let site = settings_of(&event)
        .map(|setup| setup.site)
        .unwrap_or_default();
    let games = logic::tournament_records(&event.name, &site, &[], &event.games);
    export_games(
        &games,
        input.path,
        input.format,
        input.confirm.unwrap_or(false),
    )
}

fn setup_of(input: Run) -> Result<TournamentSetup, String> {
    let roster = engines::roster();
    let mut paths = Vec::new();
    for name in &input.engines {
        let path = engines::find_in(&roster, name)?.path;
        if paths.contains(&path) {
            return Err(format!("'{name}' is named twice"));
        }
        paths.push(path);
    }
    let usual = TournamentSetup::default();
    let named = |text: Option<String>| text.map(|text| text.trim().to_owned());
    let mut setup = TournamentSetup {
        event: named(input.event)
            .filter(|name| !name.is_empty())
            .unwrap_or(usual.event),
        site: named(input.site).unwrap_or_default(),
        format: input.format.map_or(usual.format, Format::format),
        swiss_rounds: input.swiss_rounds.unwrap_or(usual.swiss_rounds),
        games_per_encounter: input.pairs.unwrap_or(usual.games_per_encounter),
        concurrency: input.concurrency.unwrap_or(usual.concurrency),
        time_control: input
            .time_control
            .map_or(usual.time_control, Clocks::preset),
        hash_mb: input.hash_mb.unwrap_or(usual.hash_mb),
        engine_threads: input.threads.unwrap_or(usual.engine_threads),
        max_plies: input.max_plies.unwrap_or(usual.max_plies),
        varied_openings: input.varied_openings.unwrap_or(usual.varied_openings),
        adjudicate: input.adjudicate.unwrap_or(usual.adjudicate),
        selected_engine_paths: paths,
        completed_pairings: Vec::new(),
    };
    setup.sanitize_for_gui();
    Ok(setup)
}

fn run(input: Run) -> Result<Value, String> {
    let setup = setup_of(input)?;
    let taken = history()?;
    let id = events::new_id(|id| taken.iter().any(|event| event.id == id));
    play(id, setup, None)
}

fn resume(input: Resume) -> Result<Value, String> {
    let mut stored = event(&input.id)?;
    if !can_go_on(&stored) {
        return Err(format!(
            "the event cannot go on: {}",
            logic::event_progress_text(&stored, false)
        ));
    }
    let setup = events::to_go_on(&mut stored, &engines::roster())?;
    play(input.id, setup, Some(stored))
}

/// Plays an event to its end, and stores it whenever a game is over.
fn play(
    id: String,
    setup: TournamentSetup,
    resumed: Option<StoredTournament>,
) -> Result<Value, String> {
    let engines = events::field(&setup, &engines::roster())?;
    let names = engines
        .iter()
        .map(|engine| (engine.name.clone(), engine.path.clone()))
        .collect::<Vec<_>>();
    progress(&json!({ "event": id, "plan": setup.summary(), "status": "checking the engines" }));
    let (hash_mb, threads) = (setup.hash_mb as usize, setup.engine_threads as usize);
    if let Some(problem) = events::unfit(&names, hash_mb, threads) {
        return Err(problem);
    }
    let handle = events::prepare(&setup, &engines, resumed.as_ref());
    let mut library = open_library()?;
    let mut keep = |snap: &LiveTournamentSnapshot| {
        events::store(Some(&mut library), &id, &setup, snap).map(drop)
    };
    let snap = handle.clone_snapshot();
    keep(&snap)?;
    let mut told = snap.unique_played_count();
    let mut seen = tournament_live::heavy_fingerprint(&snap);
    let folder = logic::tournament_checkpoint_dir(setup.format, &id);
    let started = background::beside("mujrim-tournament", {
        let (setup, handle) = (setup.clone(), handle.clone());
        move || {
            logic::run_quick_tournament(engines, setup, handle, folder);
        }
    });
    if !started {
        return Err("the system has no thread left for the event".to_owned());
    }
    let last = loop {
        std::thread::sleep(LOOK_EVERY);
        let snap = handle.clone_snapshot();
        let now = tournament_live::heavy_fingerprint(&snap);
        if now != seen {
            seen = now;
            // The end is stored again below, where an error counts.
            if let Err(error) = keep(&snap) {
                progress(&json!({ "event": id, "warning": error }));
            }
        }
        for game in snap.played_games.iter().skip(told) {
            progress(&json!({
                "event": id,
                "progress": snap.progress_text(),
                "white": game.white,
                "black": game.black,
                "result": game.result_label(),
                "end": game.end_text(),
            }));
        }
        told = told.max(snap.played_games.len());
        if !snap.running {
            break snap;
        }
    };
    keep(&last)?;
    let mut answer = read(Read { id, game: None })?;
    answer["error"] = json!(last.error);
    Ok(answer)
}

fn delete(input: Delete) -> Result<Value, String> {
    let event = event(&input.id)?;
    let about = summary(&event);
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_delete", &about));
    }
    let left = events::delete(Some(&mut open_library()?), &event.id, event.format)?;
    Ok(json!({ "done": true, "deleted": about, "files_that_stayed": left }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::storage::test_support::{KNIGHTS, engine};

    fn played() -> Value {
        engine("alpha", KNIGHTS);
        engine("beta", KNIGHTS);
        call(
            "app.tournaments.run",
            json!({
                "engines": ["alpha", "beta"], "event": "Cup", "time_control": "ten_seconds",
                "hash_mb": 16,
            }),
        )
    }

    #[test]
    fn an_event_is_played_stored_exported_and_deleted() {
        let event = played();
        assert_eq!(
            (&event["status"], &event["games"]),
            (&json!("finished"), &json!(2))
        );
        assert_eq!(event["standings"][0]["points"], 1.0);
        let id = &event["id"];
        let list = call("app.tournaments.list", json!({}));
        assert_eq!(list["events"][0]["name"], "Cup");
        let number = &event["game_list"][0]["game"];
        let game = call("app.tournaments.read", json!({ "id": id, "game": number }));
        assert!(
            game["san"]
                .as_array()
                .is_some_and(|moves| !moves.is_empty())
        );
        let text = call("app.tournaments.export", json!({ "id": id }));
        assert_eq!(text["games"], 2);
        assert!(refused("app.tournaments.resume", json!({ "id": id })).contains("cannot go on"));

        let asked = call("app.tournaments.delete", json!({ "id": id }));
        assert_eq!(asked["would_delete"]["name"], "Cup");
        call(
            "app.tournaments.delete",
            json!({ "id": id, "confirm": true }),
        );
        assert_eq!(call("app.tournaments.list", json!({}))["events"], json!([]));
    }

    #[test]
    fn an_interrupted_event_keeps_its_games_and_goes_on() {
        let roster = {
            engine("alpha", KNIGHTS);
            engine("beta", KNIGHTS);
            engines::roster()
        };
        let setup = TournamentSetup {
            time_control: TimeControlPreset::TenSeconds,
            selected_engine_paths: roster.iter().map(|engine| engine.path.clone()).collect(),
            hash_mb: 16,
            ..TournamentSetup::default()
        };
        let snap = events::prepare(&setup, &roster, None).clone_snapshot();
        let mut library = open_library().expect("a library");
        events::store(Some(&mut library), "t-7", &setup, &snap).expect("stored");
        drop(library);
        let list = call("app.tournaments.list", json!({}));
        assert_eq!(list["events"][0]["can_go_on"], true);
        let event = call("app.tournaments.resume", json!({ "id": "t-7" }));
        assert_eq!((&event["id"], &event["games"]), (&json!("t-7"), &json!(2)));
        assert_eq!(event["status"], "finished");
    }

    #[test]
    fn an_event_that_cannot_be_played_does_not_begin() {
        engine("alpha", KNIGHTS);
        engine("broken", "exit 1");
        for (names, reason) in [
            (json!(["alpha"]), "at least two"),
            (json!(["alpha", "alpha"]), "twice"),
            (json!(["alpha", "gamma"]), "'gamma'"),
            (json!(["alpha", "broken"]), "cannot play"),
        ] {
            let error = refused("app.tournaments.run", json!({ "engines": names }));
            assert!(error.contains(reason), "{error}");
        }
        assert_eq!(call("app.tournaments.list", json!({}))["events"], json!([]));
    }
}
