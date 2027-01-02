//! Training Ateed and testing its networks, as in Develop.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use super::input::{Nothing, input, tool};
use super::tournaments::{Clocks, elo_json};
use super::{Tool, engines, progress, unconfirmed};
use crate::app_core::drill::{self, Drill, Score, Wish};
use crate::app_core::engine_check::{self, EngineHealth};
use crate::app_core::settings::AppSettings;
use crate::app_core::storage;
use crate::app_core::strength::{self, ATEED_ENGINE, Contender, Tally, TestPlan, TestRecord};
use crate::app_core::tournament_live::now_unix_ms;
use crate::app_core::tournament_setup::TimeControlPreset;
use crate::app_core::training::{self, Run, Workshop};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.develop.training",
        Training,
        training,
        "Return the training runs of Ateed with their progress, and the state of the training \
         data.",
    ),
    tool!(
        "app.develop.start",
        Start,
        start,
        "Start a new training run, or continue one that was stopped. The trainer goes on after \
         this program has ended; app.develop.training tells how it does.",
    ),
    tool!(
        "app.develop.stop",
        Stop,
        stop,
        "Ask a training run to save and stop.",
    ),
    tool!(
        "app.develop.tuning",
        Tuning,
        tuning,
        "Return the fine-tuning of trained networks: how far each one is, where the network lost \
         points, its exam, its match and the verdict.",
    ),
    tool!(
        "app.develop.tune",
        Tune,
        tune,
        "Let a trained network play stronger engines, learn from the positions it judged wrongly, \
         and prove in an exam and a match that it got stronger. Or go on with one that was \
         stopped. It runs on after this program has ended; app.develop.tuning tells how it does.",
    ),
    tool!(
        "app.develop.stop_tuning",
        StopTuning,
        stop_tuning,
        "Stop fine-tuning. Everything up to the last game is kept.",
    ),
    tool!(
        "app.develop.networks",
        Networks,
        networks,
        "List the networks that training runs have saved.",
    ),
    tool!(
        "app.develop.test",
        Test,
        test,
        "Play games between two engines, or between the network of a training run and an engine, \
         and keep the result. Progress is written to the standard error.",
    ),
    tool!(
        "app.develop.tests",
        Nothing,
        tests_so_far,
        "List the results of the strength tests."
    ),
    tool!(
        "app.develop.delete_test",
        DeleteTest,
        delete_test,
        "Delete the result of a strength test. Without \"confirm\": true it only returns it.",
    ),
    tool!(
        "app.develop.use_network",
        UseNetwork,
        use_network,
        "Make Mujrim Ateed play with a network that gained in a strength test or by fine-tuning, \
         or go back to the network before it. Without \"confirm\": true it only tells what would change.",
    ),
];

input!(Training {
    /// Name of one run, to return every superbatch of it.
    run: Option<String>,
});

input!(Start {
    /// Name of the run.
    run: String,
    /// Length of a new run. Leave it out to continue a run that was stopped.
    superbatches: Option<usize>,
});

input!(Stop {
    /// Name of the run.
    run: String,
    /// End at once without saving. Needs `confirm`, and only works after a first request to stop.
    abort: Option<bool>,
    /// Has to be true to end without saving.
    confirm: Option<bool>,
});

input!(Tuning {
    /// Name of one, to return everything about it.
    name: Option<String>,
});

input!(Tune {
    /// Its name. One that exists is continued, and then nothing else can be given.
    name: String,
    /// The run whose network is to learn.
    run: Option<String>,
    /// The superbatch after which the network was saved. Default: the best one of the run.
    superbatch: Option<usize>,
    /// Engines to learn from: names, file names or paths. The first one scores the positions.
    teachers: Option<Vec<String>>,
    /// An engine that teaches nothing. The new network may not do worse against it.
    stranger: Option<String>,
    /// Games to play and learn from. Default: 20000.
    games: Option<u64>,
});

input!(StopTuning {
    /// Its name.
    name: String,
});

input!(Networks {
    /// Name of the run. Default: all runs.
    run: Option<String>,
});

