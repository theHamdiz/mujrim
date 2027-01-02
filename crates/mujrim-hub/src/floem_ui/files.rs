//! Opens and saves files. The dialogs, the reading and the writing have a thread of their own, so
//! the window goes on meanwhile.

use std::path::PathBuf;

use floem::prelude::SignalUpdate;
use mujrim_study::database::StudyDatabase;
use mujrim_study::durable;
use mujrim_study::game_export::{GameExportFormat, GameRecord};
use mujrim_study::lichess_study;

use crate::app_core::backdrop::{self, Place};
use crate::app_core::import::{Imported, Wanted, read_into};
use crate::app_core::recording::{Format, RecordState};
use crate::app_core::settings::AppSettings;
use crate::app_core::{background, course_shelf, logic, storage};

use super::actions::{refresh_studies, refresh_study, update_settings};
use super::coursebook;
use super::state::{AppHandles, AppState};

/// Does `work` beside the window, then `show` in it.
fn away<T: Send + 'static>(
    handles: &AppHandles,
    work: impl FnOnce() -> T + Send + 'static,
    show: impl FnOnce(T) + 'static,
) {
    let show = handles.ui_scope.create_sender(show);
    background::beside("mujrim-file", move || show(work()));
}

/// Does `work` beside the window and shows what it says under the board.
fn report(
    state: AppState,
    handles: &AppHandles,
    work: impl FnOnce() -> Option<String> + Send + 'static,
) {
    away(handles, work, move |message| {
        if let Some(message) = message {
            state.board.status.set(message);
        }
    });
}

fn count(number: usize, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

/// Asks for a picture and waits for the answer.
pub fn ask_for_picture() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Pictures", &["png", "jpg", "jpeg", "webp"])
        .pick_file()
}

/// Asks for a picture, keeps a copy of it for `place` and changes the settings as `then` says.
pub fn pick_picture(
    state: AppState,
    handles: &AppHandles,
    place: Place,
    then: impl FnOnce(&mut AppSettings) + 'static,
) {
    let work = move || Some(backdrop::keep(&ask_for_picture()?, place));
    away(handles, work, move |kept| match kept {
        Some(Ok(())) => {
            state.backdrop_problem.set(String::new());
            update_settings(state, then);
        }
        Some(Err(problem)) => state.backdrop_problem.set(problem),
        None => {}
    });
}

/// Asks for a file name and writes the games there.
pub fn save_records(
    state: AppState,
    handles: &AppHandles,
    records: Vec<GameRecord>,
    format: GameExportFormat,
    stem: &str,
    ok_prefix: &'static str,
) {
    let filename = format!("{stem}.{}", format.extension());
    report(state, handles, move || {
        let path = rfd::FileDialog::new()
            .add_filter(format.label(), &[format.extension()])
            .set_file_name(&filename)
            .save_file()?;
        Some(match logic::export_records_to_path(&records, &path) {
            Ok(written) => format!(
                "{ok_prefix} {} {} to {}.",
                records.len(),
                written.label().to_ascii_lowercase(),
                path.display()
            ),
            Err(error) => error,
        })
    });
}

pub fn toggle_recording(state: AppState, handles: &AppHandles) {
    let recorder = handles.recorder.clone();
    match recorder.state() {
        RecordState::Idle => {
            recorder.start();
            state.recording_label.set("Recording…".to_owned());
            state.board.status.set("Recording…".to_owned());
            background::beside("mujrim-recorder", move || recorder.run());
        }
        RecordState::Recording => {
            recorder.stop();
            state.recording_label.set("Saving…".to_owned());
            state.board.status.set("Saving the recording…".to_owned());
            let save = move || {
                let format = Format::possible();
                let Some(path) = rfd::FileDialog::new()
                    .add_filter(format.label(), &[format.ending()])
                    .set_file_name(format!("mujrim.{}", format.ending()))
                    .save_file()
                else {
                    recorder.cancel();
                    return "The recording was thrown away.".to_owned();
                };
                let path = format.place(path);
                match recorder.save(format, &path) {
                    Ok(frames) => format!("{frames} pictures saved to {}.", path.display()),
                    Err(error) => error,
                }
            };
            away(handles, save, move |message| {
                state.board.status.set(message);
                state.recording_label.set("Record".to_owned());
            });
        }
        RecordState::Saving => {}
    }
}

