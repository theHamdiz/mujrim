//! Syzygy tablebase download manager.
//!
//! Supports downloading 3-7 piece endgame tablebases from the Lichess mirror.
//! Both WDL (.rtbw) and DTZ (.rtbz) files are downloaded.
//!
//! Default download path: `./syzygy/` relative to the engine working directory.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::download::{FetchError, download_checked};

/// Base URL for Syzygy downloads (Lichess mirror).
const BASE_URL: &str = "https://tablebase.lichess.ovh/tables/standard";
const BASE_URL_345: &str = "https://tablebase.lichess.ovh/tables/standard/3-4-5-wdl";
const BASE_URL_6: &str = "https://tablebase.lichess.ovh/tables/standard/6-wdl";
const BASE_URL_7: &str = "https://tablebase.lichess.ovh/tables/standard/7";

/// Default Syzygy directory (relative to engine working directory).
pub const DEFAULT_SYZYGY_DIR: &str = "syzygy";

/// Progress callback: (current_file_index, total_files, file_name, status).
pub type ProgressCallback = Box<dyn Fn(usize, usize, &str, DownloadStatus) + Send>;

/// Download status for a single file.
#[derive(Debug, Clone)]
pub enum DownloadStatus {
    /// File already exists, skipped.
    Skipped,
    /// Download started.
    Downloading,
    /// Download completed successfully.
    Done,
    /// Download failed with error message.
    Failed(String),
}

/// Which piece counts to download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyzygyPieceSet {
    /// 3-4-5 pieces (~1 GB)
    Standard,
    /// 3-4-5-6 pieces (~150 GB)
    Extended,
    /// 3-4-5-6-7 pieces (~16.7 TiB; impractical for most users)
    Full,
}

impl std::fmt::Display for SyzygyPieceSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Standard => write!(f, "3-4-5 pieces (~1 GB)"),
            Self::Extended => write!(f, "3-4-5-6 pieces (~150 GB)"),
            Self::Full => write!(f, "3-4-5-6-7 pieces (~16.7 TiB)"),
        }
    }
}

/// Summary of a download operation.
#[derive(Debug, Clone)]
pub struct DownloadSummary {
    pub total_files: usize,
    pub downloaded: usize,
    pub skipped: usize,
    pub failed: usize,
    /// Whether it ended because somebody asked for it.
    pub stopped: bool,
    pub target_dir: PathBuf,
}

/// Get the default Syzygy directory path.
pub fn default_syzygy_path() -> PathBuf {
    crate::packaged_folder(DEFAULT_SYZYGY_DIR, "MUJRIM_SYZYGY")
}

/// Whether a link names a table and nothing else: it becomes the name of a file.
fn is_table(link: &str) -> bool {
    let name = link
        .strip_suffix(".rtbw")
        .or_else(|| link.strip_suffix(".rtbz"));
    name.is_some_and(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphabetic()))
}

/// A table on the mirror.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Remote {
    name: String,
    url: String,
    /// What the index of its folder says, if it does.
    size: Option<u64>,
}

/// Whether a file begins as a table of its kind does. Engines read tables with little doubt.
fn check_table(file: &Path, name: &str) -> Result<(), String> {
    let wanted = if name.ends_with(".rtbw") {
        [0x71, 0xE8, 0x23, 0x5D]
    } else {
        [0xD7, 0x66, 0x0C, 0xA5]
    };
    let mut found = [0; 4];
    File::open(file)
        .and_then(|mut file| file.read_exact(&mut found))
        .map_err(|error| format!("could not be checked: {error}"))?;
    if found == wanted {
        Ok(())
    } else {
        Err("is not an endgame table".to_owned())
    }
}

/// Get all table names for the requested piece count set.
pub fn table_names(piece_set: SyzygyPieceSet) -> Vec<(&'static str, &'static str)> {
    let mut tables = Vec::new();

    // 3-piece tables
    for name in TABLES_3 {
        tables.push((*name, BASE_URL_345));
    }
    // 4-piece tables
    for name in TABLES_4 {
        tables.push((*name, BASE_URL_345));
    }
    // 5-piece tables
    for name in TABLES_5 {
        tables.push((*name, BASE_URL_345));
    }

    if piece_set == SyzygyPieceSet::Extended || piece_set == SyzygyPieceSet::Full {
        for name in TABLES_6 {
            tables.push((*name, BASE_URL_6));
        }
    }

    if piece_set == SyzygyPieceSet::Full {
        for name in TABLES_7 {
            tables.push((*name, BASE_URL_7));
        }
    }

    tables
}

