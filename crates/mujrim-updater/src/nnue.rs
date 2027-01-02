//! Downloads the networks that our engines and Lc0 read.
//!
//! Each has an `id` that stays when a new network replaces it. One that an engine of ours reads is
//! saved under the name its authors published it with, which is where the engine looks for it.
//!
//! `networks.json` beside them notes where each file came from, so that a newer one is noticed.
//! A name that says what is inside needs no note.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::download::{FetchError, check_sha256, download_checked, sha256_file};

/// Default NNUE directory (relative to engine working directory).
pub const DEFAULT_NNUE_DIR: &str = "nnue";

/// Manifest filename stored alongside network files.
pub const MANIFEST_FILE: &str = "networks.json";

/// Progress callback: (file_name, status).
pub type ProgressCallback = Box<dyn Fn(&str, DownloadStatus) + Send>;

/// Download status for a single file.
#[derive(Debug, Clone)]
pub enum DownloadStatus {
    /// File already exists, skipped.
    Skipped,
    /// Download started (with expected size in bytes, 0 if unknown).
    Downloading(u64),
    /// Download completed successfully.
    Done,
    /// Download failed with error message.
    Failed(String),
}

/// Outcome for downloading one network file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadOutcome {
    Downloaded,
    Skipped,
}

// ═══════════════════════════════════════════════════════════════════
// Network definition
// ═══════════════════════════════════════════════════════════════════

/// A network that can be downloaded.
#[derive(Debug, Clone)]
pub struct NnueNetwork {
    // ── Identity ──
    /// Stable canonical id: `{engine}_{variant}`, e.g. `"sf_current"`.
    /// Used as the primary lookup key. Never changes.
    pub id: &'static str,
    /// Human-friendly display name shown in the UI.
    pub name: &'static str,
    /// Engine family (for grouping), e.g. `"Stockfish"`.
    pub engine: &'static str,

    // ── Technical ──
    /// Architecture description, e.g. `"HalfKAv2_hm SFNNv10 (big net)"`.
    pub architecture: &'static str,
    /// Download URL (may change when a new net is released).
    pub url: &'static str,
    /// The name of the file here.
    pub filename: &'static str,
    /// Original upstream filename for provenance, e.g. `"nn-1a298aa575a0.nnue"`.
    /// Updated alongside the URL when the engine ships a new net.
    pub upstream_name: &'static str,
    /// File size in bytes.
    pub approx_size: u64,
    /// Checksum of the file, in lowercase. Nothing else is accepted.
    pub sha256: &'static str,
    /// Approximate ELO strength rating (from CCRL or engine author estimates).
    pub elo: u32,
}

// ═══════════════════════════════════════════════════════════════════
// Network registry
// ═══════════════════════════════════════════════════════════════════

