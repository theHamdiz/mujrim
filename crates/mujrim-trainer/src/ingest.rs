//! Download → decompress → decode → train-ready `FEN|score|wdl` in one step.

use std::path::{Path, PathBuf};

use mujrim_study::durable;

use crate::datagen::TrainingPosition;
use crate::formats::{self, DatasetFormat};
use crate::job::JobCheckpoint;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestReport {
    pub raw_path: PathBuf,
    pub ready_path: PathBuf,
    pub positions: usize,
    pub converted: bool,
}

pub fn ready_path_for(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data");
    if name.ends_with(".txt") || name.ends_with(".plain") {
        dest.to_path_buf()
    } else {
        let stem = name
            .trim_end_matches(".gz")
            .trim_end_matches(".zst")
            .trim_end_matches(".binpack")
            .trim_end_matches(".bin")
            .trim_end_matches(".pgn")
            .trim_end_matches(".plain");
        let stem = if stem.is_empty() { "data" } else { stem };
        dest.with_file_name(format!("{stem}.txt"))
    }
}

pub fn ingest_file(raw: &Path, ready: &Path) -> Result<IngestReport, String> {
    let positions = formats::load_positions_from_path(raw)?;
    if positions.is_empty() {
        return Err("ingest produced no training positions".into());
    }
    let already_ready = raw == ready && is_mujrim_text(raw);
    if !already_ready {
        formats::write_positions(ready, &positions, DatasetFormat::MujrimText)?;
    }
    Ok(IngestReport {
        raw_path: raw.to_path_buf(),
        ready_path: ready.to_path_buf(),
        positions: positions.len(),
        converted: !already_ready,
    })
}

/// Downloads `url` and converts it to a new dataset.
///
/// The download goes to a file of its own and never replaces one that exists. A
/// finished download is used again when an interrupted conversion is repeated.
pub fn fetch_and_ingest(url: &str, dest: &Path) -> Result<IngestReport, String> {
    let ready = ready_path_for(dest);
    require_new_dataset(&ready)?;
    let raw = if ready == dest {
        durable::sidecar_path(dest, ".download")
    } else {
        dest.to_path_buf()
    };
    let job = crate::job::fetch_checkpoint(url, dest);
    let same_job = JobCheckpoint::load(dest).is_some_and(|saved| saved.matches(&job.identity));
    if !(same_job && raw.exists()) {
        require_new_dataset(&raw)?;
        if !same_job {
            // The rest of another address does not continue this one.
            durable::remove_file(&updater::download::part_path(&raw));
        }
        job.save()?;
        crate::dataset::download_dataset(url, &raw)?;
    }
    let report = ingest_file(&raw, &ready)
        .map_err(|error| format!("could not read the download {}: {error}", raw.display()))?;
    if raw != dest {
        durable::remove_file(&raw);
    }
    JobCheckpoint::clear(dest);
    Ok(report)
}

/// Converts a dump into a dataset that does not exist yet.
pub fn decode_to_new(input: &Path, output: &Path, format: DatasetFormat) -> Result<usize, String> {
    require_new_dataset(output)?;
    let positions = formats::load_positions_from_path(input)?;
    formats::write_positions(output, &positions, format)?;
    Ok(positions.len())
}

/// Mixes several datasets into one that does not exist yet.
pub fn merge_to_new(
    data: &str,
    mix_weights: &str,
    seed: u64,
    output: &Path,
    format: DatasetFormat,
) -> Result<usize, String> {
    require_new_dataset(output)?;
    let positions = crate::dataset::load_mixed_positions(data, mix_weights, seed)?;
    formats::write_positions(output, &positions, format)?;
    Ok(positions.len())
}

/// Training data can take days to collect, so no job writes over a file.
fn require_new_dataset(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Err(format!(
            "{} already exists; choose another file name",
            path.display()
        ));
    }
    Ok(())
}

pub fn ingest_bytes(bytes: &[u8]) -> Result<Vec<TrainingPosition>, String> {
    formats::decode_bytes(bytes)
}

