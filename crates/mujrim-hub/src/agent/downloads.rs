//! Engines, endgame tables and networks from the internet.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};
use updater::engines::{self, Engine, Outcome};
use updater::nnue::{self, NetStatus};
use updater::syzygy::{self, SyzygyPieceSet};

use super::input::{Nothing, choice, input, tool};
use super::{Tool, progress, unconfirmed};
use crate::app_core::engine_check::{self, EngineHealth};
use crate::app_core::storage;

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.downloads.status",
        Nothing,
        status,
        "Tell which engines, endgame tables and networks are here and which can be downloaded.",
    ),
    tool!(
        "app.downloads.start",
        Start,
        start,
        "Download an engine, endgame tables or the networks. Files that are here are left alone, \
         and the same call continues a download that was interrupted. Without \"confirm\": true it only \
         returns what would be downloaded. Progress is written to the standard error.",
    ),
    tool!(
        "app.downloads.remove",
        Remove,
        remove,
        "Remove an engine that app.downloads.start has downloaded. Without `confirm` it only \
         tells which file would go.",
    ),
];

input!(Remove {
    /// Name of the engine.
    engine: String,
    /// Has to be true for the engine to be removed.
    confirm: Option<bool>,
});

choice!(What {
    Tables = "tables",
    Networks = "networks",
    Engine = "engine",
});

choice!(Pieces {
    Five = "up_to_5",
    Six = "up_to_6",
});

input!(Start {
    /// What to download.
    what: What,
    /// Pieces in the endgame tables: about 1 GB up to 5, about 150 GB up to 6. Default: up_to_5.
    pieces: Option<Pieces>,
    /// Name of the engine, as app.downloads.status gives it.
    engine: Option<String>,
    /// Has to be true for the download to start.
    confirm: Option<bool>,
});

/// Outside of an installed app the folders are those of the current directory, so the answer has to
/// name them in full.
fn whole(folder: PathBuf) -> PathBuf {
    std::path::absolute(&folder).unwrap_or(folder)
}

const fn status_name(status: NetStatus) -> &'static str {
    match status {
        NetStatus::Missing => "missing",
        NetStatus::Current => "current",
        NetStatus::UpdateAvailable => "update_available",
    }
}

fn status(_: Nothing) -> Result<Value, String> {
    let tables = whole(syzygy::default_syzygy_path());
    let (results, distances) = syzygy::check_installed(&tables);
    let networks = whole(nnue::default_nnue_path());
    let list = nnue::check_installed(&networks)
        .into_iter()
        .map(|(network, status)| {
            json!({
                "id": network.id,
                "name": network.name,
                "engine": network.engine,
                "file": network.filename,
                "bytes": network.approx_size,
                "status": status_name(status),
            })
        })
        .collect::<Vec<_>>();
    let engines = storage::downloaded_engines();
    let programs = engines::offered()
        .map(|engine| {
            json!({
                "name": engine.name,
                "from": format!("https://github.com/{}", engine.repository),
                "licence": engine.licence,
                "megabytes": engine.megabytes,
                "release": engine.installed(&engines).map(|known| known.release),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "engines": { "folder": engines, "list": programs },
        "tables": {
            "folder": tables,
            "result_files": results,
            "distance_files": distances,
            "bytes": syzygy::disk_usage(&tables),
            "tables_up_to_5": syzygy::table_names(SyzygyPieceSet::Standard).len(),
            "tables_up_to_6": syzygy::table_names(SyzygyPieceSet::Extended).len(),
        },
        "networks": {
            "folder": networks,
            "bytes": nnue::disk_usage(&networks),
            "list": list,
        },
    }))
}

fn start(input: Start) -> Result<Value, String> {
    let confirmed = input.confirm == Some(true);
    if input.engine.is_some() && !matches!(input.what, What::Engine) {
        return Err("field 'engine': it goes with \"what\": \"engine\"".to_owned());
    }
    match input.what {
        What::Tables => {
            let pieces = match input.pieces {
                Some(Pieces::Six) => SyzygyPieceSet::Extended,
                _ => SyzygyPieceSet::Standard,
            };
            tables(pieces, confirmed)
        }
        What::Networks | What::Engine if input.pieces.is_some() => {
            Err("field 'pieces': it is for endgame tables".to_owned())
        }
        What::Networks => networks(confirmed),
        What::Engine => program(&input.engine.unwrap_or_default(), confirmed),
    }
}

fn offered(name: &str) -> Result<&'static Engine, String> {
    engines::named(name)
        .filter(|engine| engines::offered().any(|known| known.name == engine.name))
        .ok_or_else(|| {
            let names = engines::offered().map(|engine| engine.name);
            let names = names.collect::<Vec<_>>().join(", ");
            format!("field 'engine': '{name}' is none of those for this computer: {names}")
        })
}

fn program(name: &str, confirmed: bool) -> Result<Value, String> {
    let engine = offered(name)?;
    let folder = storage::downloaded_engines();
    if !confirmed {
        let plan = json!({
            "engine": engine.name,
            "from": format!("https://github.com/{}", engine.repository),
            "megabytes": engine.megabytes,
            "folder": folder,
        });
        return Ok(unconfirmed("would_download", &plan));
    }
    let tell = |bytes: u64, of: Option<u64>| {
        progress(&json!({ "name": engine.name, "bytes": bytes, "of": of }));
    };
    let (new, known) = match engine.fetch(&folder, tell, &AtomicBool::new(false)) {
        Ok(Outcome::Current(known)) => (false, known),
        Ok(Outcome::Fetched(known)) => (true, known),
        Err(error) => return Err(error.to_string()),
    };
    let program = engine.program(&folder);
    let health = engine_check::check(&program);
    Ok(json!({
        "done": true,
        "new": new,
        "release": known.release,
        "file": program,
        "works": matches!(health, EngineHealth::Ready(_)),
        "check": health.text(),
    }))
}