/// Download Syzygy tablebases to the specified directory.
///
/// Returns a summary of what was downloaded.
pub fn download_tables(
    dest_dir: &Path,
    piece_set: SyzygyPieceSet,
    progress: Option<ProgressCallback>,
) -> Result<DownloadSummary, String> {
    download_tables_until(dest_dir, piece_set, progress, &AtomicBool::new(false))
}

/// Like [`download_tables`], but ends soon after `stop` is set. The next download goes on with
/// the file that was not finished.
pub fn download_tables_until(
    dest_dir: &Path,
    piece_set: SyzygyPieceSet,
    progress: Option<ProgressCallback>,
    stop: &AtomicBool,
) -> Result<DownloadSummary, String> {
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Failed to create directory {}: {e}", dest_dir.display()))?;

    let client = crate::download::client()?;

    let files = remote_files(&client, piece_set)?;
    Ok(fetch_files(&client, files, dest_dir, progress, stop))
}

fn fetch_files(
    client: &reqwest::blocking::Client,
    files: Vec<Remote>,
    dest_dir: &Path,
    progress: Option<ProgressCallback>,
    stop: &AtomicBool,
) -> DownloadSummary {
    let total_files = files.len();
    let mut stopped = false;
    let mut downloaded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    for (file_idx, remote) in files.into_iter().enumerate() {
        let file_name = remote.name;
        let file_idx = file_idx + 1;
        let file_path = dest_dir.join(&file_name);

        if file_path.exists() && check_table(&file_path, &file_name).is_ok() {
            skipped += 1;
            if let Some(ref cb) = progress {
                cb(file_idx, total_files, &file_name, DownloadStatus::Skipped);
            }
            continue;
        }

        if let Some(ref cb) = progress {
            cb(
                file_idx,
                total_files,
                &file_name,
                DownloadStatus::Downloading,
            );
        }

        let arrived = download_checked(
            client,
            &remote.url,
            &file_path,
            remote.size,
            |_, _| {},
            stop,
            |file| check_table(file, &file_name),
        );
        match arrived {
            Ok(()) => {
                downloaded += 1;
                if let Some(ref cb) = progress {
                    cb(file_idx, total_files, &file_name, DownloadStatus::Done);
                }
            }
            Err(FetchError::Stopped) => {
                stopped = true;
                break;
            }
            Err(error) => {
                let e = error.to_string();
                failed += 1;
                if let Some(ref cb) = progress {
                    cb(file_idx, total_files, &file_name, DownloadStatus::Failed(e));
                }
            }
        }
    }

    DownloadSummary {
        total_files,
        downloaded,
        skipped,
        failed,
        stopped,
        target_dir: dest_dir.to_path_buf(),
    }
}

/// Check how many tables exist in a directory.
pub fn check_installed(dir: &Path) -> (usize, usize) {
    if !dir.exists() {
        return (0, 0);
    }
    let rtbw = fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "rtbw"))
                .count()
        })
        .unwrap_or(0);
    let rtbz = fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "rtbz"))
                .count()
        })
        .unwrap_or(0);
    (rtbw, rtbz)
}

/// Get the total disk usage of a Syzygy directory.
pub fn disk_usage(dir: &Path) -> u64 {
    if !dir.exists() {
        return 0;
    }
    fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

fn remote_files(
    client: &reqwest::blocking::Client,
    piece_set: SyzygyPieceSet,
) -> Result<Vec<Remote>, String> {
    let mut indexes = vec![
        format!("{BASE_URL}/3-4-5-wdl/"),
        format!("{BASE_URL}/3-4-5-dtz/"),
    ];
    if matches!(piece_set, SyzygyPieceSet::Extended | SyzygyPieceSet::Full) {
        indexes.push(format!("{BASE_URL}/6-wdl/"));
        indexes.push(format!("{BASE_URL}/6-dtz/"));
    }
    if piece_set == SyzygyPieceSet::Full {
        let root = fetch_index(client, &format!("{BASE_URL}/7/"))?;
        for directory in extract_links(&root, |link| link.ends_with('/') && link != "../") {
            indexes.push(format!("{BASE_URL}/7/{directory}"));
        }
    }

    let mut files = Vec::new();
    for index in indexes {
        let page = fetch_index(client, &index)?;
        for name in extract_links(&page, is_table) {
            files.push(Remote {
                name: name.to_owned(),
                url: format!("{index}{name}"),
                size: listed_size(&page, name),
            });
        }
    }
    files.sort_by(|left, right| left.url.cmp(&right.url));
    files.dedup_by(|left, right| left.url == right.url);
    if files.is_empty() {
        return Err("official mirror returned no Syzygy files".to_owned());
    }
    Ok(files)
}

fn fetch_index(client: &reqwest::blocking::Client, url: &str) -> Result<String, String> {
    let response = client
        .get(url)
        .send()
        .map_err(|e| format!("Index request failed for {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Index request failed for {url}: HTTP {}",
            response.status()
        ));
    }
    response
        .text()
        .map_err(|e| format!("Index read failed for {url}: {e}"))
}

