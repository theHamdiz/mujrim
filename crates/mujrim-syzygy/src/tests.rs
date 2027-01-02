use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::*;

/// Fathom has one set of tables for the whole program, and so for all tests.
static FILES: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("mujrim-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, content: &[u8]) {
        std::fs::write(self.0.join(name), content).unwrap();
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Smallest tables of king and queen against king. Both values are the same in
/// the whole table, which the format allows, so a handful of bytes is enough:
/// White to move wins, Black to move loses. Stalemates are wrong in it.
fn queen_tables(folder: &Folder) {
    let pieces = [0x00, 0xE6, 0x65, 0x5E];
    let outcomes = [&[0x71, 0xE8, 0x23, 0x5D, 0x01][..], &pieces, &[0]].concat();
    let outcomes = [&outcomes[..], &[0x80, 4, 0x80, 0, 0, 0]].concat();
    folder.write("KQvK.rtbw", &outcomes);
    let pieces = [0x00, 0x06, 0x05, 0x0E];
    let distances = [&[0xD7, 0x66, 0x0C, 0xA5, 0x00][..], &pieces, &[0]].concat();
    let distances = [&distances[..], &[0x80, 0, 0, 0, 0, 0]].concat();
    folder.write("KQvK.rtbz", &distances);
}

fn position(fen: &str) -> Position {
    Position::from_fen(fen).unwrap()
}

#[test]
fn files_are_read_and_give_the_outcome() {
    let _alone = alone();
    let folder = Folder::new("queen-tables");
    queen_tables(&folder);
    let tables = Tables::open(folder.path(), MOST_PIECES).unwrap();
    assert_eq!(tables.pieces(), 3);
    for (fen, outcome) in [
        ("8/8/8/3k4/8/8/8/KQ6 w - - 0 1", Some(Ending::Win)),
        ("8/8/8/3k4/8/8/8/KQ6 b - - 0 1", Some(Ending::Loss)),
        ("kq6/8/8/8/3K4/8/8/8 b - - 0 1", Some(Ending::Win)),
        // The queen is taken, which Fathom looks at by itself.
        ("8/8/8/8/8/8/1k6/1Q5K b - - 0 1", Some(Ending::Draw)),
        ("8/8/8/3k4/8/8/8/K7 w - - 0 1", Some(Ending::Draw)),
        // Not in the tables, or not at their start.
        ("8/8/8/3k4/8/8/8/KR6 w - - 0 1", None),
        ("8/8/8/3k4/8/8/8/KQR5 w - - 0 1", None),
        ("8/8/8/3k4/8/8/8/KQ6 w - - 3 9", None),
    ] {
        assert_eq!(tables.outcome(&position(fen)), outcome, "{fen}");
    }
}

#[test]
fn the_best_move_gives_mate_where_it_can() {
    let _alone = alone();
    let folder = Folder::new("queen-moves");
    queen_tables(&folder);
    let tables = Tables::open(folder.path(), MOST_PIECES).unwrap();
    let mate = position("k7/8/1K6/8/8/8/8/6Q1 w - - 12 40");
    let (moves, outcome) = tables.line(&mate).unwrap();
    assert_eq!((moves.len(), outcome), (1, Ending::Win));
    let end = mate.play(moves[0], &mut ());
    assert!(end.in_check() && end.legal_moves().is_empty());
    // Nothing is left to play.
    assert_eq!(tables.best(&end), None);
    let bare = position("8/8/8/3k4/8/8/8/K7 w - - 0 1");
    let (moves, outcome) = tables.line(&bare).unwrap();
    assert_eq!((moves.len(), outcome), (1, Ending::Draw));
}

#[test]
fn fewer_pieces_can_be_asked_for() {
    let _alone = alone();
    let folder = Folder::new("few-pieces");
    queen_tables(&folder);
    let tables = Tables::open(folder.path(), 2).unwrap();
    let queen = position("8/8/8/3k4/8/8/8/KQ6 w - - 0 1");
    assert_eq!(tables.outcome(&queen), None);
    assert_eq!(tables.best(&queen), None);
}

#[test]
fn a_folder_without_tables_is_an_error_and_can_be_tried_again() {
    let _alone = alone();
    let folder = Folder::new("no-tables");
    for path in [folder.path(), "/no/such/folder", "", "<empty>", "a\0b"] {
        assert!(Tables::open(path, MOST_PIECES).is_err(), "{path}");
    }
    // A file that was not finished does not count.
    folder.write("KQvK.rtbw", &[0x71, 0xE8, 0x23]);
    assert!(Tables::open(folder.path(), MOST_PIECES).is_err());
    queen_tables(&folder);
    assert!(Tables::open(folder.path(), MOST_PIECES).is_ok());
}

#[test]
fn a_second_set_has_to_wait_for_the_first() {
    let _alone = alone();
    let folder = Folder::new("two-sets");
    queen_tables(&folder);
    let first = Tables::open(folder.path(), MOST_PIECES).unwrap();
    assert!(Tables::open(folder.path(), MOST_PIECES).is_err());
    drop(first);
    assert!(Tables::open(folder.path(), MOST_PIECES).is_ok());
}

#[test]
fn damaged_files_have_no_answers() {
    let _alone = alone();
    let folder = Folder::new("damaged-tables");
    folder.write("KQvK.rtbw", &[0; 16]);
    let tables = Tables::open(folder.path(), MOST_PIECES).unwrap();
    let queen = position("8/8/8/3k4/8/8/8/KQ6 w - - 0 1");
    assert_eq!(tables.outcome(&queen), None);
    assert!(!Path::new(folder.path()).join("KQvK.rtbz").exists());
    assert_eq!(tables.best(&queen), None);
}

#[test]
fn only_possible_boards_are_looked_up() {
    let sound = Board::from(&position("8/2p5/8/3k4/8/8/8/KQ6 w - - 0 1"));
    assert!(sound.is_sound());
    let broken = [
        Board { kings: 1, ..sound },
        Board {
            pawns: sound.pawns | 1 << 60,
            black: sound.black | 1 << 60,
            ..sound
        },
        Board {
            rooks: sound.queens,
            ..sound
        },
        Board {
            white: sound.white | sound.black,
            ..sound
        },
        Board {
            black: sound.black | 1 << 20,
            ..sound
        },
        Board {
            en_passant: Some(64),
            ..sound
        },
    ];
    let tables = Tables::by_rule(5, |_| Some(Ending::Win));
    assert_eq!(tables.ask(&sound), Some(Ending::Win));
    for board in broken {
        assert_eq!(tables.ask(&board), None, "{board:?}");
    }
    // Taking the queen is the only move that does not lose.
    let queen = position("8/8/8/8/8/2k5/1Q6/7K b - - 0 1");
    let rule = Tables::by_rule(3, |board| {
        let bare = (board.white | board.black).count_ones() == 2;
        Some(if bare { Ending::Draw } else { Ending::Win })
    });
    let (mv, outcome) = rule.best(&queen).unwrap();
    assert_eq!((mv.to_uci(false).as_str(), outcome), ("c3b2", Ending::Draw));
    assert!((0..5).all(|number| Ending::from_number(number).is_some()));
    assert_eq!(Ending::from_number(u32::MAX), None);
}