fn is_mujrim_text(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    text.lines().any(|line| {
        crate::dataset::parse_training_line(line)
            .ok()
            .flatten()
            .is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::gzip_bytes;

    fn start_line() -> &'static str {
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1|12|0.5\n"
    }

    #[test]
    fn ready_path_strips_compression_suffixes() {
        assert_eq!(
            ready_path_for(Path::new("dumps/training.1.gz")),
            Path::new("dumps/training.1.txt")
        );
        assert_eq!(ready_path_for(Path::new("data.txt")), Path::new("data.txt"));
    }

    #[test]
    fn ingest_converts_gzip_text_to_plain_dataset() {
        let dir = std::env::temp_dir();
        let raw = dir.join(format!("mujrim-ingest-{}.gz", std::process::id()));
        let ready = dir.join(format!("mujrim-ingest-{}.txt", std::process::id()));
        std::fs::write(&raw, gzip_bytes(start_line().as_bytes()).unwrap()).unwrap();
        let report = ingest_file(&raw, &ready).unwrap();
        let text = std::fs::read_to_string(&ready).unwrap();
        let _ = std::fs::remove_file(&raw);
        let _ = std::fs::remove_file(&ready);
        assert!(report.converted);
        assert_eq!(report.positions, 1);
        assert!(text.contains("|12|"));
    }

    #[test]
    fn ingest_skips_rewrite_when_already_mujrim_text() {
        let path =
            std::env::temp_dir().join(format!("mujrim-ingest-ready-{}.txt", std::process::id()));
        std::fs::write(&path, start_line()).unwrap();
        let report = ingest_file(&path, &path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(!report.converted);
        assert_eq!(report.positions, 1);
    }

    fn temporary_folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("mujrim-ingest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// Nothing listens here, so every download fails at once.
    fn closed_port() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/data.gz", listener.local_addr().unwrap())
    }

    #[test]
    fn a_failed_fetch_reports_it_and_leaves_the_dataset_alone() {
        let folder = temporary_folder("failed-fetch");
        let dataset = folder.join("data.txt");
        std::fs::write(&dataset, start_line()).unwrap();
        for name in ["data.txt", "data.gz"] {
            let error = fetch_and_ingest(&closed_port(), &folder.join(name)).unwrap_err();
            assert!(error.contains("already exists"), "{error}");
        }
        assert!(fetch_and_ingest(&closed_port(), &folder.join("new.txt")).is_err());
        assert!(!folder.join("new.txt").exists());
        assert_eq!(std::fs::read_to_string(&dataset).unwrap(), start_line());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_interrupted_conversion_uses_the_finished_download() {
        let folder = temporary_folder("resume");
        let dest = folder.join("data.txt");
        let url = closed_port();
        crate::job::fetch_checkpoint(&url, &dest).save().unwrap();
        let download = folder.join("data.txt.download");
        std::fs::write(&download, start_line()).unwrap();
        assert!(
            fetch_and_ingest("http://127.0.0.1:1/other", &dest).is_err(),
            "the download of another address is not this dataset"
        );
        crate::job::fetch_checkpoint(&url, &dest).save().unwrap();
        let report = fetch_and_ingest(&url, &dest).unwrap();
        assert_eq!(report.positions, 1);
        assert_eq!(formats::load_positions_from_path(&dest).unwrap().len(), 1);
        assert!(!download.exists());
        assert!(!JobCheckpoint::path_for(&dest).exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_partial_download_of_another_address_is_not_continued() {
        let folder = temporary_folder("partial");
        let dest = folder.join("data.txt");
        let part = updater::download::part_path(&folder.join("data.txt.download"));
        let url = closed_port();
        crate::job::fetch_checkpoint(&url, &dest).save().unwrap();
        std::fs::write(&part, "half").unwrap();
        assert!(fetch_and_ingest(&url, &dest).is_err());
        assert!(part.exists(), "the same address continues");
        assert!(fetch_and_ingest("http://127.0.0.1:1/other", &dest).is_err());
        assert!(!part.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn decode_and_merge_never_write_over_a_file() {
        let folder = temporary_folder("overwrite");
        let source = folder.join("source.txt");
        std::fs::write(&source, start_line()).unwrap();
        let sources = source.to_str().unwrap();
        let format = DatasetFormat::MujrimText;
        assert!(decode_to_new(&source, &source, format).is_err());
        assert!(merge_to_new(sources, "", 1, &source, format).is_err());
        assert_eq!(std::fs::read_to_string(&source).unwrap(), start_line());

        assert_eq!(decode_to_new(&source, &folder.join("a.txt"), format), Ok(1));
        assert_eq!(
            merge_to_new(sources, "", 1, &folder.join("b.txt"), format),
            Ok(1)
        );
        std::fs::remove_dir_all(folder).unwrap();
    }
}