/// Every network that can be downloaded. Akimbo's is small enough to lie inside `mujrim-ak`.
pub const NETWORKS: &[NnueNetwork] = &[
    NnueNetwork {
        id: "threat_v60",
        name: "Reckless v60",
        engine: "Reckless",
        architecture: "piece+threat FT→768→768×8→16→32→1",
        url: "https://github.com/codedeliveryservice/RecklessNetworks/releases/download/networks/v60-7f587dfb.nnue",
        filename: "v60-7f587dfb.nnue",
        upstream_name: "v60-7f587dfb.nnue",
        approx_size: 63_266_880,
        sha256: "7f587dfb1fe5d74d53909328afa6fd51650c8c7f45907602db7fbb1e52948c61",
        elo: 3612,
    },
    NnueNetwork {
        id: "sf_current",
        name: "Stockfish 19",
        engine: "Stockfish",
        architecture: "HalfKAv2_hm+FullThreats+PP_3Wide 86896→1024→32→32→1",
        url: "https://tests.stockfishchess.org/api/nn/nn-1a298aa575a0.nnue",
        filename: "nn-1a298aa575a0.nnue",
        upstream_name: "nn-1a298aa575a0.nnue",
        approx_size: 98_511_183,
        sha256: "1a298aa575a085434d29027978dc36867fe9c5bcea9376654b7a8eba1e52dfc2",
        elo: 3642,
    },
    NnueNetwork {
        id: "viri_default",
        name: "Viridithas v109 sandhi",
        engine: "Viridithas",
        architecture: "(704×16hm + (59808+4560)hm → 1024)×2 → (32 → 32×2 → 1)×8",
        url: "https://github.com/cosmobobak/viridithas-networks/releases/download/v109/sandhi-s2-b200.nnue.zst",
        filename: "sandhi-s2-b200.nnue.zst",
        upstream_name: "sandhi-s2-b200.nnue.zst",
        approx_size: 52_442_657,
        sha256: "066c172e22c25ee3d3b4084ad44ff761426f906a9c536cabd0127d17413d0585",
        elo: 3550,
    },
    NnueNetwork {
        id: "obs_default",
        name: "Obsidian net87perm",
        engine: "Obsidian",
        architecture: "768→1536→16→32→1 (13 king buckets, 8 output buckets)",
        url: "https://github.com/gab8192/Obsidian-nets/releases/download/nets/net87perm.bin",
        filename: "net87perm.bin",
        upstream_name: "net87perm.bin",
        approx_size: 30_905_920,
        sha256: "26cc34cc2f8df06d2c0c0cc0c2fade6cd354326c5c73e363fa6284d3e3362b16",
        elo: 3600,
    },
    NnueNetwork {
        id: "plenty_default",
        name: "PlentyChess 0178r",
        engine: "PlentyChess",
        architecture: "768×12 + 4560 pawn-pair + 59808 threat → 640 → 16 → 32 → 1 ×8",
        url: "https://github.com/Yoshie2000/PlentyNetworks/releases/download/0178r/0178r.bin",
        filename: "0178r.bin",
        upstream_name: "0178r.bin",
        approx_size: 47_804_242,
        sha256: "663e0531ac71c6c7c6d3bc4f1fac923bf69136f9786fa1da5c4ac25382aee54b",
        elo: 3600,
    },
    NnueNetwork {
        id: "lc0_bt4",
        name: "Lc0 BT4-it332",
        engine: "Lc0",
        architecture: "BT4 1024×15×32h transformer (official TCEC/CCC .pb.gz, not in-process NNUE)",
        url: "https://storage.lczero.org/files/networks-contrib/BT4-1024x15x32h-swa-6147500-policytune-332.pb.gz",
        filename: "lc0_bt4.pb.gz",
        upstream_name: "BT4-1024x15x32h-swa-6147500-policytune-332.pb.gz",
        approx_size: 382_645_315,
        sha256: "e6ada9d6c4a769bfab3aa0848d82caeb809aa45f83e6c605fc58a31d21bdd618",
        elo: 3750,
    },
    NnueNetwork {
        id: "lc0_default",
        name: "Lc0 T1-256x10 distilled SWA",
        engine: "Lc0",
        architecture: "T1-256x10 transformer (official lc0 .pb.gz, not in-process NNUE)",
        url: "https://storage.lczero.org/files/networks-contrib/t1-256x10-distilled-swa-2432500.pb.gz",
        filename: "lc0_default.pb.gz",
        upstream_name: "t1-256x10-distilled-swa-2432500.pb.gz",
        approx_size: 37_118_673,
        sha256: "bc27a6cae8ad36f2b9a80a6ad9dabb0d6fda25b1e7f481a79bc359e14f563406",
        elo: 3600,
    },
    NnueNetwork {
        id: "lc0_t1_512",
        name: "Lc0 T1-512x15x8h distilled SWA",
        engine: "Lc0",
        architecture: "T1-512x15x8h transformer (official lc0 .pb.gz, not in-process NNUE)",
        url: "https://storage.lczero.org/files/networks-contrib/t1-512x15x8h-distilled-swa-3395000.pb.gz",
        filename: "lc0_t1_512.pb.gz",
        upstream_name: "t1-512x15x8h-distilled-swa-3395000.pb.gz",
        approx_size: 149_758_071,
        sha256: "1fdb1519e5b02e03f1d9201ec8eb95f640e32cc6459a4f14c0eab6890dc097e8",
        elo: 3640,
    },
];