input!(Test {
    /// The engine that is tested: name, file name or path. Leave it out to test a network.
    candidate: Option<String>,
    /// The run whose network is tested.
    run: Option<String>,
    /// The superbatch after which the network was saved. Default: the newest one.
    superbatch: Option<usize>,
    /// The engine it plays against. Default: the installed Mujrim Ateed.
    reference: Option<String>,
    /// Pairs of games with the colours swapped. Default: 50.
    pairs: Option<u32>,
    /// Games at the same time. Default: 1.
    boards: Option<u32>,
    /// The clocks. Default: ten_seconds.
    time_control: Option<Clocks>,
});

input!(DeleteTest {
    /// When the test was started, as in the list.
    started: i64,
    /// Has to be true for anything to be deleted.
    confirm: Option<bool>,
});

input!(UseNetwork {
    /// The test whose network is taken, by the time it was started.
    test: Option<i64>,
    /// The fine-tuning whose network is taken, by its name.
    tuning: Option<String>,
    /// Go back to the network that was used before.
    earlier: Option<bool>,
    /// Has to be true for anything to change.
    confirm: Option<bool>,
});

fn workshop() -> Workshop {
    let chosen = AppSettings::load().training_folder;
    let chosen = (!chosen.is_empty()).then(|| Path::new(&chosen));
    Workshop::find(chosen, &storage::workshop_starts())
}

fn find_run(workshop: &Workshop, name: &str) -> Result<Run, String> {
    workshop
        .runs()
        .into_iter()
        .find(|run| run.name == name)
        .ok_or_else(|| format!("there is no run '{name}'"))
}

fn run_json(run: &Run) -> Value {
    json!({
        "name": run.name,
        "status": run.phase().label(),
        "superbatches_done": run.done(),
        "superbatches_planned": run.planned(),
        "fraction": run.fraction(),
        "loss": run.history.last().map(|last| last.loss),
        "error_on_unseen_positions": run.history.iter().rev().find_map(|line| line.unseen),
        "best_superbatch": run.best(),
        "loss_fell_percent": run.recent_gain(),
        "positions_per_second": run.speed(),
        "seconds_left": run
            .trainer
            .and_then(|_| run.time_left())
            .map(|left| left.as_secs()),
        "networks": run.checkpoints.len(),
        "message": run.message,
        "advice": run.message.as_deref().and_then(training::gpu_advice),
    })
}

