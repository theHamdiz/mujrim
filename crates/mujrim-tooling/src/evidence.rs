//! Checks that a pull request which changes how an engine plays comes with enough games to judge it.
//!
//! The text of the request holds the lines that `mujrim-benchmarker duel --evidence` prints, or says
//! for each engine that it counts the same nodes as before.

use std::collections::BTreeSet;
use std::path::PathBuf;

use clap::Args;
use serde::Deserialize;

use crate::action::ToolAction;

/// Games at a fixed number of nodes: they show whether the idea is good.
const GAMES_BY_NODES: u64 = 4_000;
const FEWEST_NODES: u64 = 30_000;
/// Games by time: they show whether it is worth what it costs.
const GAMES_BY_TIME: u64 = 2_000;
const LEAST_TIME_MS: u64 = 100;
/// How much weaker a change that makes an engine simpler could still be, in Elo.
const SIMPLER: f64 = -5.0;

/// Folders of the engines, with the names of their programs.
const ENGINES: [(&str, &str); 8] = [
    ("mujrim-akimbo", "mujrim-ak"),
    ("mujrim-ateed", "mujrim-ateed"),
    ("mujrim-hce", "mujrim-hce"),
    ("mujrim-obsidian", "mujrim-obs"),
    ("mujrim-plentychess", "mujrim-plenty"),
    ("mujrim-reckless", "mujrim-v60"),
    ("mujrim-stockfish", "mujrim-sf"),
    ("mujrim-viridithas", "mujrim-viri"),
];
/// What every engine is built on. A change here should leave all of them as they are.
const SHARED: [&str; 2] = ["mujrim-adapter", "mujrim-position"];

#[derive(Args, Debug)]
pub struct EvidenceAction {
    /// File with the paths that the pull request changes, one on each line.
    #[arg(long)]
    changed: PathBuf,
    /// File with the text of the pull request.
    #[arg(long)]
    text: PathBuf,
}

impl ToolAction for EvidenceAction {
    fn run(&self) -> Result<(), String> {
        let read = |path: &PathBuf| {
            std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
        };
        let missing = missing(&read(&self.changed)?, &read(&self.text)?);
        if missing.is_empty() {
            println!("Nothing is missing.");
            return Ok(());
        }
        for reason in &missing {
            println!("- {reason}");
        }
        Err(
            "this pull request cannot be judged yet. CONTRIBUTING.md says how to test an engine."
                .to_owned(),
        )
    }
}

/// A line that `duel --evidence` printed.
#[derive(Debug, Deserialize)]
struct Match {
    candidate: String,
    /// Pairs of games by the points of the candidate: 0, ½, 1, 1½ and 2.
    pentanomial: [u64; 5],
    nodes_per_move: u64,
    move_time_ms: Option<u64>,
    openings: u64,
}

impl Match {
    fn pairs(&self) -> u64 {
        self.pentanomial.iter().sum()
    }

    fn games(&self) -> u64 {
        2 * self.pairs()
    }

    /// The Elo difference lies between these two with a probability of 95 %.
    fn interval(&self) -> (f64, f64) {
        const CERTAIN: f64 = 1.96;
        let pairs = self.pairs() as f64;
        let points = || {
            self.pentanomial
                .iter()
                .enumerate()
                .map(|(quarter, count)| (quarter as f64 / 4.0, *count as f64))
        };
        let mean = points().map(|(score, count)| score * count).sum::<f64>() / pairs;
        let spread = points()
            .map(|(score, count)| (score - mean).powi(2) * count)
            .sum::<f64>()
            / pairs;
        let margin = CERTAIN * (spread / pairs).sqrt();
        let elo = |score: f64| {
            let score = score.clamp(1e-6, 1.0 - 1e-6);
            400.0 * (score / (1.0 - score)).log10()
        };
        (elo(mean - margin), elo(mean + margin))
    }

    fn is_by_nodes(&self) -> bool {
        self.move_time_ms.is_none() && self.nodes_per_move >= FEWEST_NODES
    }

    fn is_by_time(&self) -> bool {
        self.move_time_ms.is_some_and(|time| time >= LEAST_TIME_MS)
    }

    /// The name of the program, without its folder and ending.
    fn program(&self) -> &str {
        let file = self.candidate.rsplit(['/', '\\']).next();
        file.and_then(|file| file.split('.').next())
            .unwrap_or_default()
    }
}

