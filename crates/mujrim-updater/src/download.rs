//! Shared HTTP Range-resume downloads for networks, tablebases and training data.
//!
//! A download survives a dropped connection and a power cut. Bytes go to a
//! `.part` file that is synced every `SYNC_INTERVAL`; the synced length is
//! recorded beside it, and a restart discards anything past that length because
//! a power cut can leave unwritten blocks at the tail.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};

const SYNC_INTERVAL: u64 = 64 << 20;
const REPORT_INTERVAL: u64 = 1 << 20;
const MAX_HASH_FAILURES: u32 = 3;
/// More than any file here has. One whose size nobody tells may not fill the disk.
const MOST_BYTES: u64 = 16 << 30;

pub fn part_path(dest: &Path) -> PathBuf {
    dest.with_extension(format!(
        "{}.part",
        dest.extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("download")
    ))
}

fn synced_path(part: &Path) -> PathBuf {
    let mut name = part.as_os_str().to_owned();
    name.push(".synced");
    PathBuf::from(name)
}

pub fn resume_len(part: &Path) -> u64 {
    part.metadata().map(|metadata| metadata.len()).unwrap_or(0)
}

/// Bytes of `part` that are known to be on disk. A part without a record came
/// from a tool that keeps none, so its whole length counts.
fn durable_len(part: &Path) -> u64 {
    let len = resume_len(part);
    match fs::read_to_string(synced_path(part)) {
        Ok(text) => text
            .trim()
            .parse::<u64>()
            .map_or(0, |synced| synced.min(len)),
        Err(_) => len,
    }
}

fn record_synced(part: &Path, file: &File, len: u64) -> std::io::Result<()> {
    file.sync_data()?;
    let record = synced_path(part);
    let staged = record.with_extension("synced.tmp");
    let mut out = File::create(&staged)?;
    write!(out, "{len}")?;
    out.sync_all()?;
    fs::rename(staged, record)
}

fn discard(part: &Path) {
    let _ = fs::remove_file(part);
    let _ = fs::remove_file(synced_path(part));
}

/// Waits until a file is on the disk.
pub fn sync_file(path: &Path) -> std::io::Result<()> {
    // Windows does this only for those who may write into the file.
    let mut options = File::options();
    options.read(true).write(cfg!(windows));
    options.open(path)?.sync_all()
}

/// Renames a complete part into place and makes the rename itself durable.
fn finalize(part: &Path, dest: &Path) -> std::io::Result<()> {
    sync_file(part)?;
    fs::rename(part, dest)?;
    let _ = fs::remove_file(synced_path(part));
    #[cfg(unix)]
    if let Some(parent) = dest.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

pub fn validate_size(actual: u64, expected: Option<u64>) -> Result<(), String> {
    if let Some(expected) = expected
        && actual != expected
    {
        return Err(format!("incomplete download: {actual} of {expected} bytes"));
    }
    Ok(())
}

/// Whether trying again can help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    Transient(String),
    Permanent(String),
    /// Somebody asked for the end of it. What has arrived is kept.
    Stopped,
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transient(message) | Self::Permanent(message) => f.write_str(message),
            Self::Stopped => f.write_str("stopped"),
        }
    }
}

fn disk_error(action: &str, error: &std::io::Error) -> FetchError {
    FetchError::Permanent(format!("{action}: {error}"))
}

