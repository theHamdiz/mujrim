//! Opponents on Lichess and Chess.com: their games, their weak spots and what to play.

use std::sync::atomic::AtomicBool;

use mujrim_study::scouting::{PlayerGame, Record, Speed};
use mujrim_study::weak_spots::Example;
use serde_json::{Value, json};
use updater::games::{Hosts, Site};

use super::input::{Nothing, choice, input, tool};
use super::{Tool, engines, open_library, progress, unconfirmed};
use crate::app_core::players::{
    self, Account, Amount, Crew, Exercise, Lesson, Moment, Study, line_text,
};
use crate::app_core::practice;
use crate::app_core::settings::AppSettings;
use crate::app_core::upkeep::{self, Arrival, Found, Games, Learned, LooksAt, Person};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.players.list",
        Nothing,
        list,
        "List the players whose games were fetched from Lichess or Chess.com.",
    ),
    tool!(
        "app.players.fetch",
        Fetch,
        fetch,
        "Fetch the public games of a player from Lichess or Chess.com. Later calls only ask for \
         new games, and what arrived before an interruption is kept. Without \"confirm\": true \
         it only returns what would be fetched. Progress is written to the standard error.",
    ),
    tool!(
        "app.players.report",
        Report,
        report,
        "Return how to beat a player: a plan, lines to play, weak opening moves, the tactics and \
         mates they fall for, and the trades that suit them badly. `lessons_for_them` is what \
         the player should work on: use it for the accounts of the person here.",
    ),
    tool!(
        "app.players.losses",
        Losses,
        losses,
        "Let an engine find the move that lost each of the newest lost games of a player, and \
         the moves that win against it. Reviewed games are kept, so the same call continues an \
         interrupted one. Progress is written to the standard error.",
    ),
    tool!(
        "app.players.watch",
        Watch,
        watch,
        "Keep up with the new games of a player whose games are here, or no longer. The accounts \
         of the person here are kept up with anyway.",
    ),
    tool!(
        "app.players.update",
        Update,
        update,
        "Keep up with the accounts of the person here and the players who are watched: fetch \
         what they have played since, look at the lost games with an engine, put the mistakes of \
         the person among the puzzles that come back, and add the games to the study of lost \
         games. Returns what to work on. Without \"confirm\": true it only returns whose games \
         would be fetched. What was done before an interruption is kept.",
    ),
    tool!(
        "app.players.lessons",
        Nothing,
        lessons,
        "Return what the last update found that the person here should work on.",
    ),
    tool!(
        "app.players.forget",
        Forget,
        forget,
        "Remove a player with the fetched games. Needs \"confirm\": true.",
    ),
];

choice!(Place {
    Lichess = "lichess",
    ChessCom = "chess.com",
});

choice!(HowMany {
    Hundred = "100",
    FiveHundred = "500",
    TwoThousand = "2000",
    All = "all",
});

impl HowMany {
    pub const fn amount(self) -> Amount {
        match self {
            Self::Hundred => Amount::Hundred,
            Self::FiveHundred => Amount::FiveHundred,
            Self::TwoThousand => Amount::TwoThousand,
            Self::All => Amount::All,
        }
    }
}

choice!(Looks {
    Nothing = "nothing",
    NewestLost = "newest losses",
    Lost = "every loss",
    Every = "every game",
});

impl Looks {
    const fn at(self) -> LooksAt {
        match self {
            Self::Nothing => LooksAt::Nothing,
            Self::NewestLost => LooksAt::NewestLost,
            Self::Lost => LooksAt::Lost,
            Self::Every => LooksAt::Every,
        }
    }
}

choice!(Pace {
    Bullet = "bullet",
    Blitz = "blitz",
    Rapid = "rapid",
    Classical = "classical",
    Correspondence = "correspondence",
});

input!(Fetch {
    /// Where they play.
    site: Place,
    /// Their username there.
    name: String,
    /// The newest games, at most this many. Default: 500.
    amount: Option<HowMany>,
    /// Has to be true for the fetch to start.
    confirm: Option<bool>,
});