/// The engines whose play a path can change, or all of them for what they share.
fn touched(path: &str) -> Option<&'static [(&'static str, &'static str)]> {
    if path == "nnue/ateed.nnue" {
        return touched("crates/mujrim-ateed/src/lib.rs");
    }
    let (folder, rest) = path.strip_prefix("crates/")?.split_once('/')?;
    let plays = rest.starts_with("src/") && !rest.ends_with("/tune.rs");
    if !plays {
        return None;
    }
    if SHARED.contains(&folder) {
        return Some(&ENGINES);
    }
    let at = ENGINES.iter().position(|(name, _)| *name == folder)?;
    Some(&ENGINES[at..=at])
}

/// What the text has to say and does not, for the paths that are changed.
fn missing(changed: &str, text: &str) -> Vec<String> {
    let engines: BTreeSet<&str> = changed
        .lines()
        .filter_map(|path| touched(path.trim()))
        .flatten()
        .map(|(_, program)| *program)
        .collect();
    let matches: Vec<Match> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line.trim()).ok())
        .collect();
    let simpler = text.lines().any(|line| {
        line.trim()
            .eq_ignore_ascii_case("- [x] It makes the engine simpler")
    });
    engines
        .into_iter()
        .filter(|engine| !plays_the_same(text, engine))
        .flat_map(|engine| {
            let own: Vec<_> = matches
                .iter()
                .filter(|played| played.program() == engine)
                .collect();
            judge(engine, &own, simpler)
        })
        .collect()
}

/// Whether the text has a line such as `mujrim-ateed: 574051 -> 574051`.
fn plays_the_same(text: &str, engine: &str) -> bool {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix(engine)?.trim().strip_prefix(':'))
        .filter_map(|counts| counts.split_once("->"))
        .filter_map(|(before, after)| {
            let count = |text: &str| text.trim().parse::<u64>().ok();
            Some((count(before)?, count(after)?))
        })
        .any(|(before, after)| before == after && before > 0)
}

