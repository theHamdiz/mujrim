//! The engines the app has found: which ones, whether they work, and what can be set.

use std::path::Path;

use mujrim_protocols::UciOptionKind;
use mujrim_study::opening::START_FEN;
use serde_json::{Value, json};

use super::input::{Nothing, input, tool};
use super::{Tool, text_of};
use crate::app_core::engine::{EngineConfig, PlayerConfig, QuickTournamentEngine};
use crate::app_core::engine_check::{self, EngineHealth};
use crate::app_core::installed::Installed;
use crate::app_core::live_analysis::Analyst;
use crate::app_core::personality::Personality;
use crate::app_core::settings::AppSettings;
use crate::app_core::storage;
use crate::app_core::uci_process::{self, ExternalEngineProtocol};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.engines.list",
        Nothing,
        list,
        "List the installed engines with their files, networks and personalities.",
    ),
    tool!(
        "app.engines.check",
        Check,
        check,
        "Start an engine as the app does before a game and let it find a move. Tells what it \
         does differently from what was asked.",
    ),
    tool!(
        "app.engines.options",
        Options,
        options,
        "Return the UCI options an engine offers, with their ranges and default values.",
    ),
];

input!(Check {
    /// Name, file name or path of the engine.
    engine: String,
    /// Hash table in MB. Default: the setting of the app.
    hash_mb: Option<i32>,
    /// Threads. Default: the setting of the app.
    threads: Option<i32>,
    /// Also measure how many positions it looks at in a second. Takes two seconds.
    speed: Option<bool>,
});

input!(Options {
    /// Name, file name or path of the engine.
    engine: String,
});

pub fn roster() -> Vec<QuickTournamentEngine> {
    Installed::find().engines
}