input!(Report {
    /// Where they play.
    site: Place,
    /// Their username there.
    name: String,
    /// Only games of this speed. Default: all of them.
    speed: Option<Pace>,
});

input!(Losses {
    /// Where they play.
    site: Place,
    /// Their username there.
    name: String,
    /// Only games of this speed. Default: all of them.
    speed: Option<Pace>,
    /// How many lost games to look at. Default: 10.
    games: Option<usize>,
    /// Name, file name or path of the engine. Default: the one of the Analysis screen.
    engine: Option<String>,
});

input!(Watch {
    /// Where they play.
    site: Place,
    /// Their username there.
    name: String,
    /// Whether to keep up with them.
    on: bool,
});

input!(Update {
    /// Name, file name or path of the engine that looks at games. Default: the one of the
    /// Analysis screen.
    engine: Option<String>,
    /// How many of the own games are wanted from each site. Default: as in the options.
    amount: Option<HowMany>,
    /// Which of the own games engines look at. Default: as in the options.
    looks_at: Option<Looks>,
    /// Has to be true for anything to be fetched.
    confirm: Option<bool>,
});

input!(Forget {
    /// Where they play.
    site: Place,
    /// Their username there.
    name: String,
    /// Has to be true for the games to be removed.
    confirm: Option<bool>,
});

pub fn account(site: Place, name: &str) -> Result<Account, String> {
    let site = match site {
        Place::Lichess => Site::Lichess,
        Place::ChessCom => Site::ChessCom,
    };
    Account::new(site, name).map_err(|error| format!("field 'name': {error}"))
}

fn speed(pace: Pace) -> Speed {
    match pace {
        Pace::Bullet => Speed::Bullet,
        Pace::Blitz => Speed::Blitz,
        Pace::Rapid => Speed::Rapid,
        Pace::Classical => Speed::Classical,
        Pace::Correspondence => Speed::Correspondence,
    }
}

fn games_of(account: &Account) -> Result<Vec<PlayerGame>, String> {
    let games = players::read(account);
    if games.is_empty() {
        return Err(format!(
            "there are no games of {} here. Call app.players.fetch first",
            account.name
        ));
    }
    Ok(games)
}