fn extract_links(page: &str, accept: impl Fn(&str) -> bool) -> Vec<&str> {
    page.split("href=\"")
        .skip(1)
        .filter_map(|tail| tail.split_once('"').map(|(link, _)| link))
        .filter(|link| accept(link))
        .collect()
}

/// The last column of the line with this link, which is its size in bytes.
fn listed_size(page: &str, link: &str) -> Option<u64> {
    let (_, after) = page.split_once(&format!("href=\"{link}\""))?;
    after
        .lines()
        .next()?
        .split_whitespace()
        .next_back()?
        .parse()
        .ok()
}

// ═══════════════════════════════════════════════════════════════
// Table name lists — complete Syzygy endgame tables
// ═══════════════════════════════════════════════════════════════

const TABLES_3: &[&str] = &["KBvK", "KNvK", "KPvK", "KQvK", "KRvK"];

const TABLES_4: &[&str] = &[
    "KBBvK", "KBNvK", "KBPvK", "KBvKB", "KBvKN", "KBvKP", "KNNvK", "KNPvK", "KNvKN", "KNvKP",
    "KPPvK", "KPvKP", "KQBvK", "KQNvK", "KQPvK", "KQvKB", "KQvKN", "KQvKP", "KQvKQ", "KQvKR",
    "KRBvK", "KRNvK", "KRPvK", "KRvKB", "KRvKN", "KRvKP", "KRvKR",
];

const TABLES_5: &[&str] = &[
    // 4v1
    "KBBBvK", "KBBNvK", "KBBPvK", "KBNNvK", "KBNPvK", "KBPPvK", "KNNNvK", "KNNPvK", "KNPPvK",
    "KPPPvK", "KQBBvK", "KQBNvK", "KQBPvK", "KQNNvK", "KQNPvK", "KQPPvK", "KQQBvK", "KQQNvK",
    "KQQPvK", "KQQQvK", "KQQRvK", "KQRBvK", "KQRNvK", "KQRPvK", "KQRRvK", "KRBBvK", "KRBNvK",
    "KRBPvK", "KRNNvK", "KRNPvK", "KRPPvK", "KRRBvK", "KRRNvK", "KRRPvK", "KRRRvK",
    // 3v2
    "KBBvKB", "KBBvKN", "KBBvKP", "KBBvKQ", "KBBvKR", "KBNvKB", "KBNvKN", "KBNvKP", "KBNvKQ",
    "KBNvKR", "KBPvKB", "KBPvKN", "KBPvKP", "KBPvKQ", "KBPvKR", "KNNvKB", "KNNvKN", "KNNvKP",
    "KNNvKQ", "KNNvKR", "KNPvKB", "KNPvKN", "KNPvKP", "KNPvKQ", "KNPvKR", "KPPvKB", "KPPvKN",
    "KPPvKP", "KPPvKQ", "KPPvKR", "KQBvKQ", "KQBvKR", "KQNvKQ", "KQNvKR", "KQPvKQ", "KQPvKR",
    "KQQvKQ", "KQQvKR", "KQRvKQ", "KQRvKR", "KRBvKQ", "KRBvKR", "KRNvKQ", "KRNvKR", "KRPvKB",
    "KRPvKN", "KRPvKP", "KRPvKQ", "KRPvKR", "KRRvKQ", "KRRvKR",
];

