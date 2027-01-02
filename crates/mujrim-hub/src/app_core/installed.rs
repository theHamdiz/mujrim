//! The engines on this computer. Looking for them reads many files, so it is done once, beside
//! the window, and what was found is kept.

use std::path::Path;

use mujrim_protocols::catalog::{DiscoveredEngine, RuntimeCompatibility};

use super::engine::QuickTournamentEngine;
use super::{logic, storage};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Installed {
    /// Those the app knows by name.
    pub bundled: Vec<DiscoveredEngine>,
    /// All of them, in the order in which they are offered.
    pub engines: Vec<QuickTournamentEngine>,
}

impl Installed {
    /// Looks through the engine folders.
    pub fn find() -> Self {
        let mut bundled = storage::bundled_engines();
        for engine in &mut bundled {
            if !mujrim_protocols::is_host_native_binary(&engine.path) {
                engine.compatibility = RuntimeCompatibility::Emulated;
            }
        }
        let engines = logic::find_engines(&storage::engine_dirs(), &bundled);
        Self { bundled, engines }
    }

    /// The engine with this identity, as [`logic::engine_identity_key`] gives it.
    pub fn path_of(&self, id: &str) -> Option<&Path> {
        self.engines
            .iter()
            .find(|engine| logic::engine_identity_key(&engine.path) == id)
            .map(|engine| &*engine.path)
    }
}