fn import_file(state: AppState, handles: &AppHandles, path: PathBuf, wanted: Wanted) {
    state
        .board
        .status
        .set(format!("Reading {}…", path.display()));
    let library_at = logic::study_database_path();
    let read = move || {
        let (mut library, trouble) = match StudyDatabase::open(library_at) {
            Ok(library) => (Some(library), String::new()),
            Err(error) => (None, background::library_trouble(&error)),
        };
        let found = read_into(library.as_mut(), &path, wanted);
        (found, library, trouble)
    };
    let shown = handles.clone();
    away(handles, read, move |(found, library, trouble)| {
        background::with_library(move |known| {
            if let (Some(known), Some(read)) = (known, library) {
                known.learn_games_of(read);
            }
        });
        state.board.status.set(match found {
            Ok(Imported::Studies {
                studies,
                chapters,
                refused,
            }) => {
                refresh_studies(state, &shown);
                format!(
                    "Imported {} with {}.{}",
                    count(studies, "study", "studies"),
                    count(chapters, "chapter", "chapters"),
                    refused.told("chapter", "chapters")
                )
            }
            Ok(Imported::Games {
                first,
                report,
                refused,
            }) => {
                let on_board = first.is_some_and(|first| {
                    let end = first.moves.len();
                    let shown = state
                        .board
                        .show_line(first.initial_fen, first.moves, end)
                        .is_ok();
                    if shown {
                        state.board.take_signs(first.signs);
                    }
                    shown
                });
                refresh_study(state, &shown);
                match report {
                    Some(report) => {
                        let known = if report.duplicates > 0 {
                            format!(
                                " {} already there.",
                                count(report.duplicates, "was", "were")
                            )
                        } else {
                            String::new()
                        };
                        format!(
                            "Imported {}.{known}{}",
                            count(report.imported, "game", "games"),
                            refused.told("game", "games")
                        )
                    }
                    None if on_board => {
                        format!("The games are not kept. {trouble}")
                    }
                    None => format!("Nothing was imported. {trouble}"),
                }
            }
            Err(error) => error,
        });
    });
}

fn pick(
    state: AppState,
    handles: &AppHandles,
    filters: &'static [(&str, &[&str])],
    wanted: Wanted,
) {
    let dialog = move || {
        filters
            .iter()
            .fold(rfd::FileDialog::new(), |dialog, (name, endings)| {
                dialog.add_filter(*name, endings)
            })
            .pick_file()
    };
    let shown = handles.clone();
    away(handles, dialog, move |path| {
        if let Some(path) = path {
            import_file(state, &shown, path, wanted);
        }
    });
}

/// Lets the person choose a course that somebody made for this computer.
pub fn open_course(state: AppState, handles: &AppHandles) {
    let read = || {
        let path = rfd::FileDialog::new()
            .add_filter("Course", &[course_shelf::LOCKED])
            .pick_file()?;
        Some(course_shelf::receive(&path))
    };
    let shown = handles.clone();
    away(handles, read, move |found| {
        if let Some(found) = found {
            coursebook::received(state, &shown, found);
        }
    });
}

/// Locks an own course for a student with the key of their computer, or for everyone, and asks
/// where the file goes.
pub fn give_course(
    state: AppState,
    handles: &AppHandles,
    key: String,
    title: &str,
    to: Option<(String, String)>,
) {
    let shown = handles.clone();
    let student = to.as_ref().map(|(student, _)| student.trim());
    let name = course_shelf::file_name(title, student);
    let who = match student {
        Some(_) => "Only this student can open it.",
        None => "Everyone with Mujrim can open it.",
    };
    let lock = move || match to {
        Some((student, address)) => {
            let locked = course_shelf::lock_for(&key, &student, &address)?;
            let students = course_shelf::note_student(&student, Some(&address))?;
            Ok((locked, students))
        }
        None => Ok((
            course_shelf::lock_for_everyone(&key)?,
            course_shelf::students(),
        )),
    };
    // What was written last is on the disk before this begins.
    handles.later(lock, move |locked: Result<_, String>| match locked {
        Ok((locked, students)) => {
            state.book.students.set(students);
            let save = move || {
                let path = rfd::FileDialog::new()
                    .add_filter("Course", &[course_shelf::LOCKED])
                    .set_file_name(&name)
                    .save_file()?;
                Some(match durable::atomic_write(&path, &locked) {
                    Ok(()) => format!("{} is ready. {who}", path.display()),
                    Err(error) => error,
                })
            };
            away(&shown, save, move |told| {
                if let Some(told) = told {
                    state.book.message.set(told);
                }
            });
        }
        Err(error) => state.book.message.set(error),
    });
}

pub fn import_games(state: AppState, handles: &AppHandles) {
    pick(
        state,
        handles,
        &[
            ("Games", &["pgn", "txt", "json", "epd", "fen", "uci"]),
            ("PGN", &["pgn", "txt"]),
            ("JSON", &["json"]),
            ("EPD/FEN", &["epd", "fen"]),
        ],
        Wanted::Any,
    );
}