// 6-piece tables — representative set (the full set has ~500+ tables)
const TABLES_6: &[&str] = &[
    // 5v1
    "KBBBBvK", "KBBBNvK", "KBBBPvK", "KBBNNvK", "KBBNPvK", "KBBPPvK", "KBNNNvK", "KBNNPvK",
    "KBNPPvK", "KBPPPvK", "KNNNNvK", "KNNNPvK", "KNNPPvK", "KNPPPvK", "KPPPPvK", "KQBBBvK",
    "KQBBNvK", "KQBBPvK", "KQBNNvK", "KQBNPvK", "KQBPPvK", "KQNNNvK", "KQNNPvK", "KQNPPvK",
    "KQPPPvK", "KQQBBvK", "KQQBNvK", "KQQBPvK", "KQQNNvK", "KQQNPvK", "KQQPPvK", "KQQQBvK",
    "KQQQNvK", "KQQQPvK", "KQQQQvK", "KQQQRvK", "KQQRBvK", "KQQRNvK", "KQQRPvK", "KQQRRvK",
    "KQRBBvK", "KQRBNvK", "KQRBPvK", "KQRNNvK", "KQRNPvK", "KQRPPvK", "KQRRBvK", "KQRRNvK",
    "KQRRPvK", "KQRRRvK", "KRBBBvK", "KRBBNvK", "KRBBPvK", "KRBNNvK", "KRBNPvK", "KRBPPvK",
    "KRNNNvK", "KRNNPvK", "KRNPPvK", "KRPPPvK", "KRRBBvK", "KRRBNvK", "KRRBPvK", "KRRNNvK",
    "KRRNPvK", "KRRPPvK", "KRRRBvK", "KRRRNvK", "KRRRPvK", "KRRRRvK",
    // 4v2 (most common/important)
    "KBBBvKB", "KBBBvKN", "KBBBvKP", "KBBBvKQ", "KBBBvKR", "KBBNvKB", "KBBNvKN", "KBBNvKP",
    "KBBNvKQ", "KBBNvKR", "KBBPvKB", "KBBPvKN", "KBBPvKP", "KBBPvKQ", "KBBPvKR", "KBNNvKB",
    "KBNNvKN", "KBNNvKP", "KBNNvKQ", "KBNNvKR", "KBNPvKB", "KBNPvKN", "KBNPvKP", "KBNPvKQ",
    "KBNPvKR", "KBPPvKB", "KBPPvKN", "KBPPvKP", "KBPPvKQ", "KBPPvKR", "KNNNvKB", "KNNNvKN",
    "KNNNvKP", "KNNNvKQ", "KNNNvKR", "KNNPvKB", "KNNPvKN", "KNNPvKP", "KNNPvKQ", "KNNPvKR",
    "KNPPvKB", "KNPPvKN", "KNPPvKP", "KNPPvKQ", "KNPPvKR", "KPPPvKB", "KPPPvKN", "KPPPvKP",
    "KPPPvKQ", "KPPPvKR", "KQBBvKB", "KQBBvKN", "KQBBvKP", "KQBBvKQ", "KQBBvKR", "KQBNvKB",
    "KQBNvKN", "KQBNvKP", "KQBNvKQ", "KQBNvKR", "KQBPvKB", "KQBPvKN", "KQBPvKP", "KQBPvKQ",
    "KQBPvKR", "KQNNvKB", "KQNNvKN", "KQNNvKP", "KQNNvKQ", "KQNNvKR", "KQNPvKB", "KQNPvKN",
    "KQNPvKP", "KQNPvKQ", "KQNPvKR", "KQPPvKB", "KQPPvKN", "KQPPvKP", "KQPPvKQ", "KQPPvKR",
    "KQQBvKB", "KQQBvKN", "KQQBvKP", "KQQBvKQ", "KQQBvKR", "KQQNvKB", "KQQNvKN", "KQQNvKP",
    "KQQNvKQ", "KQQNvKR", "KQQPvKB", "KQQPvKN", "KQQPvKP", "KQQPvKQ", "KQQPvKR", "KQQQvKB",
    "KQQQvKN", "KQQQvKP", "KQQQvKQ", "KQQQvKR", "KQQRvKB", "KQQRvKN", "KQQRvKP", "KQQRvKQ",
    "KQQRvKR", "KQRBvKB", "KQRBvKN", "KQRBvKP", "KQRBvKQ", "KQRBvKR", "KQRNvKB", "KQRNvKN",
    "KQRNvKP", "KQRNvKQ", "KQRNvKR", "KQRPvKB", "KQRPvKN", "KQRPvKP", "KQRPvKQ", "KQRPvKR",
    "KQRRvKB", "KQRRvKN", "KQRRvKP", "KQRRvKQ", "KQRRvKR", "KRBBvKB", "KRBBvKN", "KRBBvKP",
    "KRBBvKQ", "KRBBvKR", "KRBNvKB", "KRBNvKN", "KRBNvKP", "KRBNvKQ", "KRBNvKR", "KRBPvKB",
    "KRBPvKN", "KRBPvKP", "KRBPvKQ", "KRBPvKR", "KRNNvKB", "KRNNvKN", "KRNNvKP", "KRNNvKQ",
    "KRNNvKR", "KRNPvKB", "KRNPvKN", "KRNPvKP", "KRNPvKQ", "KRNPvKR", "KRPPvKB", "KRPPvKN",
    "KRPPvKP", "KRPPvKQ", "KRPPvKR", "KRRBvKB", "KRRBvKN", "KRRBvKP", "KRRBvKQ", "KRRBvKR",
    "KRRNvKB", "KRRNvKN", "KRRNvKP", "KRRNvKQ", "KRRNvKR", "KRRPvKB", "KRRPvKN", "KRRPvKP",
    "KRRPvKQ", "KRRPvKR", "KRRRvKB", "KRRRvKN", "KRRRvKP", "KRRRvKQ", "KRRRvKR",
    // 3v3 (most important)
    "KBBvKBB", "KBBvKBN", "KBBvKBP", "KBBvKNN", "KBBvKNP", "KBBvKPP", "KBBvKQB", "KBBvKQN",
    "KBBvKQP", "KBBvKRB", "KBBvKRN", "KBBvKRP", "KBBvKRR", "KBNvKBN", "KBNvKBP", "KBNvKNN",
    "KBNvKNP", "KBNvKPP", "KBNvKQB", "KBNvKQN", "KBNvKQP", "KBNvKRB", "KBNvKRN", "KBNvKRP",
    "KBNvKRR", "KBPvKBP", "KBPvKNN", "KBPvKNP", "KBPvKPP", "KBPvKQB", "KBPvKQN", "KBPvKQP",
    "KBPvKRB", "KBPvKRN", "KBPvKRP", "KBPvKRR", "KNNvKNN", "KNNvKNP", "KNNvKPP", "KNNvKQB",
    "KNNvKQN", "KNNvKQP", "KNNvKRB", "KNNvKRN", "KNNvKRP", "KNNvKRR", "KNPvKNP", "KNPvKPP",
    "KNPvKQB", "KNPvKQN", "KNPvKQP", "KNPvKRB", "KNPvKRN", "KNPvKRP", "KNPvKRR", "KPPvKPP",
    "KPPvKQB", "KPPvKQN", "KPPvKQP", "KPPvKRB", "KPPvKRN", "KPPvKRP", "KPPvKRR", "KQBvKQB",
    "KQBvKQN", "KQBvKQP", "KQBvKRB", "KQBvKRN", "KQBvKRP", "KQBvKRR", "KQNvKQN", "KQNvKQP",
    "KQNvKRB", "KQNvKRN", "KQNvKRP", "KQNvKRR", "KQPvKQP", "KQPvKRB", "KQPvKRN", "KQPvKRP",
    "KQPvKRR", "KQQvKQQ", "KQQvKQR", "KQQvKRR", "KQRvKQR", "KQRvKRR", "KRBvKRB", "KRBvKRN",
    "KRBvKRP", "KRBvKRR", "KRNvKRN", "KRNvKRP", "KRNvKRR", "KRPvKRP", "KRPvKRR", "KRRvKRR",
];