// ═══════════════════════════════════════════════════════════════════
// Manifest — tracks what was downloaded for update detection
// ═══════════════════════════════════════════════════════════════════

/// Record of a single downloaded network, persisted in `networks.json`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct InstalledNetwork {
    /// Canonical id matching the registry entry.
    pub id: String,
    /// The URL used when this file was last downloaded.
    pub url: String,
    /// The upstream_name at the time of download.
    pub upstream_name: String,
    /// Canonical filename on disk.
    pub filename: String,
    /// ISO 8601 timestamp of when the download occurred.
    pub downloaded_at: String,
    /// File size in bytes.
    pub file_size: u64,
}

/// The full manifest: a map from canonical id → installed record.
pub type Manifest = HashMap<String, InstalledNetwork>;

/// Load the manifest from a directory, or return an empty one.
pub fn load_manifest(dir: &Path) -> Manifest {
    let path = dir.join(MANIFEST_FILE);
    if !path.exists() {
        return Manifest::new();
    }
    match fs::read_to_string(&path) {
        Ok(data) => serde_json::from_str(&data).unwrap_or_default(),
        Err(_) => Manifest::new(),
    }
}

/// Save the manifest to a directory.
pub fn save_manifest(dir: &Path, manifest: &Manifest) -> Result<(), String> {
    let path = dir.join(MANIFEST_FILE);
    let json =
        serde_json::to_string_pretty(manifest).map_err(|e| format!("JSON serialize error: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Write manifest: {e}"))?;
    Ok(())
}

/// Check whether a registered network has a newer version available.
///
/// Compares the manifest's `url` and `upstream_name` against the current
/// registry. If they differ (or the file isn't in the manifest), the net
/// needs updating. A file under its published name is what the name says.
pub fn needs_update(network: &NnueNetwork, manifest: &Manifest) -> bool {
    if network.filename == network.upstream_name {
        return false;
    }
    match manifest.get(network.id) {
        None => true, // not installed via manifest
        Some(entry) => entry.url != network.url || entry.upstream_name != network.upstream_name,
    }
}

/// Build an `InstalledNetwork` record for a freshly downloaded network.
fn make_manifest_entry(network: &NnueNetwork, file_size: u64) -> InstalledNetwork {
    InstalledNetwork {
        id: network.id.to_string(),
        url: network.url.to_string(),
        upstream_name: network.upstream_name.to_string(),
        filename: network.filename.to_string(),
        downloaded_at: now_iso8601(),
        file_size,
    }
}

/// Current time as ISO 8601 string (no chrono dependency).
fn now_iso8601() -> String {
    use std::time::SystemTime;
    let dur = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    // Simple epoch-seconds representation, good enough without chrono
    format!("epoch:{}", dur.as_secs())
}

// ═══════════════════════════════════════════════════════════════════
// Lookup functions
// ═══════════════════════════════════════════════════════════════════

/// Find a network by its canonical id (e.g. `"sf_current"`).
///
/// This is the **preferred lookup** — IDs are stable and unambiguous.
pub fn find_by_id(id: &str) -> Option<&'static NnueNetwork> {
    NETWORKS.iter().find(|n| n.id == id)
}

/// Find a network by filename, name, id, upstream name, or engine
/// (case-insensitive partial match). Tries exact matches first.
pub fn find_network(query: &str) -> Option<&'static NnueNetwork> {
    let q = query.to_lowercase();
    // Exact id match first (fast path)
    if let Some(net) = NETWORKS.iter().find(|n| n.id == q) {
        return Some(net);
    }
    // Exact filename / upstream_name match
    NETWORKS.iter().find(|n| {
        n.filename.to_lowercase() == q
            || n.upstream_name.to_lowercase() == q
            || n.name.to_lowercase().contains(&q)
            || n.engine.to_lowercase() == q
    })
}

/// Find all networks from a given engine (case-insensitive).
pub fn find_by_engine(engine: &str) -> Vec<&'static NnueNetwork> {
    let e = engine.to_lowercase();
    NETWORKS
        .iter()
        .filter(|n| n.engine.to_lowercase() == e)
        .collect()
}