pub fn import_lichess_study(state: AppState, handles: &AppHandles) {
    pick(
        state,
        handles,
        &[("Lichess study", &["pgn"])],
        Wanted::Study,
    );
}

/// Looks for studies among the downloaded files.
pub fn index_lichess_downloads(state: AppState, handles: &AppHandles) {
    let Some(folder) = storage::download_dir() else {
        state
            .board
            .status
            .set("This system has no Downloads folder. Use Import instead.".to_owned());
        return;
    };
    state
        .board
        .status
        .set("Looking through Downloads…".to_owned());
    let library_at = logic::study_database_path();
    let shown = handles.clone();
    away(
        handles,
        move || {
            let mut library = StudyDatabase::open(library_at)?;
            lichess_study::import_studies_from_dir(&mut library, folder)
        },
        move |found| {
            refresh_studies(state, &shown);
            state.board.status.set(match found {
                Ok(found) if found.studies == 0 => format!(
                    "There are no Lichess studies in Downloads.{}",
                    found.refused.told("chapter", "chapters")
                ),
                Ok(found) => format!(
                    "Imported {} with {}.{}",
                    count(found.studies, "study", "studies"),
                    count(found.chapters, "chapter", "chapters"),
                    found.refused.told("chapter", "chapters")
                ),
                Err(error) => error,
            });
        },
    );
}

pub fn import_ui_font(state: AppState, handles: &AppHandles) {
    let load = || {
        let path = rfd::FileDialog::new()
            .add_filter("Fonts", &["ttf", "otf", "ttc"])
            .pick_file()?;
        Some(
            crate::app_core::fonts::import_font_file(&path).and_then(|kept| {
                let bytes = std::fs::read(&kept)
                    .map_err(|error| format!("The font could not be read: {error}"))?;
                Ok((kept, bytes))
            }),
        )
    };
    away(handles, load, move |loaded| match loaded {
        Some(Ok((kept, bytes))) => {
            let Some(family) = super::take_font(bytes) else {
                let _ = std::fs::remove_file(&kept);
                state
                    .board
                    .status
                    .set("This file holds no font.".to_owned());
                return;
            };
            state.own_fonts.update(|known| {
                if !known.contains(&family) {
                    known.push(family.clone());
                }
            });
            update_settings(state, |settings| {
                settings.ui_font.clone_from(&family);
                let path = kept.display().to_string();
                if !settings.custom_font_paths.contains(&path) {
                    settings.custom_font_paths.push(path);
                }
            });
            state.board.status.set(format!("Loaded font {family}."));
        }
        Some(Err(error)) => state.board.status.set(error),
        None => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::settings::Screen;
    use crate::floem_ui::harness::TestApp;
    use floem::prelude::{SignalGet, SignalWith};
    use std::time::{Duration, Instant};

    fn import(app: &mut TestApp, text: &str) -> String {
        let file = storage::data_dir().join("games.pgn");
        std::fs::write(&file, text).expect("a file of games");
        let state = app.state.open(Screen::Review);
        import_file(state, &app.handles, file, Wanted::Any);
        let from = Instant::now();
        loop {
            app.settle();
            let status = state.board.status.get_untracked();
            if !status.starts_with("Reading") {
                return status;
            }
            assert!(from.elapsed() < Duration::from_secs(20), "the import ends");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    const TWO_GAMES: &str = "[White \"Ada\"]\n[Black \"Bo\"]\n[Result \"1-0\"]\n\n1. e4 e5 1-0\n\n\
        [White \"Cy\"]\n[Black \"Di\"]\n[Result \"0-1\"]\n\n1. d4 d5 2. c4 0-1\n\n";

    #[test]
    fn imported_games_reach_the_library_the_list_and_the_board() {
        let mut app = TestApp::open();
        assert_eq!(import(&mut app, TWO_GAMES), "Imported 2 games.");
        assert_eq!(
            app.state.study_results.with_untracked(|games| games.len()),
            2
        );
        let board = app.board(Screen::Review);
        assert_eq!(board.move_log.with_untracked(Vec::len), 2);
        assert_eq!(
            import(&mut app, TWO_GAMES),
            "Imported 0 games. 2 were already there."
        );
    }

    #[test]
    fn a_file_without_games_says_so_and_changes_nothing() {
        let mut app = TestApp::open();
        let said = import(&mut app, "milk, eggs");
        assert!(!said.starts_with("Imported 1"), "{said}");
        assert!(
            app.state
                .study_results
                .with_untracked(|games| games.is_empty())
        );
    }
}