// 7-piece tables — only the most critical endings (full set is enormous)
const TABLES_7: &[&str] = &[
    // Pawn endings (most practical)
    "KPPPPvKP", "KPPPPvKN", "KPPPPvKB", "KPPPPvKR", "KPPPPvKQ", "KPPPvKPP", "KPPPvKNP", "KPPPvKBP",
    "KPPvKPPP", // Rook endings (most common in practice)
    "KRPPPvKR", "KRPPvKRP", "KRPvKRPP", "KRRPvKRR", "KRRvKRRP", // Queen endings
    "KQPPPvKQ", "KQPPvKQP", "KQPvKQPP", // Rook vs minor + pawns
    "KRPPvKBP", "KRPPvKNP", "KRPvKBPP", "KRPvKNPP", "KRBPvKRP", "KRNPvKRP",
    // Common practical endings
    "KBPPPvKB", "KBPPPvKN", "KNPPPvKB", "KNPPPvKN", "KBPPvKBP", "KBPPvKNP", "KNPPvKBP", "KNPPvKNP",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_download_asks_for_no_more_files() {
        let dir = std::env::temp_dir().join(format!("mujrim-tb-stop-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Nothing listens there, so a request would count as a failure.
        let files = ["KQvK.rtbw", "KRvK.rtbw"].map(|name| Remote {
            name: name.to_owned(),
            url: format!("http://127.0.0.1:1/{name}"),
            size: None,
        });
        let client = crate::download::client().unwrap();
        let stop = AtomicBool::new(true);
        let summary = fetch_files(&client, files.to_vec(), &dir, None, &stop);
        assert!(summary.stopped);
        assert_eq!((summary.downloaded, summary.failed), (0, 0));
        stop.store(false, std::sync::atomic::Ordering::Relaxed);
        let summary = fetch_files(&client, files.to_vec(), &dir, None, &stop);
        assert!(!summary.stopped);
        assert_eq!(summary.failed, 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_tables_of_the_listed_size_are_accepted() {
        use std::io::{BufRead, BufReader, Write};
        const WHOLE: &[u8] = &[0x71, 0xE8, 0x23, 0x5D, 1, 2, 3, 4];
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\n");
                let _ = stream.write_all(WHOLE);
            }
        });
        let dir = std::env::temp_dir().join(format!("mujrim-tb-magic-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let page = "<a href=\"KQvK.rtbw\">KQvK.rtbw</a>   07-Dec-2013 02:14      8\n\
                    <a href=\"KRvK.rtbw\">KRvK.rtbw</a>   07-Dec-2013 02:14      7\n\
                    <a href=\"KPvK.rtbz\">KPvK.rtbz</a>   07-Dec-2013 02:14      -\n";
        let files: Vec<_> = extract_links(page, is_table)
            .into_iter()
            .map(|name| Remote {
                name: name.to_owned(),
                url: format!("{root}/{name}"),
                size: listed_size(page, name),
            })
            .collect();
        let sizes: Vec<_> = files.iter().map(|file| file.size).collect();
        assert_eq!(sizes, [Some(8), Some(7), None]);
        // One that is here already and is no table does not count.
        fs::write(dir.join("KQvK.rtbw"), "<html>").unwrap();
        let client = crate::download::client().unwrap();
        let fetch = || fetch_files(&client, files.clone(), &dir, None, &AtomicBool::new(false));
        let sum = fetch();
        assert_eq!((sum.downloaded, sum.skipped, sum.failed), (1, 0, 2));
        assert_eq!(fs::read(dir.join("KQvK.rtbw")).unwrap(), WHOLE);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(fetch().skipped, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_table_counts() {
        let standard = table_names(SyzygyPieceSet::Standard);
        assert!(
            standard.len() >= 100,
            "Should have 100+ tables for 3-4-5 piece"
        );

        let extended = table_names(SyzygyPieceSet::Extended);
        assert!(
            extended.len() > standard.len(),
            "6-piece set should be larger"
        );

        let full = table_names(SyzygyPieceSet::Full);
        assert!(full.len() > extended.len(), "7-piece set should be largest");
    }

    #[test]
    fn test_default_path() {
        let path = default_syzygy_path();
        assert_eq!(path.to_str().unwrap(), "syzygy");
    }

    #[test]
    fn test_check_installed_empty() {
        let (wdl, dtz) = check_installed(Path::new("/nonexistent/path"));
        assert_eq!(wdl, 0);
        assert_eq!(dtz, 0);
    }

    #[test]
    fn only_the_names_of_tables_become_files() {
        assert!(is_table("KQvK.rtbw") && is_table("KRPvKR.rtbz"));
        for link in [
            "../../KQvK.rtbw",
            "/etc/KQvK.rtbw",
            "a\\b.rtbz",
            ".rtbw",
            "KQvK.rtbw?x",
            "C:x.rtbz",
        ] {
            assert!(!is_table(link), "{link}");
        }
    }
}