fn remove(input: Remove) -> Result<Value, String> {
    let engine = offered(&input.engine)?;
    let folder = storage::downloaded_engines();
    if engine.installed(&folder).is_none() {
        return Err(format!(
            "field 'engine': {} was not downloaded",
            engine.name
        ));
    }
    if input.confirm != Some(true) {
        let plan = json!({ "file": engine.program(&folder) });
        return Ok(unconfirmed("would_remove", &plan));
    }
    Ok(json!({ "done": engine.remove(&folder)? }))
}

fn tables(pieces: SyzygyPieceSet, confirmed: bool) -> Result<Value, String> {
    let folder = whole(syzygy::default_syzygy_path());
    if !confirmed {
        let plan = json!({ "tables": pieces.to_string(), "folder": folder });
        return Ok(unconfirmed("would_download", &plan));
    }
    let tell = |file: usize, of: usize, name: &str, status: syzygy::DownloadStatus| {
        progress(&json!({
            "file": file, "of": of, "name": name, "status": format!("{status:?}"),
        }));
    };
    let sum = syzygy::download_tables_until(
        &folder,
        pieces,
        Some(Box::new(tell)),
        &AtomicBool::new(false),
    )?;
    Ok(json!({
        "done": sum.failed == 0,
        "folder": folder,
        "downloaded": sum.downloaded,
        "here_already": sum.skipped,
        "failed": sum.failed,
    }))
}

fn networks(confirmed: bool) -> Result<Value, String> {
    let folder = whole(nnue::default_nnue_path());
    if !confirmed {
        let missing = nnue::check_installed(&folder)
            .into_iter()
            .filter(|(_, status)| *status != NetStatus::Current)
            .map(|(network, _)| network)
            .collect::<Vec<_>>();
        let plan = json!({
            "networks": missing.iter().map(|network| network.name).collect::<Vec<_>>(),
            "bytes": missing.iter().map(|network| network.approx_size).sum::<u64>(),
            "folder": folder,
        });
        return Ok(unconfirmed("would_download", &plan));
    }
    let tell = |name: &str, status: nnue::DownloadStatus| {
        progress(&json!({ "name": name, "status": format!("{status:?}") }));
    };
    let sum = nnue::download_all_until(&folder, Some(Box::new(tell)), &AtomicBool::new(false))?;
    Ok(json!({
        "done": sum.failed == 0,
        "folder": folder,
        "downloaded": sum.downloaded,
        "here_already": sum.skipped,
        "failed": sum.failed,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};

    #[test]
    fn a_download_says_what_it_would_fetch_and_waits() {
        let tables = json!({ "what": "tables", "pieces": "up_to_6" });
        let plan = call("app.downloads.start", tables);
        assert_eq!(plan["done"], false);
        assert!(
            plan["would_download"]["tables"]
                .to_string()
                .contains("150 GB")
        );
        let plan = call("app.downloads.start", json!({ "what": "networks" }));
        assert!(plan["would_download"]["bytes"].is_u64());
        let mixed = json!({ "what": "networks", "pieces": "up_to_5" });
        assert!(refused("app.downloads.start", mixed).contains("'pieces'"));
    }

    #[test]
    fn an_engine_is_named_before_it_is_fetched() {
        let plan = call(
            "app.downloads.start",
            json!({ "what": "engine", "engine": "stockfish" }),
        );
        let plan = &plan["would_download"];
        assert_eq!(plan["engine"], "Stockfish");
        assert_eq!(
            plan["from"],
            "https://github.com/official-stockfish/Stockfish"
        );
        let unknown = json!({ "what": "engine", "engine": "Ada" });
        assert!(refused("app.downloads.start", unknown).contains("Stockfish"));
        let mixed = json!({ "what": "networks", "engine": "Stockfish" });
        assert!(refused("app.downloads.start", mixed).contains("'engine'"));
        let absent = json!({ "engine": "Stockfish", "confirm": true });
        assert!(refused("app.downloads.remove", absent).contains("was not downloaded"));
        let found = call("app.downloads.status", json!({}));
        let first = &found["engines"]["list"][0];
        assert!(first["name"] == "Stockfish" && first["release"].is_null());
    }

    #[test]
    fn every_network_has_its_status() {
        let found = call("app.downloads.status", json!({}));
        let list = found["networks"]["list"].as_array().expect("networks");
        assert_eq!(list.len(), nnue::NETWORKS.len());
        assert!(list.iter().all(|network| network["status"].is_string()));
        for kind in ["tables", "networks"] {
            let folder = found[kind]["folder"].as_str().expect("a folder");
            assert!(std::path::Path::new(folder).is_absolute(), "{folder}");
        }
        assert!(
            found["tables"]["tables_up_to_6"].as_u64() > found["tables"]["tables_up_to_5"].as_u64()
        );
    }
}
