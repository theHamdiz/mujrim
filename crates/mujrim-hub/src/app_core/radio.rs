//! Internet radio: finds stations in the open directory of radio-browser.info and plays their
//! streams. A thread of its own reads and decodes; what is heard never waits for the network.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{Error, ErrorKind, Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use mujrim_study::durable;
use reqwest::Url;
use reqwest::blocking::{Client, Response};
use reqwest::redirect::{Attempt, Policy};
use serde::{Deserialize, Serialize};

use super::{background, storage};

const DIRECTORY: &str = "https://all.api.radio-browser.info/json/stations/search";
const MOST_FOUND: usize = 30;
/// Samples in a block and blocks that wait: about four seconds of sound.
const BLOCK: usize = 4_096;
const WAITING: usize = 90;
/// How long a stream may say nothing.
const PATIENCE: Duration = Duration::from_secs(20);
/// Tries in a row before a station is given up.
const TRIES: u32 = 6;
const MOST_LETTERS: usize = 80;
const LARGEST_LIST: u64 = 64 * 1024;
/// Of the stations that fit some words.
const LARGEST_ANSWER: u64 = 4 * 1024 * 1024;
/// Addresses that a station may lead to, one after the other.
const MOST_STEPS: usize = 10;
/// More than any sound card plays.
const HIGHEST_RATE: u32 = 384_000;
const MOST_CHANNELS: u16 = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Station {
    pub name: String,
    pub url: String,
}

/// What a station is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    Connecting,
    /// With the name of the song, when the station says it.
    Playing(Option<String>),
    /// It was lost and is looked for again.
    Lost,
    Failed(String),
}

/// Text from elsewhere, on one line and not longer than a line.
fn tidy(text: &str) -> String {
    let plain: String = text
        .chars()
        .map(|letter| if letter.is_control() { ' ' } else { letter })
        .collect();
    let words = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    match words.char_indices().nth(MOST_LETTERS) {
        Some((end, _)) => format!("{}…", words[..end].trim_end()),
        None => words,
    }
}

fn is_address(text: &str) -> bool {
    text.starts_with("https://") || text.starts_with("http://")
}

/// Stations whose name or kind fits `words`, the most heard first. An address is a station itself.
pub fn find(words: &str) -> Result<Vec<Station>, String> {
    let words = words.trim();
    if is_address(words) {
        let name = words.split("//").nth(1).unwrap_or(words);
        return Ok(vec![Station {
            name: tidy(name.trim_end_matches('/')),
            url: words.to_owned(),
        }]);
    }
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for field in ["tag", "name"] {
        let answer = client()?
            .get(DIRECTORY)
            .query(&[
                (field, words),
                ("limit", "60"),
                ("order", "clickcount"),
                ("reverse", "true"),
                ("hidebroken", "true"),
            ])
            .send()
            .and_then(Response::error_for_status)
            .ok()
            .and_then(|answer| {
                let mut text = String::new();
                answer.take(LARGEST_ANSWER).read_to_string(&mut text).ok()?;
                Some(text)
            })
            .ok_or("The list of stations cannot be reached.")?;
        for station in stations(&answer)? {
            if found.len() < MOST_FOUND && !found.contains(&station) {
                found.push(station);
            }
        }
    }
    Ok(found)
}

/// The stations of an answer that can be played here.
fn stations(answer: &str) -> Result<Vec<Station>, String> {
    #[derive(Deserialize)]
    struct Entry {
        name: String,
        url_resolved: String,
        codec: String,
        #[serde(default)]
        hls: u8,
    }
    let entries: Vec<Entry> = serde_json::from_str(answer)
        .map_err(|_| "The list of stations cannot be read.".to_owned())?;
    Ok(entries
        .into_iter()
        .filter(|entry| {
            entry.hls == 0
                && matches!(entry.codec.as_str(), "MP3" | "AAC")
                && is_address(&entry.url_resolved)
        })
        .map(|entry| Station {
            name: tidy(&entry.name),
            url: entry.url_resolved,
        })
        .filter(|station| !station.name.is_empty())
        .collect())
}

