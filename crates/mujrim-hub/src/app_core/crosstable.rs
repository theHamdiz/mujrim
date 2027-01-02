//! Who scored what against whom in one event.

use super::tournament_live::{PlayedGame, StandingRow};

/// One game as the engine of the row sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossGame {
    pub id: usize,
    pub score: f64,
    /// Lost or won without being played to an end.
    pub forfeit: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CrossRow {
    pub name: String,
    /// One entry per column. An engine has none against itself.
    pub cells: Vec<Vec<CrossGame>>,
    /// A bye gives one and stands in no cell.
    pub points: f64,
    /// The games, and the byes.
    pub played: usize,
}

/// Results the length of which still fits a cell one by one.
const LISTED_GAMES: usize = 4;

pub fn crosstable(standings: &[StandingRow], games: &[PlayedGame]) -> Vec<CrossRow> {
    let seat = |name: &str| standings.iter().position(|row| row.name == name);
    let mut rows = standings
        .iter()
        .map(|row| CrossRow {
            name: row.name.clone(),
            cells: vec![Vec::new(); standings.len()],
            points: row.byes as f64,
            played: row.byes,
        })
        .collect::<Vec<_>>();
    for game in games {
        let (Some(white), Some(black)) = (seat(&game.white), seat(&game.black)) else {
            continue;
        };
        if white == black {
            continue;
        }
        let forfeit = game.is_forfeit();
        for (own, other, score) in [
            (white, black, game.white_score),
            (black, white, 1.0 - game.white_score),
        ] {
            rows[own].cells[other].push(CrossGame {
                id: game.id,
                score,
                forfeit,
            });
            rows[own].points += score;
            rows[own].played += 1;
        }
    }
    rows
}

/// "1 ½ 0", or "3½ / 6" where the single results would not fit.
pub fn cell_text(games: &[CrossGame]) -> String {
    if games.is_empty() {
        return String::new();
    }
    if games.len() <= LISTED_GAMES {
        return games
            .iter()
            .map(|game| {
                let mark = if game.forfeit { "*" } else { "" };
                format!("{}{mark}", points_text(game.score))
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    let points = games.iter().map(|game| game.score).sum();
    let mark = if games.iter().any(|game| game.forfeit) {
        "*"
    } else {
        ""
    };
    format!("{} / {}{mark}", points_text(points), games.len())
}

/// Points with a real half: "3½".
pub fn points_text(points: f64) -> String {
    let halves = (points * 2.0).round() as i64;
    match (halves / 2, halves % 2) {
        (0, 1) => "½".to_owned(),
        (whole, 1) => format!("{whole}½"),
        (whole, _) => whole.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::tournament_live::standings_from_played;
    use mujrim_study::tournament::{Termination, TournamentFormat};

    fn game(id: usize, white: &str, black: &str, white_score: f64) -> PlayedGame {
        PlayedGame {
            id,
            match_index: id,
            round: 1,
            white: white.to_owned(),
            black: black.to_owned(),
            white_score,
            initial_fen: String::new(),
            moves: vec!["e2e4".to_owned()],
            termination: Some(Termination::Checkmate),
        }
    }

    #[test]
    fn the_totals_equal_the_points_of_the_standings() {
        let names = ["A", "B", "C"].map(str::to_owned);
        let games = [
            game(0, "A", "B", 1.0),
            game(1, "B", "A", 0.5),
            game(2, "C", "A", 0.0),
            game(3, "B", "C", 0.5),
            game(4, "A", "Someone else", 1.0),
        ];
        let standings = standings_from_played(&names, TournamentFormat::RoundRobin, &games);
        let table = crosstable(&standings, &games);
        for (row, standing) in table.iter().zip(&standings) {
            assert_eq!(row.name, standing.name);
            assert_eq!(row.points, standing.points);
            assert_eq!(row.played, standing.played);
            let cells: f64 = row.cells.iter().flatten().map(|game| game.score).sum();
            assert_eq!(cells, row.points);
        }
        let given: f64 = table.iter().map(|row| row.points).sum();
        assert_eq!(given, 4.0, "every game gives one point");
        assert_eq!(table[0].name, "A");
        assert!(table[0].cells[0].is_empty());
        let against_b = table.iter().position(|row| row.name == "B").expect("B");
        assert_eq!(cell_text(&table[0].cells[against_b]), "1 ½");
    }

    #[test]
    fn a_bye_counts_in_the_total_and_in_the_standings() {
        let names = ["A", "B", "C"].map(str::to_owned);
        let games = [game(0, "A", "B", 1.0), game(1, "B", "A", 0.5)];
        let standings = standings_from_played(&names, TournamentFormat::Swiss, &games);
        let table = crosstable(&standings, &games);
        for (row, standing) in table.iter().zip(&standings) {
            assert_eq!((&row.name, row.points), (&standing.name, standing.points));
            assert_eq!(row.played, standing.played + standing.byes);
        }
        assert_eq!(standings[1].name, "C");
        assert_eq!(standings[1].score(), "1 / 1");
        assert_eq!(standings[1].record(), "+0 =0 −0 · 1 bye");
        assert_eq!(
            (standings[0].score(), standings[0].record()),
            ("1½ / 2".to_owned(), "+1 =1 −0".to_owned())
        );
        assert!(table[1].cells.iter().all(Vec::is_empty));
    }

    #[test]
    fn a_forfeit_is_marked_and_long_matches_are_summed_up() {
        let mut crash = game(0, "A", "B", 0.0);
        crash.termination = Some(Termination::Forfeit("closed its output".to_owned()));
        let names = ["A", "B"].map(str::to_owned);
        let table = |games: &[PlayedGame]| {
            let standings = standings_from_played(&names, TournamentFormat::RoundRobin, games);
            crosstable(&standings, games)
        };
        assert_eq!(cell_text(&table(&[crash.clone()])[0].cells[1]), "1*");
        let mut many = (1..=5)
            .map(|id| game(id, "B", "A", if id == 1 { 0.5 } else { 1.0 }))
            .collect::<Vec<_>>();
        assert_eq!(cell_text(&table(&many)[0].cells[1]), "4½ / 5");
        many.push(crash);
        assert_eq!(cell_text(&table(&many)[0].cells[1]), "5½ / 6*");
    }

    #[test]
    fn points_have_real_halves() {
        assert_eq!(
            [0.0, 0.5, 1.0, 3.5].map(points_text),
            ["0", "½", "1", "3½"].map(str::to_owned)
        );
    }
}
