//! Endings played out against an engine: its answers, and what was won or held before.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mujrim_study::durable;
use mujrim_study::endings::Ending;
use serde::{Deserialize, Serialize};

use super::uci_process::{Allowance, EngineSetup, MoveQuery, query_best_move};

/// How long the engine thinks about a move.
const THINKS: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub tried: u32,
    pub reached: u32,
}

impl Record {
    /// "Reached 2 of 3 times."
    pub fn text(self) -> String {
        match self.tried {
            0 => "Not tried yet.".to_owned(),
            1 if self.reached == 1 => "Reached at the first try.".to_owned(),
            1 => "Missed once.".to_owned(),
            tried => format!("Reached {} of {tried} times.", self.reached),
        }
    }
}

/// By the id of the ending.
pub type Records = BTreeMap<String, Record>;

fn file() -> PathBuf {
    super::storage::data_dir()
        .join("training")
        .join("endings.json")
}

pub fn records() -> Records {
    durable::read_to_show(&file())
}

/// Counts a try, and returns what is known now.
pub fn note(ending: &Ending, reached: bool) -> Result<Records, String> {
    let mut records: Records = durable::read_to_change(&file())?;
    let record = records.entry(ending.id.to_owned()).or_default();
    record.tried += 1;
    record.reached += u32::from(reached);
    let text = serde_json::to_string_pretty(&records).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&file(), &text)?;
    Ok(records)
}

/// What the engine plays after `moves`, in UCI notation.
pub fn reply(engine: &Path, ending: &Ending, moves: Vec<String>) -> Result<String, String> {
    let setup = EngineSetup {
        hash_mb: 64,
        side: Some(ending.side().opponent()),
        ..EngineSetup::small(engine.to_string_lossy())
    };
    let query = MoveQuery {
        fen: ending.fen.to_owned(),
        moves,
        depth: 0,
        time: Allowance::Move(THINKS),
        ponder: false,
    };
    query_best_move(&setup, &query, |_| ()).map(|found| found.best_move)
}

#[cfg(all(test, unix))]
pub mod test_support {
    /// Pushes the pawn of "The wrong bishop" and stalemates the king.
    pub const CARELESS: &str = r#"m=h5h6
while read -r line; do case "$line" in
uci) echo "id name Careless"; echo uciok;;
isready) echo readyok;;
position*h6h7*) m=d3e4;;
position*h5h6*) m=h6h7;;
position*) m=h5h6;;
go*) echo "info depth 3 score cp 12 nodes 9 nps 900 pv $m"; echo "bestmove $m";;
quit) exit 0;;
esac; done"#;
}

#[cfg(test)]
mod tests {
    use super::*;
    use mujrim_study::endings::find;

    #[test]
    fn tries_are_counted_and_kept() {
        let (rook, queen) = (find("rook").expect("one"), find("queen").expect("one"));
        note(rook, false).expect("kept");
        note(rook, true).expect("kept");
        note(queen, true).expect("kept");
        let known = records();
        assert_eq!(known["rook"].text(), "Reached 1 of 2 times.");
        assert_eq!(known["queen"].text(), "Reached at the first try.");
        assert_eq!(Record::default().text(), "Not tried yet.");
    }
}