fn list(_: Nothing) -> Result<Value, String> {
    let players = players::list()
        .into_iter()
        .map(|player| {
            json!({
                "site": player.account.site.label(),
                "name": player.account.name,
                "games": player.games,
                "complete": player.complete.is_some(),
                "watched": player.watched,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({ "players": players }))
}

fn fetch(input: Fetch) -> Result<Value, String> {
    let account = account(input.site, &input.name)?;
    let amount = input.amount.map_or_else(Amount::default, HowMany::amount);
    if input.confirm != Some(true) {
        let plan = json!({
            "site": account.site.label(), "name": account.name, "amount": amount.to_string(),
        });
        return Ok(unconfirmed("would_fetch", &plan));
    }
    let stop = AtomicBool::new(false);
    let done = players::fetch(&Hosts::default(), &account, amount, &stop, |games| {
        if games.is_multiple_of(50) {
            progress(&json!({ "games": games }));
        }
    })?;
    Ok(json!({ "done": true, "games": done.games, "new": done.new }))
}

fn watch(input: Watch) -> Result<Value, String> {
    let account = account(input.site, &input.name)?;
    if !players::list().iter().any(|one| one.account.is(&account)) {
        return Err(format!(
            "there are no games of {} here. Call app.players.fetch first",
            account.name
        ));
    }
    players::watch(&account, input.on)?;
    Ok(json!({ "site": account.site.label(), "name": account.name, "watched": input.on }))
}

fn lesson_json(lesson: &Lesson) -> Value {
    let mut told = json!({ "do": lesson.todo, "why": lesson.why });
    match &lesson.next {
        Some(Exercise::Puzzles(theme)) => told["puzzles"] = json!(theme.name()),
        Some(Exercise::Line(moves, _)) => told["line"] = json!(line_text(moves)),
        None => {}
    }
    told
}

fn learned_json(learned: &Learned) -> Value {
    json!({
        "site": learned.account.site.label(),
        "name": learned.account.name,
        "games": learned.games,
        "new": learned.new,
        "looked_at": learned.at,
        "lessons": learned.lessons.iter().map(lesson_json).collect::<Vec<_>>(),
    })
}

fn lessons(_: Nothing) -> Result<Value, String> {
    let learned = upkeep::learned();
    Ok(json!({ "accounts": learned.iter().map(learned_json).collect::<Vec<_>>() }))
}

fn update(input: Update) -> Result<Value, String> {
    let settings = AppSettings::load();
    let own = players::own_accounts(&settings.accounts);
    let mut wanted = settings.upkeep;
    wanted.amount = input.amount.map_or(wanted.amount, HowMany::amount);
    wanted.looks_at = input.looks_at.map_or(wanted.looks_at, Looks::at);
    let usual = settings.last.player_amount;
    let people = upkeep::people(&own, &players::list(), &[], wanted, usual);
    if people.is_empty() {
        return Err(
            "nobody is known here. Set the accounts with app.accounts.write, or watch a player \
             with app.players.watch"
                .to_owned(),
        );
    }
    if input.confirm != Some(true) {
        let names = people.iter().map(|one| {
            let account = &one.account;
            json!({ "site": account.site.label(), "name": account.name, "own": one.own })
        });
        let plan = json!({ "players": names.collect::<Vec<_>>() });
        return Ok(unconfirmed("would_fetch", &plan));
    }
    let tell = |place: usize, arrival: Arrival| {
        let often = matches!(arrival, Arrival::Arriving(games) if !games.is_multiple_of(50));
        if !often {
            let account: &Account = &people[place].account;
            progress(&json!({
                "site": account.site.label(),
                "name": account.name,
                "doing": arrival.to_string(),
            }));
        }
    };
    let stop = AtomicBool::new(false);
    let arrived = upkeep::fetch_all(&Hosts::default(), &people, &stop, &tell);
    let (mut results, mut done) = (Vec::new(), Vec::new());
    for (person, games) in people.iter().zip(arrived) {
        match games {
            Some(Ok(games)) => done.push((person, games)),
            Some(Err(error)) => {
                results.push(json!({ "name": person.account.name, "error": error }));
            }
            None => {}
        }
    }
    for (person, games) in &done {
        into_library(person, games)?;
    }
    let (persons, games): (Vec<_>, Vec<_>) = done.into_iter().unzip();
    let (found, problem) = if wanted.looks_at == LooksAt::Nothing {
        (vec![Found::default(); games.len()], None)
    } else {
        look_at_games(input.engine, &games, &stop)?
    };
    for ((person, games), found) in persons.into_iter().zip(&games).zip(&found) {
        results.push(brought_in(person, games, found)?);
    }
    let mut told = json!({ "done": true, "players": results });
    if let Some(problem) = problem {
        told["engine_problem"] = json!(problem);
    }
    Ok(told)
}

fn look_at_games(
    engine: Option<String>,
    games: &[Games],
    stop: &AtomicBool,
) -> Result<(Vec<Found>, Option<String>), String> {
    let analyst = engines::analysts(engine.map(|name| vec![name]))?
        .into_iter()
        .next()
        .ok_or("no engine is installed")?;
    let start = || players::start_one_of_many(&analyst.path);
    let crew = Crew::new(&analyst.name, &start);
    Ok(upkeep::look_at_games(games, &crew, stop, |done, of| {
        progress(&json!({ "looked_at": done, "of": of }));
    }))
}

fn into_library(person: &Person, games: &Games) -> Result<(), String> {
    if !person.own || games.fetched.new == 0 {
        return Ok(());
    }
    let mut library = open_library()?;
    for part in players::for_library(&person.account, games.fetched.arrived) {
        library.import_pgn_text(&part)?;
    }
    Ok(())
}

/// Puts what the engines found where the window puts it.
fn brought_in(person: &Person, games: &Games, found: &Found) -> Result<Value, String> {
    let mut told = learned_json(&games.learned);
    if person.own {
        told["new_puzzles"] = json!(practice::collection()?.add_all(found.puzzles())?);
        if games.fetched.games > 0 {
            upkeep::conclude(games, found, true)?;
        }
    }
    let chapters = found.chapters.clone();
    upkeep::add_to_study(&mut open_library()?, &person.account.name, chapters)?;
    Ok(told)
}

fn forget(input: Forget) -> Result<Value, String> {
    let account = account(input.site, &input.name)?;
    if input.confirm != Some(true) {
        let plan = json!({ "site": account.site.label(), "name": account.name });
        return Ok(unconfirmed("would_remove", &plan));
    }
    players::forget(&account)?;
    Ok(json!({ "done": true }))
}

pub fn record_json(record: Record) -> Value {
    json!({
        "games": record.games(),
        "wins": record.wins,
        "draws": record.draws,
        "losses": record.losses,
        "score": record.score().map(|score| (score * 1000.0).round() / 1000.0),
    })
}

fn examples_json(study: &Study, examples: &[Example]) -> Vec<Value> {
    let places = examples.iter().take(5);
    places
        .map(|one| json!({ "game": study.games[one.game].id, "ply": one.ply + 1 }))
        .collect()
}

fn report(input: Report) -> Result<Value, String> {
    let account = account(input.site, &input.name)?;
    let study = players::study(&games_of(&account)?, input.speed.map(speed));
    let lines = |place: usize| {
        let lines = study.lines[place].iter().map(|line| {
            json!({
                "line": line_text(&line.moves),
                "uci": line.moves,
                "opening": line.name,
                "results_against_them": record_json(line.record),
                "likely": line.likely,
            })
        });
        lines.collect::<Vec<_>>()
    };
    let slips = |place: usize| {
        let slips = study.slips[place].iter().map(|slip| {
            json!({
                "line": line_text(&slip.moves),
                "uci": slip.moves,
                "opening": slip.name,
                "best_reply": slip.reply,
                "times": slip.times,
                "of": slip.of,
                "others_score": slip.scores,
                "best_move_scores": slip.best,
            })
        });
        slips.collect::<Vec<_>>()
    };
    let spots = &study.spots;
    Ok(json!({
        "name": account.name,
        "results": record_json(study.report.all),
        "with_white": record_json(study.report.white),
        "with_black": record_json(study.report.black),
        "plan": study.plan().iter().map(|step| {
            json!({ "do": step.todo, "why": step.why })
        }).collect::<Vec<_>>(),
        "lessons_for_them": study.lessons().iter().map(lesson_json).collect::<Vec<_>>(),
        "play_with_white": { "lines": lines(0), "weak_moves": slips(0) },
        "play_with_black": { "lines": lines(1), "weak_moves": slips(1) },
        "lost_games": spots.lost,
        "tactics": spots.motifs.iter().map(|one| json!({
            "name": one.what.label(), "games": one.examples.len(), "advice": one.what.plan(),
            "examples": examples_json(&study, &one.examples),
        })).collect::<Vec<_>>(),
        "mates": spots.mates.iter().map(|one| json!({
            "name": one.what.label(), "games": one.examples.len(), "advice": one.what.plan(),
            "examples": examples_json(&study, &one.examples),
        })).collect::<Vec<_>>(),
        "trades": spots.trades.iter().map(|one| json!({
            "name": one.trade.label(), "advice": one.trade.plan(one.they_suffer()),
            "with": record_json(one.with), "without": record_json(one.without),
        })).collect::<Vec<_>>(),
        "openings": study.report.openings.iter().take(20).map(|one| json!({
            "name": one.name, "white": one.white, "results": record_json(one.record),
        })).collect::<Vec<_>>(),
        "stands_out": study.report.findings.iter().map(|one| {
            json!({ "good_for_them": one.good, "text": one.text })
        }).collect::<Vec<_>>(),
    }))
}

fn moment_json(games: &[PlayerGame], moment: &Moment) -> Value {
    json!({
        "game": games[moment.game].id,
        "ply": moment.ply + 1,
        "mistake": moment.mistake,
        "better": moment.better,
        "position_after": moment.fen,
        "wins": moment.answer_text,
        "tactic": moment.motif.map(|motif| motif.label()),
        "cost": (moment.cost * 100.0).round() / 100.0,
    })
}

fn losses(input: Losses) -> Result<Value, String> {
    const USUAL: usize = 10;
    let account = account(input.site, &input.name)?;
    let games = players::study(&games_of(&account)?, input.speed.map(speed)).games;
    let analyst = engines::analysts(input.engine.map(|name| vec![name]))?
        .into_iter()
        .next()
        .ok_or("no engine is installed")?;
    let start = || players::start_one_of_many(&analyst.path);
    let lost = players::newest_lost(&games, input.games.unwrap_or(USUAL));
    let mut done = 0;
    let mut found = Vec::new();
    players::moments(
        &lost,
        &Crew::new(&analyst.name, &start),
        &AtomicBool::new(false),
        |_, moment| {
            done += 1;
            progress(&json!({ "games": done }));
            found.extend(moment);
        },
    )?;
    found.sort_by_key(|moment| moment.game);
    Ok(json!({
        "losing_moves": found.iter().map(|one| moment_json(&games, one)).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod tests {
    use crate::agent::tests::{call, refused};
    use crate::app_core::players::tests::{game, keep};
    use serde_json::json;

    #[test]
    fn a_report_says_how_to_beat_a_player() {
        let who = json!({ "site": "lichess", "name": "ada" });
        assert!(refused("app.players.report", who.clone()).contains("app.players.fetch"));
        keep(
            &(0..10)
                .map(|number| game(number, number < 7))
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            call("app.players.list", json!({}))["players"][0]["games"],
            10
        );
        let report = call("app.players.report", who.clone());
        assert_eq!(report["results"]["losses"], 7);
        assert_eq!(report["mates"][0]["name"], "Early mate on f2 or f7");
        assert!(
            report["plan"]
                .as_array()
                .is_some_and(|plan| !plan.is_empty())
        );
        let asked = call("app.players.forget", who);
        assert_eq!(asked["done"], false);
        let sure = json!({ "site": "lichess", "name": "ada", "confirm": true });
        call("app.players.forget", sure);
        assert_eq!(call("app.players.list", json!({}))["players"], json!([]));
    }

    #[test]
    fn an_update_names_whose_games_it_fetches() {
        assert!(refused("app.players.update", json!({})).contains("app.accounts.write"));
        keep(&[game(1, true)]);
        let bo = json!({ "site": "lichess", "name": "Bo", "on": true });
        assert!(refused("app.players.watch", bo).contains("app.players.fetch"));
        let ada = json!({ "site": "lichess", "name": "ada", "on": true });
        assert_eq!(call("app.players.watch", ada)["watched"], true);
        call("app.accounts.write", json!({ "chess_com": "Cy" }));
        let plan = call("app.players.update", json!({}));
        let players = &plan["would_fetch"]["players"];
        assert_eq!(
            (&players[0]["name"], &players[0]["own"]),
            (&json!("Cy"), &json!(true))
        );
        assert_eq!(
            (&players[1]["name"], &players[1]["own"]),
            (&json!("Ada"), &json!(false))
        );
        assert_eq!(
            call("app.players.lessons", json!({}))["accounts"],
            json!([])
        );
    }

    #[test]
    fn a_fetch_waits_for_a_yes_and_checks_the_name() {
        let plan = call(
            "app.players.fetch",
            json!({ "site": "chess.com", "name": "Ada" }),
        );
        assert_eq!(plan["would_fetch"]["amount"], "Last 500 games");
        let wrong = json!({ "site": "lichess", "name": "a/../b c" });
        assert!(refused("app.players.fetch", wrong).contains("'name'"));
    }
}