pub(crate) fn client() -> Result<Client, String> {
    // The blocking client applies `timeout` to each read, not to the whole body.
    Client::builder()
        .user_agent("mujrim-updater/1.0.0")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

pub fn download_url(url: &str, dest: &Path, expected_size: Option<u64>) -> Result<(), String> {
    download_url_with_progress(url, dest, expected_size, |_, _| {})
}

pub fn download_url_with_progress(
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    on_progress: impl FnMut(u64, Option<u64>),
) -> Result<(), String> {
    download_resumable_with_progress(&client()?, url, dest, expected_size, on_progress)
}

pub fn download_resumable(
    client: &Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
) -> Result<(), String> {
    download_resumable_with_progress(client, url, dest, expected_size, |_, _| {})
}

pub fn download_resumable_with_progress(
    client: &Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    on_progress: impl FnMut(u64, Option<u64>),
) -> Result<(), String> {
    let stop = AtomicBool::new(false);
    download_until(client, url, dest, expected_size, on_progress, &stop)
        .map_err(|error| error.to_string())
}

/// Like [`download_resumable_with_progress`], but ends with [`FetchError::Stopped`] soon after
/// `stop` is set. The part that has arrived stays, and the next download goes on after it.
pub fn download_until(
    client: &Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    on_progress: impl FnMut(u64, Option<u64>),
    stop: &AtomicBool,
) -> Result<(), FetchError> {
    download_checked(client, url, dest, expected_size, on_progress, stop, |_| {
        Ok(())
    })
}

/// Like [`download_until`], but what has arrived gets its name only if `check` finds nothing wrong
/// with it. Otherwise it is deleted.
pub(crate) fn download_checked(
    client: &Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    mut on_progress: impl FnMut(u64, Option<u64>),
    stop: &AtomicBool,
    check: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), FetchError> {
    let part = part_path(dest);
    fetch_part(client, url, &part, expected_size, &mut on_progress, stop)?;
    if let Err(problem) = check(&part) {
        discard(&part);
        return Err(FetchError::Permanent(format!("{url} {problem}")));
    }
    finalize(&part, dest).map_err(|e| disk_error("Finalize file", &e))
}

/// Compares a file with its published checksum.
pub(crate) fn check_sha256(file: &Path, sha256: &str) -> Result<(), String> {
    match sha256_file(file) {
        Ok(actual) if actual == sha256 => Ok(()),
        Ok(_) => Err("does not match its published checksum".to_owned()),
        Err(error) => Err(format!("could not be checked: {error}")),
    }
}

/// One attempt at completing `part`. Everything received so far is kept when it
/// fails, so the next attempt continues from there.
fn fetch_part(
    client: &Client,
    url: &str,
    part: &Path,
    expected_size: Option<u64>,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
    stop: &AtomicBool,
) -> Result<(), FetchError> {
    if stop.load(Ordering::Relaxed) {
        return Err(FetchError::Stopped);
    }
    let mut resume_at = durable_len(part);
    if expected_size.is_some_and(|expected| resume_at > expected) {
        discard(part);
        resume_at = 0;
    }
    if resume_at > 0 && expected_size == Some(resume_at) {
        truncate(part, resume_at).map_err(|e| disk_error("Truncate partial file", &e))?;
        on_progress(resume_at, expected_size);
        return Ok(());
    }

    let mut request = client.get(url);
    if resume_at > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={resume_at}-"));
    }
    let mut response = request
        .send()
        .map_err(|e| FetchError::Transient(format!("Request failed for {url}: {e}")))?;
    let status = response.status();

    if status == StatusCode::RANGE_NOT_SATISFIABLE && resume_at > 0 {
        // The part already holds the whole file, or it belongs to another one.
        if content_range_total(&response) == Some(resume_at) {
            return Ok(());
        }
        discard(part);
        return Err(FetchError::Transient(format!(
            "{url} no longer matches the partial file; starting again"
        )));
    }
    if !status.is_success() {
        let message = format!("HTTP {status} for {url}");
        let retry = status.is_server_error()
            || status == StatusCode::TOO_MANY_REQUESTS
            || status == StatusCode::REQUEST_TIMEOUT;
        return Err(if retry {
            FetchError::Transient(message)
        } else {
            FetchError::Permanent(message)
        });
    }

    let resumed = resume_at > 0 && status == StatusCode::PARTIAL_CONTENT;
    let start = if resumed { resume_at } else { 0 };
    let expected = expected_size.or(response.content_length().map(|remaining| start + remaining));

    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(part)
        .map_err(|e| disk_error("Create partial file", &e))?;
    file.set_len(start)
        .and_then(|()| file.seek(SeekFrom::Start(start)))
        .and_then(|_| record_synced(part, &file, start))
        .map_err(|e| disk_error("Prepare partial file", &e))?;

    let most = expected.unwrap_or(MOST_BYTES);
    let mut buffer = vec![0u8; 1 << 18].into_boxed_slice();
    let mut written = start;
    let mut reported = start;
    let mut synced = start;
    on_progress(written, expected);
    let outcome = loop {
        if stop.load(Ordering::Relaxed) {
            break Err(FetchError::Stopped);
        }
        let n = match response.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => break Err(FetchError::Transient(format!("Read: {error}"))),
        };
        if written + n as u64 > most {
            discard(part);
            return Err(FetchError::Permanent(format!(
                "{url} sends more than {most} bytes"
            )));
        }
        if let Err(error) = file.write_all(&buffer[..n]) {
            break Err(disk_error("Write", &error));
        }
        written += n as u64;
        if written - reported >= REPORT_INTERVAL {
            on_progress(written, expected);
            reported = written;
        }
        if written - synced >= SYNC_INTERVAL {
            if let Err(error) = record_synced(part, &file, written) {
                break Err(disk_error("Sync partial file", &error));
            }
            synced = written;
        }
    };
    let saved = record_synced(part, &file, written);
    if written != reported {
        on_progress(written, expected);
    }
    outcome?;
    saved.map_err(|e| disk_error("Sync partial file", &e))?;
    validate_size(written, expected).map_err(FetchError::Transient)
}