pub(super) fn client() -> Result<Client, String> {
    Client::builder()
        .user_agent(concat!("Mujrim/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(PATIENCE)
        // For each piece that is read, not for the whole stream.
        .timeout(PATIENCE)
        .redirect(Policy::custom(|next| {
            let begin = next.previous().first();
            if begin.is_some_and(|begin| leads_home(begin, next.url())) {
                return next.error("a station may not lead into the home network");
            }
            within_limit(next)
        }))
        .build()
        .map_err(|error| error.to_string())
}

fn within_limit(next: Attempt) -> reqwest::redirect::Action {
    if next.previous().len() > MOST_STEPS {
        next.error("the station leads from one address to the next")
    } else {
        next.follow()
    }
}

/// Whether a station elsewhere sends the app to this computer or its network, where a request can
/// do harm. Somebody's own station there may do so.
fn leads_home(from: &Url, to: &Url) -> bool {
    is_at_home(to) && !is_at_home(from)
}

fn is_at_home(url: &Url) -> bool {
    let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (host, port)
        .to_socket_addrs()
        .is_ok_and(|mut found| found.any(|address| is_private(address.ip())))
}

fn is_private(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => {
            // 100.64.0.0/10 is shared by the customers of a provider, and by some private networks.
            let shared = address & Ipv4Addr::new(255, 192, 0, 0) == Ipv4Addr::new(100, 64, 0, 0);
            shared
                || address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || address.is_unspecified()
        }
        IpAddr::V6(address) => {
            address.is_loopback()
                || address.is_unspecified()
                || address.is_unique_local()
                || address.is_unicast_link_local()
        }
    }
}

thread_local! {
    /// The station that this thread reads, and the file for its address if that brings the app
    /// down.
    static READS: RefCell<Option<(PathBuf, String)>> = const { RefCell::new(None) };
}

fn mark_file() -> PathBuf {
    storage::data_dir().join("radio-broke-it")
}

/// A panic in this thread, which ends the app, leaves the address of the station behind for the
/// next start.
fn blame(file: PathBuf, url: &str) {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let others = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            let _ = READS.try_with(|reads| {
                if let Ok(reads) = reads.try_borrow()
                    && let Some((file, url)) = reads.as_ref()
                {
                    let _ = std::fs::write(file, url);
                }
            });
            others(panic);
        }));
    });
    READS.set(Some((file, url.to_owned())));
}

/// Whether the app went down while this station was connected. Asked at the start.
pub fn broke_the_app(station: &Station) -> bool {
    left_by(&mark_file(), &station.url)
}

fn left_by(mark: &Path, url: &str) -> bool {
    durable::read_text(mark).is_some_and(|marked| marked == url)
}

/// Forgets what [`broke_the_app`] found.
pub fn forget_the_break() {
    durable::remove_file(&mark_file());
}

/// Names of songs come between the sound, after every so many bytes.
struct Stream<T> {
    source: Mutex<T>,
    /// Bytes of sound between two names, and how many are left until the next.
    every: Option<(usize, usize)>,
    song: Box<dyn FnMut(Option<String>) + Send + Sync>,
    stopped: Arc<AtomicBool>,
}

impl<T: Read> Stream<T> {
    fn read_song(&mut self) -> std::io::Result<()> {
        let source = self.source.get_mut().map_err(|_| ErrorKind::Other)?;
        let mut length = [0];
        source.read_exact(&mut length)?;
        let mut text = vec![0; usize::from(length[0]) * 16];
        source.read_exact(&mut text)?;
        let text = String::from_utf8_lossy(&text);
        if let Some(rest) = text.split_once("StreamTitle='").map(|(_, rest)| rest) {
            let name = rest.split("';").next().unwrap_or_default();
            let name = tidy(name.trim_end_matches('\0'));
            (self.song)((!name.is_empty()).then_some(name));
        }
        Ok(())
    }
}

impl<T: Read> Read for Stream<T> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        if self.stopped.load(Ordering::Relaxed) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        if let Some((every, 0)) = self.every {
            self.read_song()?;
            self.every = Some((every, every));
        }
        let most = self
            .every
            .map_or(into.len(), |(_, left)| left.min(into.len()));
        let source = self.source.get_mut().map_err(|_| ErrorKind::Other)?;
        let count = source.read(&mut into[..most])?;
        if let Some((_, left)) = &mut self.every {
            *left -= count;
        }
        Ok(count)
    }
}

