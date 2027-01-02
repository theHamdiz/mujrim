//! Brings games and studies from files into the library.

use std::path::Path;

use mujrim_study::database::{ImportReport, StudyDatabase};
use mujrim_study::game_export::{self, GameExportFormat, GameRecord};
use mujrim_study::lichess_study;
use mujrim_study::pgn::Refused;

/// What a file brought into the library, and what of it could not be read.
pub enum Imported {
    Studies {
        studies: usize,
        chapters: usize,
        refused: Refused,
    },
    Games {
        first: Option<Box<GameRecord>>,
        report: Option<ImportReport>,
        refused: Refused,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Any,
    Study,
}

/// Reads studies or games from a file into the library.
pub fn read_into(
    library: Option<&mut StudyDatabase>,
    path: &Path,
    wanted: Wanted,
) -> Result<Imported, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("{} could not be read: {error}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    read_text_into(library, &text, &path.to_string_lossy(), wanted)
}

/// The same for a text. `source` tells later where a study came from.
pub fn read_text_into(
    library: Option<&mut StudyDatabase>,
    text: &str,
    source: &str,
    wanted: Wanted,
) -> Result<Imported, String> {
    if wanted == Wanted::Study || lichess_study::looks_like_lichess_study(text) {
        let (mut studies, mut chapters) = (0, 0);
        let (found, refused) = lichess_study::parse_studies(text)?;
        let library = library.ok_or_else(|| "Study library is unavailable.".to_owned())?;
        for mut study in found {
            study.source_key = source.to_owned();
            studies += 1;
            chapters += study.chapters.len();
            library.add_study(study)?;
        }
        return Ok(Imported::Studies {
            studies,
            chapters,
            refused,
        });
    }
    let (games, mut refused) = game_export::import_text(text)?;
    let pgn = game_export::encode_games(&games, GameExportFormat::Pgn)?;
    let pgn = String::from_utf8_lossy(&pgn);
    let report = library
        .map(|library| library.import_pgn_text(&pgn))
        .transpose()?;
    if let Some(report) = &report {
        refused.and(report.refused.clone());
    }
    Ok(Imported::Games {
        report,
        refused,
        first: games.into_iter().next().map(Box::new),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::logic;

    #[test]
    fn a_text_is_taken_for_what_it_is() {
        let mut library = StudyDatabase::open(logic::study_database_path()).expect("a library");
        let mut read = |text: &str, wanted| {
            read_text_into(Some(&mut library), text, "a test", wanted).expect("something to read")
        };
        let game = "[White \"A\"]\n[Black \"B\"]\n\n1. e4 e5 1-0\n";
        let Imported::Games { first, report, .. } = read(game, Wanted::Any) else {
            panic!("a game was taken for a study");
        };
        assert_eq!(first.expect("a game").white, "A");
        assert_eq!(report.expect("a report").imported, 1);
        let study = "[StudyName \"S\"]\n[ChapterName \"One\"]\n\n1. d4 d5 *\n";
        let Imported::Studies {
            studies, chapters, ..
        } = read(study, Wanted::Any)
        else {
            panic!("a study was taken for a game");
        };
        assert_eq!((studies, chapters), (1, 1));
        assert_eq!(
            library.list_studies().expect("studies")[0].source_key,
            "a test"
        );
    }

    #[test]
    fn one_bad_game_does_not_keep_the_others_out() {
        let mut library = StudyDatabase::open(logic::study_database_path()).expect("a library");
        let text = "[Event \"1\"]\n\n1. e4 e5 1-0\n\n[Event \"2\"]\n\n1. e4 Ke7 1-0\n\n\
                    [Event \"3\"]\n\n1. d4 d5 0-1\n";
        let read = read_text_into(Some(&mut library), text, "a test", Wanted::Any);
        let Ok(Imported::Games {
            report: Some(report),
            refused,
            ..
        }) = read
        else {
            panic!("the good games were refused");
        };
        assert_eq!((report.imported, refused.count), (2, 1));
        let told = refused.told("game", "games");
        assert!(told.starts_with(" 1 game could not be read: "), "{told}");
    }
}
