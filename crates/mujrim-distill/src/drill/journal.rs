//! A list on the disk that only grows: one line of JSON for each entry, whole or not there.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;

pub struct Journal(Mutex<File>);

impl Journal {
    /// Opens the list and hands everything in it to `each`. A last line that was cut off when the
    /// computer stopped is taken away.
    pub fn open<T: DeserializeOwned>(path: &Path, mut each: impl FnMut(T)) -> Result<Self, String> {
        let named = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .map_err(|error| named(&error))?;
        let mut reader = BufReader::new(&file);
        let (mut line, mut whole) = (Vec::new(), 0);
        loop {
            line.clear();
            let length = reader
                .read_until(b'\n', &mut line)
                .map_err(|error| named(&error))?;
            if length == 0 || line.last() != Some(&b'\n') {
                break;
            }
            match serde_json::from_slice(&line) {
                Ok(entry) => each(entry),
                // Some disks keep the length of what was not written yet.
                Err(_) if line.contains(&0) => break,
                Err(error) => return Err(named(&error)),
            }
            whole += length as u64;
        }
        file.set_len(whole).map_err(|error| named(&error))?;
        (&file)
            .seek(SeekFrom::End(0))
            .map_err(|error| named(&error))?;
        Ok(Self(Mutex::new(file)))
    }

    pub fn add<T: Serialize>(&self, entry: &T) -> Result<(), String> {
        let mut line = serde_json::to_vec(entry).map_err(|error| error.to_string())?;
        line.push(b'\n');
        let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        file.write_all(&line)
            .map_err(|error| format!("nothing more can be saved: {error}"))
    }

    /// Waits until everything is on the disk.
    pub fn sync(&self) -> Result<(), String> {
        let file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        file.sync_data()
            .map_err(|error| format!("nothing more can be saved: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_was_cut_off_is_written_again() {
        let path = std::env::temp_dir().join(format!("mujrim-journal-{}", std::process::id()));
        let read = || {
            let mut found: Vec<u32> = Vec::new();
            let journal = Journal::open(&path, |entry| found.push(entry)).unwrap();
            (journal, found)
        };
        let (journal, found) = read();
        assert!(found.is_empty());
        journal.add(&1).unwrap();
        journal.add(&2).unwrap();
        journal.sync().unwrap();
        drop(journal);
        for rest in [&b"34"[..], b"\0\0\0\0", b"\0\0\n"] {
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(rest).unwrap();
            let (journal, found) = read();
            assert_eq!(found, [1, 2]);
            drop(journal);
            assert_eq!(std::fs::read(&path).unwrap(), b"1\n2\n");
        }
        let (journal, _) = read();
        journal.add(&3).unwrap();
        assert_eq!(read().1, [1, 2, 3]);
        std::fs::write(&path, "no number\n").unwrap();
        assert!(Journal::open(&path, |_: u32| ()).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