/// Return the sorted list of distinct engine families.
pub fn list_engines() -> Vec<&'static str> {
    let mut engines: Vec<&str> = NETWORKS.iter().map(|n| n.engine).collect();
    engines.sort_unstable();
    engines.dedup();
    engines
}

// ═══════════════════════════════════════════════════════════════════
// Paths
// ═══════════════════════════════════════════════════════════════════

/// Get the resources directory (for compile-time embedded nets).
/// Returns `networks/` relative to workspace root.
pub fn resources_dir() -> PathBuf {
    PathBuf::from("networks")
}

/// Get the default NNUE directory path.
pub fn default_nnue_path() -> PathBuf {
    crate::packaged_folder(DEFAULT_NNUE_DIR, "MUJRIM_NNUE")
}

/// Whether every package brings this network.
pub(crate) fn is_packaged(filename: &str) -> bool {
    NETWORKS
        .iter()
        .any(|network| network.engine != "Lc0" && network.filename == filename)
}

/// An app of macOS has the networks it came with inside it, and not where others are downloaded to.
fn came_with_app(network: &NnueNetwork, dir: &Path) -> bool {
    is_packaged(network.filename)
        && dir == default_nnue_path()
        && crate::inside_app(DEFAULT_NNUE_DIR)
            .is_some_and(|folder| folder.join(network.filename).is_file())
}

/// Find a network by its complete content fingerprint, independent of its
/// filename or directory nesting. Scanning is bounded to protect GUI startup.
pub fn find_by_fingerprint(dir: &Path, expected_sha256: &str) -> Option<PathBuf> {
    fn visit(dir: &Path, depth: usize, expected: &str) -> Option<PathBuf> {
        if depth > 3 {
            return None;
        }
        for entry in fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = visit(&path, depth + 1, expected) {
                    return Some(found);
                }
            } else if path.is_file() && sha256_file(&path).is_ok_and(|actual| actual == expected) {
                return Some(path);
            }
        }
        None
    }

    visit(dir, 0, expected_sha256)
}

// ═══════════════════════════════════════════════════════════════════
// Downloading
// ═══════════════════════════════════════════════════════════════════

/// Summary of a download operation.
#[derive(Debug, Clone)]
pub struct DownloadSummary {
    pub total: usize,
    pub downloaded: usize,
    pub skipped: usize,
    pub failed: usize,
    /// Whether it ended because somebody asked for it.
    pub stopped: bool,
    pub updated: usize,
    pub target_dir: PathBuf,
}

/// Download a specific network to `dest_dir`.
///
/// The file is saved as `network.filename`. If the file already exists **and** the manifest shows
/// the same upstream version, it is skipped. If the upstream version
/// changed, the file is re-downloaded.
pub fn download_network(
    network: &NnueNetwork,
    dest_dir: &Path,
    progress: Option<&ProgressCallback>,
) -> Result<DownloadOutcome, String> {
    let stop = AtomicBool::new(false);
    download_network_until(network, dest_dir, progress, &stop).map_err(|error| error.to_string())
}

/// Like [`download_network`], but ends soon after `stop` is set and keeps what has arrived.
fn download_network_until(
    network: &NnueNetwork,
    dest_dir: &Path,
    progress: Option<&ProgressCallback>,
    stop: &AtomicBool,
) -> Result<DownloadOutcome, FetchError> {
    fs::create_dir_all(dest_dir).map_err(|e| {
        FetchError::Permanent(format!(
            "Failed to create directory {}: {e}",
            dest_dir.display()
        ))
    })?;

    let dest_path = dest_dir.join(network.filename);
    let mut manifest = load_manifest(dest_dir);

    // Skip if file exists AND manifest says it's the same upstream version
    let here = dest_path.exists() && !needs_update(network, &manifest);
    if here || came_with_app(network, dest_dir) {
        if let Some(cb) = progress {
            cb(network.filename, DownloadStatus::Skipped);
        }
        return Ok(DownloadOutcome::Skipped);
    }

    if let Some(cb) = progress {
        cb(
            network.filename,
            DownloadStatus::Downloading(network.approx_size),
        );
    }

    let client = crate::download::client().map_err(FetchError::Permanent)?;

    download_checked(
        &client,
        network.url,
        &dest_path,
        Some(network.approx_size),
        |_, _| {},
        stop,
        |file| check_sha256(file, network.sha256),
    )?;

    // Record in manifest
    let file_size = fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(0);
    manifest.insert(
        network.id.to_string(),
        make_manifest_entry(network, file_size),
    );
    let _ = save_manifest(dest_dir, &manifest); // best-effort

    if let Some(cb) = progress {
        cb(network.filename, DownloadStatus::Done);
    }

    Ok(DownloadOutcome::Downloaded)
}