impl<T> Seek for Stream<T> {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Err(Error::new(ErrorKind::Unsupported, "a stream only goes on"))
    }
}

type Tell = Arc<dyn Fn(Report) + Send + Sync>;

struct Block {
    samples: Vec<f32>,
    channels: NonZero<u16>,
    rate: NonZero<u32>,
}

/// Opens a stream. A list of addresses leads to the first one in it.
fn open(client: &Client, url: &str, may_be_list: bool) -> Result<Response, String> {
    let answer = client
        .get(url)
        .header("Icy-MetaData", "1")
        .send()
        .and_then(Response::error_for_status)
        .map_err(|_| "This station does not answer.".to_owned())?;
    let kind = answer
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !(kind.contains("mpegurl") || kind.contains("scpls")) {
        return Ok(answer);
    }
    let mut text = String::new();
    answer
        .take(LARGEST_LIST)
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    let next = text.lines().find_map(|line| {
        let address = line.split_once('=').map_or(line, |(name, address)| {
            if name.starts_with("File") {
                address
            } else {
                line
            }
        });
        is_address(address.trim()).then(|| address.trim().to_owned())
    });
    match next {
        Some(next)
            if may_be_list
                && !text.contains("#EXT-X-")
                && Url::parse(url)
                    .and_then(|from| Ok(!leads_home(&from, &Url::parse(&next)?)))
                    .unwrap_or(false) =>
        {
            open(client, &next, false)
        }
        _ => Err("This kind of stream cannot be played here.".to_owned()),
    }
}