fn training(input: Training) -> Result<Value, String> {
    let workshop = workshop();
    if let Some(name) = input.run {
        let run = find_run(&workshop, &name)?;
        let history = run.history.iter().map(|line| {
            json!({
                "superbatch": line.superbatch,
                "positions": line.positions,
                "loss": line.loss,
                "learning_rate": line.learning_rate,
                "positions_per_second": line.positions_per_second,
            })
        });
        let mut answer = run_json(&run);
        answer["history"] = history.collect();
        return Ok(answer);
    }
    let stages = training::stages(&workshop.data_folder())
        .into_iter()
        .map(|stage| {
            json!({
                "stage": stage.number,
                "files": stage.files,
                "files_here": stage.ready,
                "bytes": stage.bytes,
                "complete": stage.is_ready(),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "folder": workshop.root(),
        "trainer": workshop.trainer(),
        "gpu_software_missing": training::gpu_software_missing(),
        "runs": workshop.runs().iter().map(run_json).collect::<Vec<_>>(),
        "data": stages,
    }))
}

/// Why no run can start at this moment.
fn obstacle(workshop: &Workshop, runs: &[Run]) -> Option<String> {
    let drills = drill::all(workshop);
    if let Some(busy) = runs.iter().find(|run| run.trainer.is_some()) {
        Some(training::busy(&busy.name))
    } else if let Some(busy) = drill::running(&drills) {
        Some(training::busy(&busy.name))
    } else if workshop.trainer().is_none() {
        Some(workshop.trainer_missing())
    } else if !training::stages(&workshop.data_folder())
        .iter()
        .any(|stage| stage.ready > 0)
    {
        Some(training::NO_DATA.to_owned())
    } else {
        None
    }
}

fn start(input: Start) -> Result<Value, String> {
    let workshop = workshop();
    let name = input.run.trim();
    let runs = workshop.runs();
    let known = runs.iter().find(|run| run.name == name);
    let length = match (known, input.superbatches) {
        (None, Some(0)) => return Err("field 'superbatches': it has to be 1 or more".to_owned()),
        (None, Some(length)) => length,
        (None, None) => {
            return Err(format!(
                "there is no run '{name}'. Give superbatches to start a new one"
            ));
        }
        (Some(_), Some(_)) => {
            return Err(format!(
                "there is a run '{name}' already. Leave superbatches out to continue it"
            ));
        }
        (Some(run), None) => run.planned(),
    };
    if let Some(reason) = obstacle(&workshop, &runs) {
        return Err(reason);
    }
    workshop.start(name, length)?;
    forget_stop(name);
    workshop.until_planned(&training::place(name))?;
    Ok(json!({ "started": name, "superbatches": length, "continued": known.is_some() }))
}

/// Notes which trainer was asked to stop, since asking it again ends it without saving.
fn stop_note(run: &str) -> PathBuf {
    storage::data_dir().join("stopping-runs").join(run)
}

fn forget_stop(run: &str) {
    let _ = std::fs::remove_file(stop_note(run));
}

fn stop(input: Stop) -> Result<Value, String> {
    let run = find_run(&workshop(), &input.run)?;
    let trainer = run
        .trainer
        .ok_or_else(|| format!("'{}' is not training", run.name))?;
    let note = stop_note(&run.name);
    let asked = std::fs::read_to_string(&note).is_ok_and(|pid| pid == trainer.to_string());
    match (asked, input.abort == Some(true)) {
        (true, true) if input.confirm != Some(true) => {
            return Ok(unconfirmed(
                "would_lose",
                &"everything since the last saved network".into(),
            ));
        }
        (false, true) => {
            return Err("ask it to save and stop first, without abort".to_owned());
        }
        (true, false) => {
            return Ok(json!({
                "run": run.name,
                "stopping": true,
                "note": "It was asked already and ends after this superbatch.",
            }));
        }
        _ => {}
    }
    if !asked {
        // Written first: without the note a second call would end the run without saving.
        let folder = note.parent().ok_or("the app has no data folder")?;
        std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&note, trainer.to_string()))
            .map_err(|error| format!("the request could not be noted: {error}"))?;
    }
    training::ask_to_stop(trainer)?;
    Ok(json!({ "run": run.name, "stopping": true, "saves": !asked }))
}