/// Download all networks.
pub fn download_all(
    dest_dir: &Path,
    progress: Option<ProgressCallback>,
) -> Result<DownloadSummary, String> {
    download_all_until(dest_dir, progress, &AtomicBool::new(false))
}

/// Like [`download_all`], but ends soon after `stop` is set. The next download goes on with the
/// file that was not finished.
pub fn download_all_until(
    dest_dir: &Path,
    progress: Option<ProgressCallback>,
    stop: &AtomicBool,
) -> Result<DownloadSummary, String> {
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Failed to create directory {}: {e}", dest_dir.display()))?;

    let mut downloaded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut stopped = false;

    for network in NETWORKS {
        match download_network_until(network, dest_dir, progress.as_ref(), stop) {
            Ok(DownloadOutcome::Downloaded) => {
                downloaded += 1;
            }
            Ok(DownloadOutcome::Skipped) => {
                skipped += 1;
            }
            Err(FetchError::Stopped) => {
                stopped = true;
                break;
            }
            Err(error) => {
                failed += 1;
                if let Some(ref cb) = progress {
                    cb(network.filename, DownloadStatus::Failed(error.to_string()));
                }
            }
        }
    }

    Ok(DownloadSummary {
        total: NETWORKS.len(),
        downloaded,
        skipped,
        failed,
        stopped,
        updated: 0,
        target_dir: dest_dir.to_path_buf(),
    })
}

// ═══════════════════════════════════════════════════════════════════
// Status / inspection
// ═══════════════════════════════════════════════════════════════════

/// Per-network installation status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetStatus {
    /// Not downloaded.
    Missing,
    /// Downloaded, up to date with registry.
    Current,
    /// Downloaded, but registry has a newer upstream version.
    UpdateAvailable,
}

/// Check which networks are installed in a directory, with update status.
pub fn check_installed(dir: &Path) -> Vec<(&'static NnueNetwork, NetStatus)> {
    let manifest = load_manifest(dir);
    NETWORKS
        .iter()
        .map(|net| {
            let path = dir.join(net.filename);
            if came_with_app(net, dir) {
                (net, NetStatus::Current)
            } else if !path.exists() {
                (net, NetStatus::Missing)
            } else if needs_update(net, &manifest) {
                (net, NetStatus::UpdateAvailable)
            } else {
                (net, NetStatus::Current)
            }
        })
        .collect()
}

/// Get the total disk usage of the NNUE directory.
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

/// List network files in a directory (not just known ones).
pub fn list_network_files(dir: &Path) -> Vec<(String, u64)> {
    if !dir.exists() {
        return Vec::new();
    }
    fs::read_dir(dir)
        .map(|r| {
            r.filter_map(|e| e.ok())
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    name.ends_with(".bin")
                        || name.ends_with(".nnue")
                        || name.ends_with(".nnue.zst")
                        || name.ends_with(".net")
                })
                .filter_map(|e| {
                    let size = e.metadata().ok()?.len();
                    Some((e.file_name().to_string_lossy().to_string(), size))
                })
                .collect()
        })
        .unwrap_or_default()
}

