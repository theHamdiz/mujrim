//! The functions of Fathom that are used here.
//!
//! It keeps the tables in variables of its own, so a program can have one set of
//! tables at a time. [`Files`] stands for it.

use std::ffi::{CString, c_char, c_uint};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::{Board, Choice, Ending};

unsafe extern "C" {
    static TB_LARGEST: c_uint;
    fn tb_init(path: *const c_char) -> bool;
    fn tb_probe_wdl(
        white: u64,
        black: u64,
        kings: u64,
        queens: u64,
        rooks: u64,
        bishops: u64,
        knights: u64,
        pawns: u64,
        rule50: c_uint,
        castling: c_uint,
        en_passant: c_uint,
        white_to_move: bool,
    ) -> c_uint;
    fn tb_probe_root(
        white: u64,
        black: u64,
        kings: u64,
        queens: u64,
        rooks: u64,
        bishops: u64,
        knights: u64,
        pawns: u64,
        rule50: c_uint,
        castling: c_uint,
        en_passant: c_uint,
        white_to_move: bool,
        results: *mut c_uint,
    ) -> c_uint;
}

const FAILED: c_uint = c_uint::MAX;
const MAX_MOVES: usize = 193;

static TAKEN: AtomicBool = AtomicBool::new(false);

/// The tables that are open now. Dropping it closes them.
#[derive(Debug)]
pub struct Files {
    /// Only one thread at a time may ask for a move.
    asking: Mutex<()>,
}

impl Files {
    /// None while others are open.
    pub fn open(path: &str) -> Result<Self, String> {
        let text = CString::new(path).map_err(|_| "the path has a zero in it".to_owned())?;
        if TAKEN.swap(true, Ordering::Acquire) {
            return Err("other tables are open".to_owned());
        }
        // Closes the tables again when something fails below.
        let files = Self {
            asking: Mutex::new(()),
        };
        // SAFETY: the text ends with a zero, and nobody else uses the tables.
        unsafe { tb_init(text.as_ptr()) };
        if files.largest() == 0 {
            return Err(format!("no endgame tables in {path}"));
        }
        Ok(files)
    }

    /// Pieces, kings included, in the largest table.
    pub fn largest(&self) -> u32 {
        // SAFETY: changed by `tb_init` only, which needs the one value of this type.
        unsafe { TB_LARGEST }
    }

    pub fn outcome(&self, board: &Board) -> Option<Ending> {
        // SAFETY: the tables are open, and [`Board::is_sound`] was checked.
        let result = unsafe {
            tb_probe_wdl(
                board.white,
                board.black,
                board.kings,
                board.queens,
                board.rooks,
                board.bishops,
                board.knights,
                board.pawns,
                0,
                0,
                c_uint::from(board.en_passant.unwrap_or(0)),
                board.white_to_move,
            )
        };
        Ending::from_number(result)
    }

    pub fn best(&self, board: &Board) -> Option<Choice> {
        let _turn = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        let mut results = [0; MAX_MOVES];
        // SAFETY: as above, and the list has the length that Fathom asks for.
        let result = unsafe {
            tb_probe_root(
                board.white,
                board.black,
                board.kings,
                board.queens,
                board.rooks,
                board.bishops,
                board.knights,
                board.pawns,
                board.halfmoves,
                0,
                c_uint::from(board.en_passant.unwrap_or(0)),
                board.white_to_move,
                results.as_mut_ptr(),
            )
        };
        let (from, to) = ((result >> 10 & 63) as u8, (result >> 4 & 63) as u8);
        // A finished game has a result but no move.
        if result == FAILED || from == to {
            return None;
        }
        Some(Choice {
            from,
            to,
            promotion: [None, Some('q'), Some('r'), Some('b'), Some('n')]
                .get((result >> 16 & 7) as usize)
                .copied()
                .flatten(),
            outcome: Ending::from_number(result & 15)?,
        })
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        // SAFETY: an empty path closes the files, and nobody else uses them.
        unsafe { tb_init(c"".as_ptr()) };
        TAKEN.store(false, Ordering::Release);
    }
}