fn networks(input: Networks) -> Result<Value, String> {
    let workshop = workshop();
    let runs = match input.run {
        Some(name) => vec![find_run(&workshop, &name)?],
        None => workshop.runs(),
    };
    let networks = runs
        .iter()
        .flat_map(|run| run.checkpoints.iter().map(move |saved| (run, saved)))
        .map(|(run, saved)| {
            let file = saved.network();
            let bytes = file.metadata().ok().map(|about| about.len());
            let done = run
                .history
                .iter()
                .find(|line| line.superbatch == saved.superbatch);
            json!({
                "run": run.name,
                "superbatch": saved.superbatch,
                "file": file,
                "bytes": bytes,
                "loss": done.map(|line| line.loss),
                "error_on_unseen_positions": done.and_then(|line| line.unseen),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({ "networks": networks }))
}

fn find_drill(workshop: &Workshop, name: &str) -> Result<Drill, String> {
    let mut all = drill::all(workshop).into_iter();
    all.find(|drill| drill.name == name)
        .ok_or_else(|| format!("there is no fine-tuning '{name}'"))
}

fn score_json(score: Score) -> Value {
    let [wins, draws, losses] = score.results;
    json!({
        "games": score.games, "wins": wins, "draws": draws, "losses": losses,
        "elo": score.elo, "low": score.low, "high": score.high,
    })
}

fn drill_json(workshop: &Workshop, drill: &Drill) -> Value {
    let verdict = drill.verdict.as_ref();
    json!({
        "name": drill.name,
        "status": drill.phase().label(),
        "step": verdict.is_none().then(|| drill.status.step.label()),
        "done": drill.status.done,
        "of": drill.status.total,
        "began_with": drill.student(),
        "match": verdict.and_then(|verdict| verdict.duel).or(drill.status.score).map(score_json),
        "not_kept_because": verdict.and_then(|verdict| verdict.reason.clone()),
        "network": drill.network(workshop),
        "message": drill.message,
    })
}

fn tuning(input: Tuning) -> Result<Value, String> {
    let workshop = workshop();
    let Some(name) = input.name else {
        let all = drill::all(&workshop);
        let all: Vec<_> = all.iter().map(|one| drill_json(&workshop, one)).collect();
        return Ok(json!({ "tuning": all }));
    };
    let drill = find_drill(&workshop, &name)?;
    let mut answer = drill_json(&workshop, &drill);
    answer["teachers"] = json!(drill.plan.teachers);
    answer["stranger"] = json!(drill.plan.stranger);
    if let Some(findings) = &drill.findings {
        answer["positions_to_learn_from"] = findings.lessons.into();
        let spots = findings.spots.iter().map(|spot| {
            json!({
                "positions_of": spot.topic,
                "positions": spot.positions,
                "points_lost_in_100_moves": spot.lost,
                "scores_wrong_by_percent": spot.wrong * 100.0,
            })
        });
        answer["weak_spots"] = spots.collect();
    }
    if let Some(exam) = drill.exam {
        let [data, games] = exam.gains();
        answer["exam"] = json!({
            "error_smaller_on_training_data_percent": data,
            "error_smaller_on_new_games_percent": games,
        });
    }
    if let Some([old, new]) = drill.verdict.as_ref().and_then(|verdict| verdict.stranger) {
        let scores = json!({ "before": score_json(old), "after": score_json(new) });
        answer["against_the_stranger"] = scores;
    }
    Ok(answer)
}

fn tune(input: Tune) -> Result<Value, String> {
    let workshop = workshop();
    let name = input.name.trim().to_owned();
    let runs = workshop.runs();
    let known = drill::all(&workshop).iter().any(|drill| drill.name == name);
    if known {
        let more = input.run.is_some() || input.teachers.is_some() || input.games.is_some();
        if more || input.superbatch.is_some() || input.stranger.is_some() {
            return Err(format!(
                "'{name}' has begun already. Give only its name to continue it"
            ));
        }
        if let Some(reason) = obstacle(&workshop, &runs) {
            return Err(reason);
        }
        drill::go_on(&workshop, &name)?;
        return Ok(json!({ "started": name, "continued": true }));
    }
    let run = input
        .run
        .ok_or_else(|| format!("there is no '{name}'. Give a run and teachers to begin"))?;
    let run = find_run(&workshop, &run)?;
    let wanted = input.superbatch.or_else(|| run.best());
    let fits = |saved: &&training::Checkpoint| wanted.is_none_or(|one| saved.superbatch == one);
    let saved = run
        .checkpoints
        .iter()
        .find(fits)
        .ok_or_else(|| format!("'{}' has no such network", run.name))?;
    let path = |name: String| engines::find(&name).map(|engine| engine.path);
    let teachers = input.teachers.unwrap_or_default();
    let wish = Wish {
        name: name.clone(),
        student: saved.folder.clone(),
        teachers: teachers.into_iter().map(path).collect::<Result<_, _>>()?,
        stranger: input.stranger.map(path).transpose()?,
        games: input.games.unwrap_or(20_000),
    };
    if let Some(reason) = wish.problem().or_else(|| obstacle(&workshop, &runs)) {
        return Err(reason);
    }
    drill::begin(&workshop, &wish)?;
    workshop.until_planned(&drill::place(&name))?;
    Ok(json!({
        "started": name, "continued": false, "run": run.name, "superbatch": saved.superbatch,
    }))
}

fn stop_tuning(input: StopTuning) -> Result<Value, String> {
    let drill = find_drill(&workshop(), &input.name)?;
    let worker = drill
        .worker
        .ok_or_else(|| format!("'{}' is not running", drill.name))?;
    training::ask_to_stop(worker)?;
    Ok(json!({ "name": drill.name, "stopping": true }))
}

fn ateed_engine() -> Result<PathBuf, String> {
    engines::roster()
        .into_iter()
        .map(|engine| engine.path)
        .find(|path| path.file_stem().is_some_and(|name| name == ATEED_ENGINE))
        .ok_or_else(|| format!("{ATEED_ENGINE} is not installed"))
}

fn contender(name: &str) -> Result<Contender, String> {
    let engine = engines::find(name)?;
    Ok(Contender {
        name: engine.name,
        path: engine.path,
        network: None,
    })
}

fn candidate(input: &Test) -> Result<Contender, String> {
    match (&input.candidate, &input.run) {
        (Some(name), None) if input.superbatch.is_none() => contender(name),
        (None, Some(name)) => {
            let workshop = workshop();
            let run = find_run(&workshop, name)?;
            let saved = run
                .checkpoints
                .iter()
                .find(|saved| {
                    input
                        .superbatch
                        .is_none_or(|wanted| saved.superbatch == wanted)
                })
                .ok_or_else(|| format!("'{name}' has no such network"))?;
            strength::from_checkpoint(&ateed_engine()?, &workshop, name, saved)
        }
        _ => Err("give either a candidate, or a run with an optional superbatch".to_owned()),
    }
}

fn record_json(test: &TestRecord) -> Value {
    json!({
        "started": test.started,
        "candidate": test.candidate,
        "reference": test.reference,
        "time_control": test.time_control,
        "games": test.tally.games(),
        "planned_games": test.planned,
        "wins": test.tally.wins,
        "draws": test.tally.draws,
        "losses": test.tally.losses,
        "elo": elo_json(test.tally.elo()),
        "certain_gain": test.tally.is_certain_gain(),
        "network": test.network,
        "error": test.error,
    })
}

fn test(input: Test) -> Result<Value, String> {
    let candidate = candidate(&input)?;
    let reference = contender(input.reference.as_deref().unwrap_or(ATEED_ENGINE))?;
    if candidate.path == reference.path {
        return Err("choose two different engines".to_owned());
    }
    for side in [&candidate, &reference] {
        if let EngineHealth::Failed(reason) = engine_check::check(&side.path) {
            return Err(format!("{} does not work here: {reason}", side.name));
        }
    }
    let plan = TestPlan {
        candidate,
        reference,
        pairs: input.pairs.unwrap_or(50).max(1),
        boards: input.boards.unwrap_or(1).max(1),
        time: input
            .time_control
            .map_or(TimeControlPreset::TenSeconds, Clocks::preset),
    };
    let planned = 2 * plan.pairs as usize;
    let started = i64::try_from(now_unix_ms() / 1_000).unwrap_or_default();
    let record = {
        let plan = plan.clone();
        move |tally: Tally, error| TestRecord {
            started,
            candidate: plan.candidate.name.clone(),
            reference: plan.reference.name.clone(),
            time_control: plan.time.label().to_owned(),
            planned,
            tally,
            error,
            network: plan.candidate.network.clone(),
        }
    };
    let after_each = record.clone();
    // Kept after each game, so that an interruption loses none.
    let (tally, error) = strength::run(&plan, Arc::default(), move |tally| {
        progress(&json!({
            "games": tally.games(), "of": planned, "score": tally.text(),
            "elo": elo_json(tally.elo()),
        }));
        if let Err(error) = keep(after_each(tally, None)) {
            progress(&json!({ "warning": error }));
        }
    });
    if tally.games() == 0 {
        let reason = error.unwrap_or_else(|| "no game ended".to_owned());
        return Err(format!("the test could not be played: {reason}"));
    }
    let record = record(tally, error);
    let answer = record_json(&record);
    keep(record)?;
    Ok(answer)
}

/// Saves a result, in the place of an earlier state of the same test.
fn keep(test: TestRecord) -> Result<(), String> {
    let mut all = strength::load_records();
    match all
        .iter_mut()
        .find(|other| other.started == test.started && other.candidate == test.candidate)
    {
        // Games that end at the same time may arrive in any order.
        Some(known) if known.tally.games() > test.tally.games() => return Ok(()),
        Some(known) => *known = test,
        None => all.insert(0, test),
    }
    strength::save_records(&all)
}

fn tests_so_far(_: Nothing) -> Result<Value, String> {
    let tests = strength::load_records();
    Ok(json!({ "tests": tests.iter().map(record_json).collect::<Vec<_>>() }))
}

fn recorded(started: i64) -> Result<TestRecord, String> {
    strength::load_records()
        .into_iter()
        .find(|test| test.started == started)
        .ok_or_else(|| format!("no test was started at {started}"))
}

fn delete_test(input: DeleteTest) -> Result<Value, String> {
    let test = record_json(&recorded(input.started)?);
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_delete", &test));
    }
    let mut all = strength::load_records();
    all.retain(|other| other.started != input.started);
    strength::save_records(&all)?;
    Ok(json!({ "done": true, "deleted": test }))
}

fn use_network(input: UseNetwork) -> Result<Value, String> {
    let engine = ateed_engine()?;
    let confirmed = input.confirm == Some(true);
    if let Some(name) = input.tuning {
        if input.test.is_some() || input.earlier.is_some() {
            return Err("give only one of test, tuning and earlier".to_owned());
        }
        let workshop = workshop();
        let drill = find_drill(&workshop, &name)?;
        let network = drill
            .network(&workshop)
            .ok_or_else(|| format!("'{name}' has not led to a stronger network"))?;
        if !confirmed {
            return Ok(unconfirmed("would_use", &drill_json(&workshop, &drill)));
        }
        strength::use_network(&engine, &network)?;
        return Ok(json!({ "done": true, "uses": network, "engine": engine }));
    }
    match (input.test, input.earlier == Some(true)) {
        (Some(started), false) => {
            let test = recorded(started)?;
            let network = test
                .network
                .as_deref()
                .ok_or("this test was not played with the network of a run")?;
            // The first network cannot be a loss: without one the engine does not play at all.
            let offered = test.tally.is_certain_gain()
                || matches!(engine_check::check(&engine), EngineHealth::Failed(_));
            if !offered {
                return Err(
                    "the gain of this network is not larger than the margin of error".to_owned(),
                );
            }
            if !confirmed {
                return Ok(unconfirmed("would_use", &record_json(&test)));
            }
            strength::use_network(&engine, network)?;
            Ok(json!({ "done": true, "uses": test.candidate, "engine": engine }))
        }
        (None, true) => {
            if !strength::has_earlier_network(&engine) {
                return Err("there is no earlier network".to_owned());
            }
            if !confirmed {
                return Ok(unconfirmed(
                    "would_use",
                    &"the network that was used before".into(),
                ));
            }
            strength::go_back(&engine)?;
            Ok(json!({ "done": true, "uses": "the earlier network", "engine": engine }))
        }
        _ => Err("give a test, a tuning or \"earlier\": true".to_owned()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::agent::tool;
    use crate::app_core::storage::test_support::{KNIGHTS, engine};
    use crate::app_core::training::test_support::{fake_trainer, saved_run};

    /// An empty file of the right size in the place of the first training data.
    fn first_data(workshop: &Workshop) {
        let first = &updater::corpus::STAGES[0][0];
        let file = first.path(&workshop.data_folder());
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("the data folder");
        std::fs::File::create(file)
            .and_then(|file| file.set_len(first.size))
            .expect("a file");
    }

    #[test]
    fn runs_are_shown_with_their_networks() {
        saved_run(&workshop(), "first", &[0.5, 0.4], 10);
        let found = call("app.develop.training", json!({}));
        assert_eq!(found["runs"][0]["status"], "Stopped");
        assert_eq!(found["runs"][0]["superbatches_done"], 2);
        let one = json!({ "run": "first" });
        let run = call("app.develop.training", one.clone());
        assert_eq!(run["history"].as_array().map(Vec::len), Some(2));
        let networks = call("app.develop.networks", one);
        assert!(
            !networks["networks"]
                .as_array()
                .expect("networks")
                .is_empty()
        );
    }

    #[test]
    fn a_run_starts_only_when_it_is_meant_and_possible() {
        saved_run(&workshop(), "first", &[0.5], 10);
        for (input, reason) in [
            (json!({ "run": "first", "superbatches": 5 }), "already"),
            (json!({ "run": "second" }), "no run 'second'"),
            (json!({ "run": "first" }), "trainer was not found"),
        ] {
            let error = refused("app.develop.start", input);
            assert!(error.contains(reason), "{error}");
        }
        let idle = json!({ "run": "first" });
        assert!(refused("app.develop.stop", idle).contains("not training"));
    }

    fn run_until(done: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..400 {
            let input = json!({ "run": "night" });
            let run = tool("app.develop.training").expect("a tool");
            if let Ok(run) = (run.run)(&input)
                && done(&run)
            {
                return run;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the run did not get there");
    }

    #[test]
    fn a_second_request_to_stop_does_not_reach_the_trainer_unasked() {
        let workshop = workshop();
        fake_trainer(&workshop);
        let first = &updater::corpus::STAGES[0][0];
        let file = first.path(&workshop.data_folder());
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("the data folder");
        // Empty, but of the right length.
        std::fs::File::create(file)
            .and_then(|file| file.set_len(first.size))
            .expect("a file");

        let new = json!({ "run": "night", "superbatches": 99 });
        assert_eq!(call("app.develop.start", new)["continued"], false);
        run_until(|run| run["superbatches_done"] == 2);
        let stop = json!({ "run": "night" });
        let mut abort = stop.clone();
        abort["abort"] = true.into();
        assert!(refused("app.develop.stop", abort.clone()).contains("first"));
        // The trainer is asked again before it has ended, however busy the computer is.
        let hold = workshop.runs_folder().join("night/hold");
        std::fs::write(&hold, "").expect("a file");
        assert_eq!(call("app.develop.stop", stop.clone())["saves"], true);
        let again = call("app.develop.stop", stop.clone());
        assert!(
            again["note"]
                .as_str()
                .is_some_and(|note| note.contains("already"))
        );
        assert_eq!(call("app.develop.stop", abort)["done"], false);
        std::fs::remove_file(hold).expect("the file");
        let run = run_until(|run| run["status"] == "Stopped");
        assert_eq!(run["superbatches_done"], 3, "it saved before it ended");

        assert_eq!(call("app.develop.start", stop.clone())["continued"], true);
        run_until(|run| run["superbatches_done"].as_u64() > Some(3));
        assert_eq!(
            call("app.develop.stop", stop)["saves"],
            true,
            "a new request"
        );
        run_until(|run| run["status"] == "Stopped");
    }

    #[test]
    fn fine_tuning_begins_stops_goes_on_and_gives_a_network() {
        use crate::app_core::drill::test_support::saved_drill;
        let workshop = workshop();
        fake_trainer(&workshop);
        first_data(&workshop);
        saved_run(&workshop, "one", &[0.5, 0.4], 2);
        let ateed = engine("mujrim-ateed", KNIGHTS);
        engine("alpha", KNIGHTS);

        let just = json!({ "name": "first" });
        assert!(refused("app.develop.tune", just.clone()).contains("no 'first'"));
        let nobody = json!({ "name": "first", "run": "one" });
        assert!(refused("app.develop.tune", nobody).contains("learn from"));
        let wish = json!({ "name": "first", "run": "one", "teachers": ["alpha"], "games": 100 });
        assert_eq!(call("app.develop.tune", wish.clone())["superbatch"], 2);
        let until = |wanted: &str| {
            for _ in 0..400 {
                let now = call("app.develop.tuning", just.clone());
                if now["status"] == wanted && now["of"] != 0 {
                    return now;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            panic!("it is never {wanted}");
        };
        until("Running");
        assert!(refused("app.develop.start", json!({ "run": "one" })).contains("one network"));
        call("app.develop.stop_tuning", just.clone());
        until("Stopped");
        assert!(refused("app.develop.tune", wish).contains("begun already"));
        let take = json!({ "tuning": "first", "confirm": true });
        assert!(refused("app.develop.use_network", take).contains("stronger"));
        call("app.develop.tune", just.clone());
        assert_eq!(until("Stronger")["match"]["elo"], 11.5);

        // One that was done before, whose network is still there.
        let folder = saved_drill(&workshop, "done", &["plan", "findings", "exam"]);
        let verdict = r#"{"accepted":true,"network":"gendata/drills/done/new.nnue"}"#;
        std::fs::write(folder.join("verdict.json"), verdict).expect("a verdict");
        std::fs::write(folder.join("new.nnue"), "new").expect("a network");
        let done = call("app.develop.tuning", json!({ "name": "done" }));
        assert_eq!(done["weak_spots"][0]["positions_of"], "Full boards");
        let mut take = json!({ "tuning": "done" });
        assert_eq!(call("app.develop.use_network", take.clone())["done"], false);
        take["confirm"] = true.into();
        call("app.develop.use_network", take);
        let place = ateed.with_file_name("nnue").join(training::NETWORK);
        assert_eq!(std::fs::read_to_string(place).expect("in use"), "new");
    }

    /// The trainer takes a moment to write its plan, and nothing lists the work before that.
    #[test]
    #[cfg(unix)]
    fn what_was_started_is_listed_at_once() {
        use crate::app_core::training::test_support::install;
        let workshop = workshop();
        let slow = r#"sleep 0.7; echo '{"superbatches":3,"batch_size":1,"batches_per_superbatch":1}' > "$2/plan.json"; sleep 1"#;
        install(&workshop, slow);
        first_data(&workshop);
        call(
            "app.develop.start",
            json!({ "run": "slow", "superbatches": 3 }),
        );
        let runs = call("app.develop.training", json!({}));
        assert!(runs.to_string().contains("slow"), "{runs}");

        let workshop = Workshop::at(workshop.root().join("another"));
        install(&workshop, "echo 'no usable GPU' >&2; exit 1");
        workshop.start("one", 3).expect("it starts");
        let why = workshop.until_planned(&training::place("one"));
        assert!(why.expect_err("it ended").contains("no usable GPU"));
    }

    #[test]
    fn a_strength_test_is_played_kept_and_deleted() {
        engine("alpha", KNIGHTS);
        engine("beta", KNIGHTS);
        let played = call(
            "app.develop.test",
            json!({ "candidate": "alpha", "reference": "beta", "pairs": 1 }),
        );
        assert_eq!((&played["games"], &played["draws"]), (&json!(2), &json!(2)));
        let list = call("app.develop.tests", json!({}));
        assert_eq!(list["tests"], json!([played]));
        let started = &played["started"];
        let asked = call("app.develop.delete_test", json!({ "started": started }));
        assert_eq!(asked["done"], false);
        let sure = json!({ "started": started, "confirm": true });
        call("app.develop.delete_test", sure);
        assert_eq!(call("app.develop.tests", json!({}))["tests"], json!([]));
    }

    #[test]
    fn only_a_network_that_gained_can_be_used() {
        let ateed = engine("mujrim-ateed", KNIGHTS);
        let network = storage::data_dir().join("tested.nnue");
        std::fs::create_dir_all(storage::data_dir()).expect("a folder");
        std::fs::write(&network, "new").expect("a network");
        let record = |started, wins, losses| TestRecord {
            started,
            candidate: "new one".to_owned(),
            reference: "old one".to_owned(),
            time_control: String::new(),
            planned: 100,
            tally: Tally {
                wins,
                draws: 10,
                losses,
            },
            error: None,
            network: Some(network.clone()),
        };
        strength::save_records(&[record(1, 80, 10), record(2, 45, 45)]).expect("saved");
        let back = json!({ "earlier": true });
        assert!(refused("app.develop.use_network", back).contains("no earlier"));
        let error = refused(
            "app.develop.use_network",
            json!({ "test": 2, "confirm": true }),
        );
        assert!(error.contains("margin"), "{error}");
        let place = ateed.with_file_name("nnue").join(training::NETWORK);
        assert_eq!(
            call("app.develop.use_network", json!({ "test": 1 }))["done"],
            false
        );
        assert!(!place.exists());
        call(
            "app.develop.use_network",
            json!({ "test": 1, "confirm": true }),
        );
        assert_eq!(std::fs::read_to_string(&place).expect("in use"), "new");
        // This engine played before, so it goes back to the network inside it.
        let back = json!({ "earlier": true, "confirm": true });
        assert_eq!(call("app.develop.use_network", back)["done"], true);
        assert!(!place.exists());
    }
}