// ═══════════════════════════════════════════════════════════════════
// Internal helpers
// ═══════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_network_list_not_empty() {
        assert!(!NETWORKS.is_empty());
    }

    #[test]
    fn test_default_path() {
        let path = default_nnue_path();
        assert_eq!(path.to_str().unwrap(), "nnue");
    }

    #[test]
    fn test_check_installed_empty_dir() {
        let statuses = check_installed(Path::new("/nonexistent/path"));
        assert!(statuses.iter().all(|(_, s)| *s == NetStatus::Missing));
    }

    #[test]
    fn test_network_ids_unique() {
        let mut ids: Vec<&str> = NETWORKS.iter().map(|n| n.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), NETWORKS.len(), "Duplicate IDs in NETWORKS");
    }

    #[test]
    fn test_network_filenames_unique() {
        let mut names: Vec<&str> = NETWORKS.iter().map(|n| n.filename).collect();
        names.sort();
        names.dedup();
        assert_eq!(
            names.len(),
            NETWORKS.len(),
            "Duplicate filenames in NETWORKS"
        );
    }

    #[test]
    fn test_find_by_id() {
        assert!(find_by_id("sf_current").is_some());
        assert!(find_by_id("threat_v60").is_some());
        assert!(find_by_id("viri_default").is_some());
        assert!(find_by_id("obs_default").is_some());
        assert!(find_by_id("plenty_default").is_some());
        assert!(find_by_id("lc0_bt4").is_some());
        assert!(find_by_id("lc0_default").is_some());
        assert!(find_by_id("lc0_t1_512").is_some());
        assert!(find_by_id("nonexistent").is_none());
    }

    /// The engines look for the names that the packages use.
    #[test]
    fn networks_of_our_engines_are_saved_under_the_names_in_the_packages() {
        let script = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/collect-networks.sh"
        ));
        let packed: Vec<_> = script
            .lines()
            .filter(|line| line.starts_with("place ") && !line.contains("ateed"))
            .filter_map(|line| line.split(' ').next_back())
            .collect();
        let offered: Vec<_> = NETWORKS
            .iter()
            .filter(|net| net.engine != "Lc0")
            .map(|net| net.filename)
            .collect();
        assert_eq!(offered, packed);
        assert!(packed.iter().all(|name| is_packaged(name)));
        assert!(!is_packaged("lc0_bt4.pb.gz") && !is_packaged("own.nnue"));
        for net in NETWORKS.iter().filter(|net| net.engine != "Lc0") {
            assert_eq!(net.filename, net.upstream_name);
            assert!(!needs_update(net, &Manifest::new()), "{}", net.id);
        }
    }

    #[test]
    fn the_checksums_are_those_that_the_sources_are_built_with() {
        let script = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/fetch-networks.sh"
        ));
        for net in NETWORKS {
            let plain = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
            assert!(net.sha256.len() == 64 && net.sha256.bytes().all(plain));
            let listed = script.lines().find(|line| line.ends_with(net.url));
            assert_eq!(listed.is_some(), net.engine != "Lc0", "{}", net.id);
            assert!(listed.is_none_or(|line| line.contains(net.sha256)));
        }
    }

    /// A server that answers every request with `body`.
    fn mirror(body: &'static [u8]) -> &'static str {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/net", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n"
                );
                let _ = stream.write_all(body);
            }
        });
        Box::leak(url.into_boxed_str())
    }

    #[test]
    fn a_changed_network_is_not_accepted() {
        let dir = std::env::temp_dir().join(format!("mujrim-nnue-sum-{}", std::process::id()));
        let net = NnueNetwork {
            url: mirror(b"network"),
            approx_size: 7,
            // Of "network".
            sha256: "3009be769fb8f956e8413ee9f3e0836e34968bc40457d0a10c549d2edcf00cc1",
            ..find_by_id("lc0_bt4").unwrap().clone()
        };
        let changed = NnueNetwork {
            url: mirror(b"changed"),
            ..net.clone()
        };
        let error = download_network(&changed, &dir, None).unwrap_err();
        assert!(error.contains("checksum"), "{error}");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "nothing is left");
        let fetched = download_network(&net, &dir, None);
        assert_eq!(fetched, Ok(DownloadOutcome::Downloaded));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lc0_gets_the_files_it_is_started_with() {
        let lc0 = find_by_id("lc0_bt4").expect("lc0_bt4");
        assert_eq!(lc0.filename, "lc0_bt4.pb.gz");
        assert_eq!(
            lc0.upstream_name,
            "BT4-1024x15x32h-swa-6147500-policytune-332.pb.gz"
        );
        assert_eq!(lc0.approx_size, 382_645_315);
        let lc0_small = find_by_id("lc0_default").expect("lc0_default");
        assert!(lc0_small.filename.ends_with(".pb.gz"));
    }

    #[test]
    fn test_find_network_by_id() {
        let net = find_network("sf_current").unwrap();
        assert_eq!(net.engine, "Stockfish");
    }

    #[test]
    fn test_find_network_by_upstream_name() {
        let net = find_network("nn-1a298aa575a0.nnue").unwrap();
        assert_eq!(net.id, "sf_current");
    }

    #[test]
    fn test_find_network_by_canonical_filename() {
        let net = find_network("lc0_bt4.pb.gz").unwrap();
        assert_eq!(net.id, "lc0_bt4");
    }

    #[test]
    fn test_find_by_engine() {
        let sf = find_by_engine("stockfish");
        assert_eq!(sf.len(), 1);
        assert!(sf.iter().all(|n| n.engine == "Stockfish"));
    }

    #[test]
    fn test_list_engines() {
        let engines = list_engines();
        assert!(engines.contains(&"Reckless"));
        assert!(engines.contains(&"Stockfish"));
        assert!(engines.contains(&"Viridithas"));
        assert!(engines.contains(&"Obsidian"));
        assert!(engines.contains(&"Lc0"));
    }

    #[test]
    fn test_list_network_files_empty() {
        let files = list_network_files(Path::new("/nonexistent/path"));
        assert!(files.is_empty());
    }

    #[test]
    fn test_manifest_round_trip() {
        let temp_dir = std::env::temp_dir().join("mujrim-manifest-test");
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let mut manifest = Manifest::new();
        manifest.insert(
            "sf_big".to_string(),
            InstalledNetwork {
                id: "sf_big".to_string(),
                url: "https://example.com/net.nnue".to_string(),
                upstream_name: "nn-abc123.nnue".to_string(),
                filename: "sf_big.nnue".to_string(),
                downloaded_at: "epoch:0".to_string(),
                file_size: 100,
            },
        );
        save_manifest(&temp_dir, &manifest).unwrap();

        let loaded = load_manifest(&temp_dir);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded["sf_big"].upstream_name, "nn-abc123.nnue");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_needs_update_missing() {
        let manifest = Manifest::new();
        let net = find_by_id("lc0_bt4").unwrap();
        assert!(needs_update(net, &manifest));
    }

    #[test]
    fn test_needs_update_current() {
        let net = find_by_id("lc0_bt4").unwrap();
        let mut manifest = Manifest::new();
        manifest.insert(
            net.id.to_string(),
            InstalledNetwork {
                id: net.id.to_string(),
                url: net.url.to_string(),
                upstream_name: net.upstream_name.to_string(),
                filename: net.filename.to_string(),
                downloaded_at: "epoch:0".to_string(),
                file_size: net.approx_size,
            },
        );
        assert!(!needs_update(net, &manifest));
    }

    #[test]
    fn test_needs_update_stale() {
        let net = find_by_id("lc0_bt4").unwrap();
        let mut manifest = Manifest::new();
        manifest.insert(
            net.id.to_string(),
            InstalledNetwork {
                id: net.id.to_string(),
                url: "https://old-url.example.com".to_string(),
                upstream_name: "old-name.bin".to_string(),
                filename: net.filename.to_string(),
                downloaded_at: "epoch:0".to_string(),
                file_size: net.approx_size,
            },
        );
        assert!(needs_update(net, &manifest));
    }

    #[test]
    fn test_download_network_returns_skipped_for_existing_file() {
        let temp_dir = std::env::temp_dir().join("mujrim-nnue-skip-test");
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();
        let net = find_by_id("lc0_bt4").unwrap();
        let existing = temp_dir.join(net.filename);
        fs::write(&existing, b"already here").unwrap();

        // Write a matching manifest entry so it sees no update needed
        let mut manifest = Manifest::new();
        manifest.insert(net.id.to_string(), make_manifest_entry(net, 12));
        save_manifest(&temp_dir, &manifest).unwrap();

        let outcome = download_network(net, &temp_dir, None).unwrap();
        assert_eq!(outcome, DownloadOutcome::Skipped);

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