fn truncate(part: &Path, len: u64) -> std::io::Result<()> {
    let file = OpenOptions::new().write(true).open(part)?;
    file.set_len(len)?;
    file.sync_all()
}

fn content_range_total(response: &reqwest::blocking::Response) -> Option<u64> {
    response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)?
        .to_str()
        .ok()?
        .rsplit('/')
        .next()?
        .parse()
        .ok()
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20].into_boxed_slice();
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// A file whose exact contents are known in advance.
#[derive(Debug, Clone, Copy)]
pub struct PinnedFile<'a> {
    pub url: &'a str,
    pub size: u64,
    pub sha256: &'a str,
}

/// Pause between attempts: doubles from `first` up to `max`.
#[derive(Debug, Clone, Copy)]
pub struct Backoff {
    pub first: Duration,
    pub max: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            first: Duration::from_secs(1),
            max: Duration::from_secs(60),
        }
    }
}

/// Downloads `file` to `dest`, waiting out network outages for as long as they
/// last. `dest` appears only once its checksum matches, so its presence means
/// it is complete.
pub fn download_pinned(
    file: PinnedFile<'_>,
    dest: &Path,
    backoff: Backoff,
    mut on_progress: impl FnMut(u64, Option<u64>),
    mut on_retry: impl FnMut(&str, Duration),
) -> Result<(), String> {
    if dest
        .metadata()
        .is_ok_and(|metadata| metadata.len() == file.size)
    {
        return Ok(());
    }
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("Create {}: {e}", parent.display()))?;
    }
    let client = client()?;
    let part = part_path(dest);
    let mut pause = backoff.first;
    let mut hash_failures = 0;
    let never = AtomicBool::new(false);
    loop {
        let before = resume_len(&part);
        let size = Some(file.size);
        match fetch_part(&client, file.url, &part, size, &mut on_progress, &never) {
            Ok(()) => {
                let actual = sha256_file(&part).map_err(|e| format!("Checksum: {e}"))?;
                if actual == file.sha256 {
                    return finalize(&part, dest).map_err(|e| format!("Finalize file: {e}"));
                }
                discard(&part);
                hash_failures += 1;
                if hash_failures == MAX_HASH_FAILURES {
                    return Err(format!(
                        "{} failed its checksum {hash_failures} times (expected {}, got {actual})",
                        file.url, file.sha256
                    ));
                }
                on_retry("checksum mismatch; downloading again", Duration::ZERO);
            }
            Err(error @ (FetchError::Permanent(_) | FetchError::Stopped)) => {
                return Err(error.to_string());
            }
            Err(FetchError::Transient(message)) => {
                if resume_len(&part) > before {
                    pause = backoff.first;
                }
                on_retry(&message, pause);
                std::thread::sleep(pause);
                pause = (pause * 2).min(backoff.max);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_path_keeps_the_original_extension() {
        assert_eq!(
            part_path(Path::new("ateed.nnue")),
            PathBuf::from("ateed.nnue.part")
        );
        assert_eq!(
            part_path(Path::new("sf_current.nnue")),
            PathBuf::from("sf_current.nnue.part")
        );
    }

    #[test]
    fn resume_len_is_zero_when_the_part_file_is_missing() {
        assert_eq!(
            resume_len(Path::new("/nonexistent/mujrim-ateed.bin.part")),
            0
        );
    }

    #[test]
    fn validate_size_rejects_truncated_payloads() {
        assert!(validate_size(17_327_452, Some(17_327_452)).is_ok());
        assert!(
            validate_size(100, Some(17_327_452))
                .unwrap_err()
                .contains("incomplete download")
        );
        assert!(validate_size(12, None).is_ok());
    }

    #[test]
    fn download_url_fails_fast_when_the_host_refuses_the_connection() {
        let dest = std::env::temp_dir().join("mujrim-dataset-refuse.txt");
        let error = download_url("http://127.0.0.1:1/mujrim-dataset.txt", &dest, None).unwrap_err();
        assert!(error.contains("Request failed") || error.contains("HTTP"));
    }

    #[test]
    fn resume_len_reads_an_existing_part_file() {
        let path = std::env::temp_dir().join("mujrim-ateed-resume.bin.part");
        std::fs::write(&path, [0u8; 64]).unwrap();
        assert_eq!(resume_len(&path), 64);
        let _ = std::fs::remove_file(&path);
    }

    /// Serves `body` with Range support. Each entry of `script` handles one
    /// connection; after the script runs out, requests are served normally.
    enum Reply {
        CutAfter(usize),
        Status(&'static str),
        Corrupt,
        Trickle(Duration),
        /// Without a length and without an end.
        Endless,
    }

    fn serve(body: Vec<u8>, script: Vec<Reply>) -> (String, std::sync::mpsc::Receiver<u64>) {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
        let (sender, starts) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut script = script.into_iter();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut start = None;
                for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                    let line = line.unwrap().to_ascii_lowercase();
                    if let Some(range) = line.strip_prefix("range: bytes=") {
                        start = range.trim_end_matches('-').parse::<usize>().ok();
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let from = start.unwrap_or(0);
                let _ = sender.send(from as u64);
                let reply = script.next();
                if let Some(Reply::Status(status)) = reply {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    continue;
                }
                if from >= body.len() {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    continue;
                }
                if matches!(reply, Some(Reply::Endless)) {
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                    while stream.write_all(&body).is_ok() {}
                    continue;
                }
                let mut payload = body[from..].to_vec();
                let status = if start.is_some() {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                match reply {
                    Some(Reply::CutAfter(n)) => payload.truncate(n),
                    Some(Reply::Corrupt) => payload[0] ^= 0xff,
                    Some(Reply::Trickle(pause)) => {
                        for chunk in payload.chunks(payload.len() / 5 + 1) {
                            let _ = stream.write_all(chunk);
                            std::thread::sleep(pause);
                        }
                        continue;
                    }
                    _ => {}
                }
                let _ = stream.write_all(&payload);
            }
        });
        (url, starts)
    }

    fn workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mujrim-dl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn body() -> Vec<u8> {
        (0..300_000u32).map(|i| (i * 31 % 251) as u8).collect()
    }

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    const FAST: Backoff = Backoff {
        first: Duration::from_millis(1),
        max: Duration::from_millis(4),
    };

    fn fetch(url: &str, bytes: &[u8], dest: &Path) -> Result<u32, String> {
        let mut retries = 0;
        download_pinned(
            PinnedFile {
                url,
                size: bytes.len() as u64,
                sha256: &sha(bytes),
            },
            dest,
            FAST,
            |_, _| {},
            |_, _| retries += 1,
        )
        .map(|()| retries)
    }

    #[test]
    fn dropped_connections_resume_from_the_received_bytes() {
        let dir = workspace("drop");
        let (url, starts) = serve(
            body(),
            vec![
                Reply::CutAfter(100_000),
                Reply::Status("503 Service Unavailable"),
                Reply::CutAfter(50_000),
            ],
        );
        let dest = dir.join("a.binpack");
        assert_eq!(fetch(&url, &body(), &dest).unwrap(), 3);
        assert_eq!(fs::read(&dest).unwrap(), body());
        assert_eq!(
            starts.try_iter().collect::<Vec<_>>(),
            [0, 100_000, 100_000, 150_000]
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "sidecars remain");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_power_cut_discards_bytes_past_the_synced_length() {
        let dir = workspace("power");
        let dest = dir.join("a.binpack");
        let part = part_path(&dest);
        let mut torn = body()[..120_000].to_vec();
        torn.extend_from_slice(&[0; 40_000]);
        fs::write(&part, torn).unwrap();
        fs::write(synced_path(&part), "120000").unwrap();
        let (url, starts) = serve(body(), vec![]);
        fetch(&url, &body(), &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body());
        assert_eq!(starts.try_iter().collect::<Vec<_>>(), [120_000]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_complete_part_is_verified_and_renamed_without_the_network() {
        let dir = workspace("complete");
        let dest = dir.join("a.binpack");
        fs::write(part_path(&dest), body()).unwrap();
        fetch("http://127.0.0.1:1/none", &body(), &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_complete_part_of_unknown_size_is_accepted_on_416() {
        let dir = workspace("416");
        let dest = dir.join("a.bin");
        fs::write(part_path(&dest), body()).unwrap();
        let (url, _) = serve(body(), vec![]);
        download_url(&url, &dest, None).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_payloads_are_downloaded_again_and_never_published() {
        let dir = workspace("corrupt");
        let dest = dir.join("a.binpack");
        let (url, _) = serve(body(), vec![Reply::Corrupt]);
        assert_eq!(fetch(&url, &body(), &dest).unwrap(), 1);
        assert_eq!(fs::read(&dest).unwrap(), body());

        let other = dir.join("b.binpack");
        let script = (0..3).map(|_| Reply::Corrupt).collect();
        let (url, _) = serve(body(), script);
        assert!(
            fetch(&url, &body(), &other)
                .unwrap_err()
                .contains("checksum")
        );
        assert!(!other.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_without_an_end_is_given_up() {
        let dir = workspace("endless");
        let dest = dir.join("a.binpack");
        let (url, _) = serve(body(), vec![Reply::Endless, Reply::Endless]);
        let error = fetch(&url, &body(), &dest).unwrap_err();
        assert!(error.contains("more than 300000 bytes"), "{error}");
        let error = download_url(&url, &dest, Some(1_000_000)).unwrap_err();
        assert!(error.contains("more than 1000000 bytes"), "{error}");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "nothing is left");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stopped_download_keeps_its_part_and_goes_on_after_it() {
        let dir = workspace("stop");
        let dest = dir.join("a.bin");
        let (url, starts) = serve(body(), vec![Reply::Trickle(Duration::from_millis(50))]);
        let client = client().unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        std::thread::spawn({
            let (stop, part) = (stop.clone(), part_path(&dest));
            move || {
                while resume_len(&part) == 0 {
                    std::thread::sleep(Duration::from_millis(1));
                }
                stop.store(true, Ordering::Relaxed);
            }
        });
        let ended = download_until(&client, &url, &dest, None, |_, _| {}, &stop);
        assert_eq!(ended, Err(FetchError::Stopped));
        assert!(!dest.exists(), "an unfinished file must not look complete");
        let kept = resume_len(&part_path(&dest));
        assert!(kept > 0 && kept < body().len() as u64, "{kept}");
        download_resumable(&client, &url, &dest, None).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body());
        assert_eq!(starts.iter().take(2).collect::<Vec<_>>(), [0, kept]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_file_fails_at_once() {
        let dir = workspace("404");
        let (url, _) = serve(body(), vec![Reply::Status("404 Not Found")]);
        let error = fetch(&url, &body(), &dir.join("a.binpack")).unwrap_err();
        assert!(error.contains("404"), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_client_timeout_covers_each_read_rather_than_the_whole_body() {
        let dir = workspace("slow");
        let dest = dir.join("a.bin");
        let (url, _) = serve(body(), vec![Reply::Trickle(Duration::from_millis(120))]);
        let client = Client::builder()
            .timeout(Duration::from_millis(400))
            .build()
            .unwrap();
        download_resumable(&client, &url, &dest, None).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body());
        let _ = fs::remove_dir_all(dir);
    }
}
