//! Which engine `--backend` names, and where it is.

use std::path::{Path, PathBuf};

use mujrim_protocols::{EngineOptions, EngineSession, ProtocolKind, catalog};

/// Every name that `--backend` takes, with the id of the engine in the catalog.
const BACKENDS: &[(&str, &str)] = &[
    ("v60", "mujrim-v60"),
    ("universal", "mujrim-v60"),
    ("reckless", "mujrim-v60"),
    ("v10", "mujrim-sf"),
    ("sf", "mujrim-sf"),
    ("stockfish", "mujrim-sf"),
    ("ak", "mujrim-ak"),
    ("akimbo", "mujrim-ak"),
    ("viri", "mujrim-viri"),
    ("viridithas", "mujrim-viri"),
    ("obs", "mujrim-obs"),
    ("obsidian", "mujrim-obs"),
    ("plenty", "mujrim-plenty"),
    ("plentychess", "mujrim-plenty"),
    ("ateed", "mujrim-ateed"),
    ("hce", "mujrim-hce"),
    ("mujrim-hce", "mujrim-hce"),
    // Programs of other authors that we have no engine for.
    ("ethereal", "ethereal"),
    ("lc0", "lc0"),
];

pub const DEFAULT: &str = "v60";

pub fn names() -> impl Iterator<Item = &'static str> {
    BACKENDS.iter().map(|(name, _)| *name)
}

fn engine_id(name: &str) -> &str {
    BACKENDS
        .iter()
        .find(|(known, _)| *known == name)
        .map_or(name, |(_, id)| id)
}

/// An engine as a program with its arguments.
#[derive(Debug, PartialEq, Eq)]
pub struct Backend {
    program: PathBuf,
    arguments: Vec<String>,
}

impl Backend {
    /// The engine of that name near this program or the folder it was started in, or the one at
    /// `path`.
    pub fn find(name: &str, path: Option<&Path>) -> Result<Self, String> {
        let here = std::env::current_exe()
            .map_err(|error| format!("failed to locate this program: {error}"))?;
        let folder = std::env::current_dir()
            .map_err(|error| format!("failed to locate the current folder: {error}"))?;
        let id = engine_id(name);
        let program = match path {
            Some(path) => path.to_path_buf(),
            None => catalog::discover_engine(id, &here, &folder, None)?,
        };
        // Handing over to itself would never end.
        if same_file(&program, &here) {
            return Err(format!("{} is this program, not an engine", here.display()));
        }
        if id == "lc0" {
            let launch =
                mujrim_protocols::plan_launch(&program, mujrim_protocols::detect_device_kind());
            return Ok(Self {
                arguments: launch.argv(),
                program: launch.binary,
            });
        }
        Ok(Self {
            program,
            arguments: Vec::new(),
        })
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn arguments(&self) -> &[String] {
        &self.arguments
    }

    /// Lets the engine take the place of this program.
    pub fn hand_over(&self) -> Result<(), String> {
        let status = mujrim_protocols::hand_over(&self.program, &self.arguments)?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{} ended with {status}", self.program.display()))
        }
    }

    /// Starts the engine beside this program.
    pub fn start(&self, hash_mb: usize, threads: usize) -> Result<EngineSession, String> {
        let mut engine =
            EngineSession::spawn_with_args(&self.program, &self.arguments, ProtocolKind::Uci)?;
        engine.configure(&EngineOptions {
            hash_mb: Some(hash_mb),
            threads: Some(threads),
            ..EngineOptions::default()
        })?;
        Ok(engine)
    }
}

fn same_file(first: &Path, second: &Path) -> bool {
    match (std::fs::canonicalize(first), std::fs::canonicalize(second)) {
        (Ok(first), Ok(second)) => first == second,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_leads_to_an_engine_of_the_catalog() {
        for (name, id) in BACKENDS {
            assert!(
                catalog::BUNDLED_ENGINES
                    .iter()
                    .any(|(known, _)| known == id),
                "{name}"
            );
        }
        assert_eq!(engine_id(DEFAULT), catalog::DEFAULT_MUJRIM_ENGINE_ID);
    }

    #[test]
    fn every_engine_of_ours_has_a_name() {
        for (id, _) in catalog::BUNDLED_ENGINES {
            if catalog::is_mujrim_product(id) {
                assert!(BACKENDS.iter().any(|(_, known)| known == id), "{id}");
            }
        }
    }

    #[test]
    fn a_path_is_taken_as_it_is_unless_it_is_this_program() {
        let path = Path::new("/engines/mine");
        let backend = Backend::find("v60", Some(path)).unwrap();
        assert_eq!(backend.program(), path);
        assert!(backend.arguments().is_empty());

        let here = std::env::current_exe().unwrap();
        let error = Backend::find("v60", Some(&here)).unwrap_err();
        assert!(error.contains("is this program"), "{error}");
    }
}