/// Plays until the stream breaks off. Says whether anything was heard.
fn play_once(
    client: &Client,
    url: &str,
    tell: &Tell,
    blocks: &SyncSender<Block>,
    stopped: &Arc<AtomicBool>,
) -> Result<bool, String> {
    let answer = open(client, url, true)?;
    let header = |name: &str| {
        answer
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    let every = header("icy-metaint").and_then(|every| every.parse().ok());
    let kind = header("content-type").unwrap_or("audio/mpeg").to_owned();
    let song = Arc::clone(tell);
    let stream = Stream {
        source: Mutex::new(answer),
        every: every.filter(|every| *every > 0).map(|every| (every, every)),
        song: Box::new(move |name| song(Report::Playing(name))),
        stopped: Arc::clone(stopped),
    };
    let sound = rodio::Decoder::builder()
        .with_data(stream)
        .with_seekable(false)
        .with_gapless(false)
        .with_mime_type(&kind)
        .build()
        .map_err(|_| "This kind of stream cannot be played here.".to_owned())?;
    if !can_be_heard(&sound) {
        return Err("This kind of stream cannot be played here.".to_owned());
    }
    tell(Report::Playing(None));
    Ok(pass_on(sound, blocks))
}

/// Nobody can hear more than this, and a station could ask for any amount of memory.
fn can_be_heard(sound: &impl rodio::Source) -> bool {
    sound.channels().get() <= MOST_CHANNELS && sound.sample_rate().get() <= HIGHEST_RATE
}

/// Hands the sound on in blocks. Says whether there was any.
fn pass_on(mut sound: impl rodio::Source, blocks: &SyncSender<Block>) -> bool {
    let mut heard = false;
    loop {
        if !can_be_heard(&sound) {
            return heard;
        }
        let (channels, rate) = (sound.channels(), sound.sample_rate());
        // A block has whole frames, and ends where the kind of sound may change.
        let most = BLOCK / usize::from(channels.get()) * usize::from(channels.get());
        let most = sound
            .current_span_len()
            .map_or(most, |left| left.clamp(1, most));
        let samples: Vec<f32> = sound.by_ref().take(most).collect();
        if samples.is_empty() {
            return heard;
        }
        heard = true;
        let block = Block {
            samples,
            channels,
            rate,
        };
        if blocks.send(block).is_err() {
            return heard;
        }
    }
}

fn run(url: &str, tell: &Tell, blocks: &SyncSender<Block>, stopped: &Arc<AtomicBool>) {
    let mut failures = 0;
    let result = client().and_then(|client| {
        loop {
            if stopped.load(Ordering::Relaxed) {
                return Ok(());
            }
            match play_once(&client, url, tell, blocks, stopped) {
                Ok(true) => failures = 1,
                // One that never worked is not asked again and again.
                Err(error) if failures == 0 => return Err(error),
                Ok(false) | Err(_) => failures += 1,
            }
            if stopped.load(Ordering::Relaxed) {
                return Ok(());
            }
            if failures > TRIES {
                return Err("The station is gone.".to_owned());
            }
            tell(Report::Lost);
            for _ in 0..4 << failures {
                if stopped.load(Ordering::Relaxed) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    });
    if let Err(error) = result
        && !stopped.load(Ordering::Relaxed)
    {
        tell(Report::Failed(error));
    }
}

/// The sound of a station. It is silent while nothing has arrived, and ends when the station is
/// given up.
pub struct Radio {
    blocks: Receiver<Block>,
    now: VecDeque<f32>,
    channels: NonZero<u16>,
    rate: NonZero<u32>,
    stopped: Arc<AtomicBool>,
}

impl Radio {
    /// Returns at once. What becomes of the station is told from another thread.
    pub fn tune_in(url: &str, tell: impl Fn(Report) + Send + Sync + 'static) -> Self {
        let (sender, blocks) = sync_channel(WAITING);
        let stopped = Arc::new(AtomicBool::new(false));
        let (flag, url) = (Arc::clone(&stopped), url.to_owned());
        let tell: Tell = Arc::new(tell);
        tell(Report::Connecting);
        let mark = mark_file();
        background::beside("radio", move || {
            blame(mark, &url);
            run(&url, &tell, &sender, &flag);
        });
        Self {
            blocks,
            now: VecDeque::new(),
            channels: NonZero::<u16>::MIN.saturating_add(1),
            rate: super::music::SAMPLE_RATE,
            stopped,
        }
    }

    /// Ends the connection, also while nobody takes the sound any more.
    pub fn end(&self) -> End {
        End(Arc::clone(&self.stopped))
    }

    /// Takes the next block, or a little silence. False at the end.
    fn refill(&mut self) -> bool {
        match self.blocks.try_recv() {
            Ok(block) => {
                self.channels = block.channels;
                self.rate = block.rate;
                self.now = block.samples.into();
                true
            }
            Err(TryRecvError::Empty) => {
                // A tenth of a second, so that a few blocks come together.
                let frames = self.rate.get() as usize / 10;
                self.now = vec![0.0; frames * usize::from(self.channels.get())].into();
                true
            }
            Err(TryRecvError::Disconnected) => false,
        }
    }
}

/// Hangs up when it is dropped.
pub struct End(Arc<AtomicBool>);

impl Drop for End {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Drop for Radio {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

impl Iterator for Radio {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.now.is_empty() && !self.refill() {
            return None;
        }
        self.now.pop_front()
    }
}

impl rodio::Source for Radio {
    fn current_span_len(&self) -> Option<usize> {
        Some(self.now.len())
    }

    fn channels(&self) -> NonZero<u16> {
        self.channels
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
pub mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::channel;

    use super::*;
    use crate::app_core::audio::encode_wav;

    /// A station on this computer that answers every request with `answer`, and its address.
    pub fn station(answer: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("an address"));
        std::thread::spawn(move || {
            for connection in listener.incoming().flatten() {
                let mut lines = BufReader::new(&connection).lines();
                while lines
                    .next()
                    .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
                {}
                let _ = (&connection).write_all(&answer);
            }
        });
        address
    }

    /// Sound with the name of a song after every 1000 bytes.
    fn sound() -> Vec<u8> {
        let samples: Vec<i16> = (0..9_000).map(|at| (at % 200 * 100) as i16).collect();
        let mut answer =
            b"HTTP/1.0 200 OK\r\nContent-Type: audio/wav\r\nicy-metaint: 1000\r\n\r\n".to_vec();
        for part in encode_wav(&samples, 22_050).chunks(1_000) {
            answer.extend_from_slice(part);
            let mut song = b"StreamTitle='The Opera - Morphy';".to_vec();
            song.resize(48, 0);
            answer.push(3);
            answer.extend(song);
        }
        answer
    }

    fn listen(url: &str) -> (Vec<Report>, Vec<f32>) {
        let (tell, told) = channel();
        let radio = Radio::tune_in(url, move |report| {
            let _ = tell.send(report);
        });
        let mut heard = Vec::new();
        for block in radio.blocks.iter() {
            heard.extend(block.samples);
            if heard.len() >= 9_000 {
                break;
            }
        }
        drop(radio);
        (told.iter().take(4).collect(), heard)
    }

    #[test]
    fn a_station_cannot_ask_for_any_amount_of_memory() {
        for rate in [HIGHEST_RATE + 1, 2_000_000_000] {
            let mut answer = b"HTTP/1.0 200 OK\r\nContent-Type: audio/wav\r\n\r\n".to_vec();
            answer.extend(encode_wav(&[1; 9_000], rate));
            let (told, heard) = listen(&station(answer));
            assert!(heard.is_empty(), "{rate}");
            assert!(matches!(told[..], [Report::Connecting, Report::Failed(_)]));
        }
    }

    #[test]
    fn a_station_is_heard_without_the_names_between_its_sound() {
        let (told, heard) = listen(&station(sound()));
        assert_eq!(heard.len(), 9_000);
        for (at, sample) in heard.iter().enumerate() {
            let sent = (at % 200 * 100) as f32 / 32_768.0;
            assert!((sample - sent).abs() < 0.001, "{at}: {sample}");
        }
        assert_eq!(told[0], Report::Connecting);
        let song = Report::Playing(Some("The Opera - Morphy".to_owned()));
        assert!(told.contains(&song), "{told:?}");
    }

    #[test]
    fn a_list_leads_to_the_station_in_it() {
        let sound = station(sound());
        for list in [
            format!("#EXTM3U\n#EXTINF:-1,Opera\n{sound}\n"),
            format!("[playlist]\nFile1={sound}\nTitle1=Opera\n"),
        ] {
            let list = format!("HTTP/1.0 200 OK\r\nContent-Type: audio/x-scpls\r\n\r\n{list}");
            assert_eq!(listen(&station(list.into_bytes())).1.len(), 9_000);
        }
    }

    #[test]
    fn what_cannot_be_played_says_so_and_ends() {
        let page = b"HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n<h1>No</h1>".to_vec();
        let gone = b"HTTP/1.0 404 Not Found\r\n\r\n".to_vec();
        for answer in [page, gone] {
            let (told, heard) = listen(&station(answer));
            assert!(heard.is_empty());
            assert!(
                matches!(told[..], [Report::Connecting, Report::Failed(_)]),
                "{told:?}"
            );
        }
    }

    #[test]
    fn a_station_that_is_left_is_hung_up() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!("http://{}", listener.local_addr().expect("an address"));
        let radio = Radio::tune_in(&url, |_| {});
        let end = radio.end();
        let (mut line, _) = listener.accept().expect("a listener");
        line.set_read_timeout(Some(Duration::from_secs(20)))
            .expect("patience");
        // An answer that comes before the question is refused.
        let mut question = BufReader::new(&line).lines();
        while question
            .next()
            .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
        {}
        let head = b"HTTP/1.0 200 OK\r\nContent-Type: audio/wav\r\n\r\n";
        line.write_all(head).expect("sent");
        line.write_all(&encode_wav(&[7; 200_000], 22_050))
            .expect("sent");
        radio.blocks.recv().expect("sound");
        // The sound card is still there, as if it took its time.
        drop(end);
        while radio.blocks.recv().is_ok() {}
        // The address is free again: nothing reads at the other end.
        let broken = (0..1_000).any(|_| {
            std::thread::sleep(Duration::from_millis(5));
            line.write_all(&[0; 65_536]).is_err()
        });
        assert!(broken, "the line stays open");
    }

    #[test]
    fn a_station_that_ends_the_app_is_known_at_the_next_start() {
        let station = Station {
            name: "Opera".to_owned(),
            url: "http://127.0.0.1:1/live".to_owned(),
        };
        std::fs::create_dir_all(storage::data_dir()).expect("a folder");
        let (file, url) = (mark_file(), station.url.clone());
        let read = |breaks: bool| {
            let (file, url) = (file.clone(), url.clone());
            let thread = std::thread::spawn(move || {
                blame(file, &url);
                assert!(!breaks, "a damaged stream");
            });
            thread.join().is_err()
        };
        assert!(!read(false) && !broke_the_app(&station));
        assert!(read(true) && broke_the_app(&station));
        forget_the_break();
        assert!(!broke_the_app(&station));
    }

    #[test]
    fn a_station_elsewhere_does_not_lead_home() {
        let url = |host: &str| Url::parse(&format!("http://{host}/live")).expect("an address");
        let away = url("93.184.215.14");
        for home in [
            "127.0.0.1:631",
            "localhost:80",
            "192.168.1.1",
            "10.0.0.7",
            "100.100.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "[::1]",
            "[fd00::1]",
            "[fe80::1]",
            "[::ffff:192.168.1.1]",
        ] {
            assert!(leads_home(&away, &url(home)), "{home}");
            assert!(!leads_home(&url("192.168.1.9:8000"), &url(home)), "{home}");
        }
        for other in ["1.1.1.1", "100.128.0.1", "[2606:4700::1111]"] {
            assert!(!leads_home(&away, &url(other)), "{other}");
        }
    }

    #[test]
    fn a_station_may_have_moved() {
        let moved = format!(
            "HTTP/1.0 302 Found\r\nLocation: {}\r\n\r\n",
            station(sound())
        );
        assert_eq!(listen(&station(moved.into_bytes())).1.len(), 9_000);
    }

    #[test]
    fn a_silent_station_does_not_stop_the_sound() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!("http://{}", listener.local_addr().expect("an address"));
        let radio = Radio::tune_in(&url, |_| {});
        let begin = std::time::Instant::now();
        assert!(radio.take(200_000).all(|sample| sample == 0.0));
        assert!(begin.elapsed() < Duration::from_secs(2));
    }

    /// `MUJRIM_STATION=<kind, name or address> cargo test -p mujrim-hub real_station -- --ignored
    /// --nocapture` plays five seconds of the first one into nothing.
    #[test]
    #[ignore = "asks the internet"]
    fn a_real_station_is_heard() {
        let words = std::env::var("MUJRIM_STATION").expect("MUJRIM_STATION");
        let found = find(&words).expect("stations");
        for station in found.iter().take(4) {
            let radio = Radio::tune_in(&station.url, |report| eprintln!("  {report:?}"));
            eprintln!("{}", station.name);
            let (mut heard, mut length) = (0.0f32, 0.0);
            for block in radio.blocks.iter() {
                length += block.samples.len() as f32
                    / f32::from(block.channels.get())
                    / block.rate.get() as f32;
                heard = block
                    .samples
                    .iter()
                    .fold(heard, |most, now| most.max(now.abs()));
                if length > 5.0 {
                    break;
                }
            }
            eprintln!("  {length:.1} s, loudest {heard:.2}");
        }
    }

    #[test]
    fn only_stations_that_can_be_played_are_offered() {
        let answer = r#"[
            {"name":" Jazz\n FM ","url_resolved":"https://a.example/1","codec":"MP3","hls":0},
            {"name":"Film","url_resolved":"https://a.example/2","codec":"AAC","hls":1},
            {"name":"Other","url_resolved":"https://a.example/3","codec":"OGG","hls":0},
            {"name":"File","url_resolved":"file:///etc/passwd","codec":"MP3","hls":0},
            {"name":"","url_resolved":"https://a.example/4","codec":"MP3","hls":0}
        ]"#;
        let found = stations(answer).expect("stations");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Jazz FM");
        assert!(stations("<html>").is_err());
        let own = find(" https://radio.example/live/ ").expect("an address");
        assert_eq!(own[0].name, "radio.example/live");
        assert_eq!(find("  ").expect("nothing"), []);
        assert!(tidy(&"ä ".repeat(300)).chars().count() <= MOST_LETTERS + 1);
    }
}
