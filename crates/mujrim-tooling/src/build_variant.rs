use crate::action::ToolAction;
use crate::process::run;

const BUILD_ENV: &[(&str, &str)] = &[("CARGO_BUILD_JOBS", "1")];

/// What to build: everything, or one engine.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildVariant {
    Full,
    Akimbo,
    Stockfish,
    #[value(alias = "reckless")]
    V60,
    Viridithas,
    Obsidian,
    #[value(alias = "plentychess", alias = "plenty")]
    PlentyChess,
    Ateed,
    Hce,
    List,
}

#[derive(Debug)]
pub struct BuildVariantAction {
    pub variant: BuildVariant,
}

impl ToolAction for BuildVariantAction {
    fn run(&self) -> Result<(), String> {
        if self.variant == BuildVariant::List {
            println!("build variants: {}", names().join(", "));
            return Ok(());
        }
        let mut arguments = vec!["build", "--release"];
        arguments.extend(
            package(self.variant)
                .into_iter()
                .flat_map(|name| ["-p", name]),
        );
        run("cargo", &arguments, BUILD_ENV)
    }
}

pub fn names() -> Vec<String> {
    use clap::ValueEnum;
    BuildVariant::value_variants()
        .iter()
        .filter(|variant| **variant != BuildVariant::List)
        .filter_map(ValueEnum::to_possible_value)
        .map(|value| value.get_name().to_owned())
        .collect()
}

/// The crate of an engine. None stands for the whole workspace.
fn package(variant: BuildVariant) -> Option<&'static str> {
    Some(match variant {
        BuildVariant::Akimbo => "mujrim-akimbo",
        BuildVariant::Stockfish => "mujrim-stockfish",
        BuildVariant::V60 => "mujrim-reckless",
        BuildVariant::Viridithas => "mujrim-viridithas",
        BuildVariant::Obsidian => "mujrim-obsidian",
        BuildVariant::PlentyChess => "mujrim-plentychess",
        BuildVariant::Ateed => "mujrim-ateed",
        BuildVariant::Hce => "mujrim-hce",
        BuildVariant::Full | BuildVariant::List => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn every_dedicated_engine_can_be_built_alone() {
        let script = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/build-engine-variants.sh"
        ));
        let packages: Vec<_> = BuildVariant::value_variants()
            .iter()
            .filter_map(|&variant| package(variant))
            .collect();
        for name in &packages {
            assert!(script.contains(&format!("-p {name}")), "{name}");
        }
        assert_eq!(script.matches("-p mujrim-").count(), packages.len());
    }

    #[test]
    fn old_names_still_work() {
        for (name, variant) in [
            ("reckless", BuildVariant::V60),
            ("plenty", BuildVariant::PlentyChess),
        ] {
            assert_eq!(BuildVariant::from_str(name, true), Ok(variant));
        }
        assert!(!names().contains(&"list".to_owned()));
    }
}