fn judge(engine: &str, matches: &[&Match], simpler: bool) -> Vec<String> {
    let mut missing = Vec::new();
    let kinds = [
        (
            format!("at {FEWEST_NODES} nodes a move or more"),
            GAMES_BY_NODES,
            Match::is_by_nodes as fn(&Match) -> bool,
        ),
        (
            format!("at {LEAST_TIME_MS} ms a move or more"),
            GAMES_BY_TIME,
            Match::is_by_time,
        ),
    ];
    for (at, (how, least, fits)) in kinds.iter().enumerate() {
        let longest = matches
            .iter()
            .filter(|played| fits(played))
            .max_by_key(|played| played.pairs());
        let Some(played) = longest.filter(|played| played.games() >= *least) else {
            let games = longest.map_or(0, |played| played.games());
            missing.push(format!(
                "{engine}: a match {how} needs {least} games or more; the longest here has {games}."
            ));
            continue;
        };
        if played.openings < played.pairs() {
            missing.push(format!(
                "{engine}: the match {how} repeats its openings ({} for {} pairs), and with them its games.",
                played.openings,
                played.pairs()
            ));
        }
        let (low, high) = played.interval();
        let enough = match (at, simpler) {
            (0, false) => low > 0.0,
            (_, true) => low > SIMPLER,
            // The short match has shown the gain. This one may only not take it back.
            (_, false) => high > 0.0 && low + high > 0.0,
        };
        if !enough {
            let wanted = match (at, simpler) {
                (0, false) => "the whole margin has to be above 0",
                (_, true) => "the whole margin has to be above -5",
                (_, false) => "its middle has to be above 0",
            };
            missing.push(format!(
                "{engine}: the match {how} ended between {low:+.1} and {high:+.1} Elo; {wanted}."
            ));
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATEED: &str = "crates/mujrim-ateed/src/search.rs\n";

    fn line(program: &str, bins: [u64; 5], nodes: u64, time: &str) -> String {
        let openings = bins.iter().sum::<u64>();
        format!(
            "{{\"candidate\":\"target/release/{program}.avx2.exe\",\"reference\":\"old/{program}\",\
             \"pentanomial\":{bins:?},\"nodes_per_move\":{nodes},\"move_time_ms\":{time},\
             \"threads\":1,\"openings\":{openings}}}"
        )
    }

    /// Two matches that show a gain.
    fn gain(program: &str) -> String {
        let nodes = line(program, [60, 440, 900, 520, 80], 30_000, "null");
        let time = line(program, [30, 225, 455, 250, 40], 0, "100");
        format!("The new history helps.\n```json\n{nodes}\n{time}\n```\n")
    }

    #[test]
    fn what_does_not_play_needs_no_games() {
        for path in [
            "README.md",
            "crates/mujrim-hub/src/main.rs",
            "crates/mujrim-ateed/tests/uci.rs",
            "crates/mujrim-ateed/src/tune.rs",
            "crates/mujrim-tuner/src/lib.rs",
        ] {
            assert!(missing(path, "").is_empty(), "{path}");
        }
    }

    #[test]
    fn an_engine_needs_both_matches() {
        let without = missing(ATEED, "It feels stronger.");
        assert_eq!(without.len(), 2, "{without:?}");
        assert!(without[0].contains("4000 games or more; the longest here has 0"));
        assert!(missing(ATEED, &gain("mujrim-ateed")).is_empty());
        assert_eq!(missing("nnue/ateed.nnue", "").len(), 2);
        // Those of another engine say nothing about this one.
        assert_eq!(missing(ATEED, &gain("mujrim-hce")).len(), 2);
    }

    #[test]
    fn too_few_games_and_too_few_nodes_do_not_count() {
        let few = line("mujrim-ateed", [6, 44, 90, 52, 8], 30_000, "null");
        assert!(missing(ATEED, &few)[0].contains("the longest here has 400"));
        let shallow = gain("mujrim-ateed").replace("30000", "8000");
        assert_eq!(missing(ATEED, &shallow).len(), 1);
        let hasty = gain("mujrim-ateed").replace(":100,", ":20,");
        assert_eq!(missing(ATEED, &hasty).len(), 1);
    }

    #[test]
    fn repeated_openings_are_no_new_games() {
        let text = gain("mujrim-ateed").replace("\"openings\":2000", "\"openings\":512");
        assert!(missing(ATEED, &text)[0].contains("repeats its openings (512 for 2000 pairs)"));
    }

    #[test]
    fn a_gain_has_to_be_more_than_chance() {
        let even = [70, 480, 900, 480, 70];
        let text = [
            line("mujrim-ateed", even, 30_000, "null"),
            line("mujrim-ateed", [35, 240, 450, 241, 35], 0, "100"),
        ]
        .join("\n");
        let doubt = missing(ATEED, &text);
        assert_eq!(doubt.len(), 1, "{doubt:?}");
        assert!(doubt[0].contains("has to be above 0"));
    }

    #[test]
    fn a_simpler_engine_may_be_a_little_weaker() {
        let even = |scale: u64| [70, 480, 900, 480, 70].map(|count| count * scale);
        let text = |scale| {
            format!(
                "- [x] It makes the engine simpler\n{}\n{}",
                line("mujrim-ateed", even(scale), 30_000, "null"),
                line("mujrim-ateed", even(scale), 0, "100")
            )
        };
        assert_eq!(missing(ATEED, &text(1)).len(), 2, "not certain enough");
        assert!(missing(ATEED, &text(6)).is_empty());
    }

    #[test]
    fn the_same_nodes_are_enough_for_what_all_share() {
        let shared = "crates/mujrim-position/src/lib.rs\n";
        let all: String = ENGINES
            .iter()
            .map(|(_, program)| format!("{program}: 574051 -> 574051\n"))
            .collect();
        assert!(missing(shared, &all).is_empty());
        assert_eq!(missing(shared, "").len(), 2 * ENGINES.len());
        let other = all.replacen("574051 -> 574051", "574051 -> 574052", 1);
        assert_eq!(missing(shared, &other).len(), 2);
    }

    #[test]
    fn every_engine_and_its_program_are_known() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for (folder, program) in ENGINES {
            let manifest = std::fs::read_to_string(crates.join(folder).join("Cargo.toml"));
            assert!(
                manifest.is_ok_and(|text| text.contains(&format!("\"{program}\""))),
                "{folder}"
            );
        }
        let script = std::fs::read_to_string(crates.join("../scripts/build-engine-variants.sh"));
        let script = script.expect("the script");
        assert!(ENGINES.iter().all(|(_, program)| script.contains(program)));
    }
}