fn file_name(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn find_in(
    roster: &[QuickTournamentEngine],
    wanted: &str,
) -> Result<QuickTournamentEngine, String> {
    let wanted = wanted.trim();
    roster
        .iter()
        .find(|engine| engine.path == Path::new(wanted))
        .or_else(|| {
            roster.iter().find(|engine| {
                engine.name.eq_ignore_ascii_case(wanted)
                    || file_name(&engine.path).eq_ignore_ascii_case(wanted)
            })
        })
        .cloned()
        .ok_or_else(|| {
            let names = roster
                .iter()
                .map(|engine| engine.name.as_str())
                .collect::<Vec<_>>();
            if names.is_empty() {
                let places = storage::engine_dirs()
                    .iter()
                    .map(|place| text_of(place))
                    .collect::<Vec<_>>();
                format!(
                    "no engine is installed. They are looked for in {}",
                    places.join(", ")
                )
            } else {
                format!(
                    "no engine is called '{wanted}'. Installed: {}",
                    names.join(", ")
                )
            }
        })
}

pub fn find(wanted: &str) -> Result<QuickTournamentEngine, String> {
    find_in(&roster(), wanted)
}

/// The settings of the app for engines, with what a call wants differently.
pub fn resources(hash_mb: Option<i32>, threads: Option<i32>) -> EngineConfig {
    let mut config = AppSettings::load().engine;
    config.hash_mb = hash_mb.unwrap_or(config.hash_mb);
    config.threads = threads.unwrap_or(config.threads);
    config.within_limits()
}

/// An engine as a player of a game.
pub fn player(
    engine: &QuickTournamentEngine,
    personality: Option<Personality>,
) -> Result<PlayerConfig, String> {
    let path = text_of(&engine.path);
    if personality.is_some() && !Personality::is_known_to(&path) {
        return Err(format!("{} has no personalities", engine.name));
    }
    Ok(PlayerConfig::External {
        path,
        protocol: ExternalEngineProtocol::Uci,
        personality: personality.unwrap_or_default(),
    })
}

/// The engines for an analysis: the named ones, else those chosen in the app, else the first that
/// works.
pub fn analysts(names: Option<Vec<String>>) -> Result<Vec<Analyst>, String> {
    let roster = roster();
    let as_analyst = |engine: QuickTournamentEngine| Analyst {
        name: engine.name,
        path: engine.path,
    };
    if let Some(names) = names.filter(|names| !names.is_empty()) {
        return names
            .iter()
            .map(|name| find_in(&roster, name).map(as_analyst))
            .collect();
    }
    let chosen = AppSettings::load().analysis_engines;
    let picked = roster
        .iter()
        .filter(|engine| chosen.iter().any(|path| engine.path == Path::new(path)))
        .cloned()
        .map(as_analyst)
        .collect::<Vec<_>>();
    if !picked.is_empty() {
        return Ok(picked);
    }
    roster
        .iter()
        .find(|engine| matches!(engine_check::check(&engine.path), EngineHealth::Ready(_)))
        .cloned()
        .map(|engine| vec![as_analyst(engine)])
        .ok_or_else(|| match roster.is_empty() {
            true => find_in(&roster, "").err().unwrap_or_default(),
            false => "no installed engine works. app.engines.check tells why".to_owned(),
        })
}

fn list(_: Nothing) -> Result<Value, String> {
    let roster = roster();
    let chosen = AppSettings::load().analysis_engines;
    // Each engine has to start to name its network.
    let networks = std::thread::scope(|scope| {
        let asked = roster
            .iter()
            .map(|engine| scope.spawn(|| engine_check::network(&engine.path)))
            .collect::<Vec<_>>();
        asked
            .into_iter()
            .map(|asked| asked.join().unwrap_or_default())
            .collect::<Vec<_>>()
    });
    let engines = roster
        .iter()
        .zip(networks)
        .map(|(engine, (network, file))| {
            let path = text_of(&engine.path);
            let personalities = Personality::is_known_to(&path).then(|| {
                Personality::ALL.map(|one| json!({ "name": one.name(), "about": one.about() }))
            });
            let bytes = file
                .as_ref()
                .and_then(|file| Some(file.metadata().ok()?.len()));
            json!({
                "name": engine.name,
                "id": file_name(&engine.path),
                "protocol": "uci",
                "network": (!network.is_empty()).then_some(network),
                "network_file": file,
                "network_bytes": bytes,
                "personalities": personalities,
                "in_analysis": chosen.contains(&path),
                "path": path,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({ "engines": engines, "folders": storage::engine_dirs() }))
}

fn check(input: Check) -> Result<Value, String> {
    let engine = find(&input.engine)?;
    let facts = match engine_check::check(&engine.path) {
        EngineHealth::Ready(facts) => facts,
        other => {
            return Ok(json!({ "engine": engine.name, "works": false, "text": other.text() }));
        }
    };
    let config = resources(input.hash_mb, input.threads);
    let setup = config.setup_for(&player(&engine, None)?, types::Color::White)?;
    let (works, remarks) = match uci_process::rehearse(&setup, config.ponder, START_FEN) {
        Ok(remarks) => (true, remarks),
        Err(error) => (false, vec![error]),
    };
    let speed = match input.speed {
        Some(true) => Some(engine_check::speed(&engine.path)?),
        _ => None,
    };
    Ok(json!({
        "engine": engine.name,
        "works": works,
        "says": facts.name,
        "ready_in_ms": u64::try_from(facts.took.as_millis()).unwrap_or(u64::MAX),
        "network": facts.network,
        "build": facts.build,
        "hash_mb": config.hash_mb,
        "threads": config.threads,
        "remarks": remarks,
        "positions_per_second": speed,
    }))
}

fn options(input: Options) -> Result<Value, String> {
    let engine = find(&input.engine)?;
    let options = engine_check::options(&engine.path)?
        .into_iter()
        .map(|option| {
            let kind = match option.kind {
                UciOptionKind::Check => "check",
                UciOptionKind::Spin => "spin",
                UciOptionKind::Combo => "combo",
                UciOptionKind::Button => "button",
                UciOptionKind::String => "string",
            };
            json!({
                "name": option.name,
                "type": kind,
                "default": option.default,
                "minimum": option.min,
                "maximum": option.max,
                "choices": option.choices,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({ "engine": engine.name, "options": options }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::storage::test_support::{KNIGHTS, engine};

    #[test]
    fn engines_are_listed_with_their_networks_and_personalities() {
        engine(
            "mujrim-ateed",
            r#"while read -r line; do case "$line" in
uci) echo "option name EvalFile type string default own.nnue"; echo uciok;;
isready) echo readyok;;
quit) exit 0;;
esac; done"#,
        );
        let folder = storage::engine_dirs()[0].join("nnue");
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(folder.join("own.nnue"), [0; 321]).expect("a network");
        let found = call("app.engines.list", json!({}));
        let first = &found["engines"][0];
        assert_eq!(
            (&first["network"], &first["network_bytes"]),
            (&json!("own.nnue"), &json!(321))
        );
        assert_eq!(first["personalities"][1]["name"], "Jinn");
        assert_eq!(first["id"], "mujrim-ateed");
    }

    #[test]
    fn an_engine_is_checked_with_the_settings_of_the_call() {
        let no_table = "echo \"option name Threads type spin default 1 min 1 max 4\"; echo uciok";
        engine("knights", &KNIGHTS.replace("echo uciok", no_table));
        let found = call(
            "app.engines.check",
            json!({ "engine": "knights", "threads": 1, "hash_mb": 32 }),
        );
        assert_eq!(found["works"], true);
        assert_eq!(found["hash_mb"], 32);
        assert!(found["remarks"].to_string().contains("table"), "{found}");
        let error = refused("app.engines.check", json!({ "engine": "bishops" }));
        assert!(
            error.contains("'bishops'") && error.to_lowercase().contains("knights"),
            "{error}"
        );
    }

    #[test]
    fn an_engine_that_does_not_play_is_named_as_such() {
        engine("broken", "exit 1");
        let found = call("app.engines.check", json!({ "engine": "broken" }));
        assert_eq!(found["works"], false);
        assert!(refused("app.engines.options", json!({ "engine": "broken" })).contains("answer"));
    }

    #[test]
    fn options_come_with_their_limits() {
        engine(
            "options",
            r#"while read -r line; do case "$line" in
uci) echo "option name Hash type spin default 16 min 1 max 64"
echo "option name Style type combo default Very calm var Very calm var Wild"; echo uciok;;
isready) echo readyok;;
quit) exit 0;;
esac; done"#,
        );
        let found = call("app.engines.options", json!({ "engine": "options" }));
        assert_eq!(found["options"][0]["maximum"], 64);
        assert_eq!(found["options"][1]["default"], "Very calm");
        assert_eq!(found["options"][1]["choices"], json!(["Very calm", "Wild"]));
    }
}
