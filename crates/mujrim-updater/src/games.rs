//! Games that players publish on Lichess and Chess.com, by username. Neither site asks for a
//! password or a key for them.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize};

use crate::dates::day_of;
use crate::download::{self, FetchError};

/// Both sites ask programs that were told to slow down to wait this long.
const PAUSE: Duration = Duration::from_secs(60);
/// How often a busy site is asked again.
const TRIES: u32 = 3;
/// Lichess ends a long answer early and does not say so: after 10,000 games at the time of writing.
/// Only an answer with fewer games than this is taken for a whole one.
const SHORT: usize = 1_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Site {
    #[default]
    Lichess,
    ChessCom,
}

impl Site {
    pub const ALL: [Self; 2] = [Self::Lichess, Self::ChessCom];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lichess => "Lichess",
            Self::ChessCom => "Chess.com",
        }
    }

    /// Part of the address of every game there.
    pub const fn host(self) -> &'static str {
        match self {
            Self::Lichess => "lichess.org",
            Self::ChessCom => "chess.com",
        }
    }
}

impl std::fmt::Display for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Where the sites are. Tests put their own here.
pub struct Hosts {
    pub lichess: String,
    pub chess_com: String,
    pub pause: Duration,
}

impl Default for Hosts {
    fn default() -> Self {
        Self {
            lichess: "https://lichess.org".to_owned(),
            chess_com: "https://api.chess.com".to_owned(),
            pause: PAUSE,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Wanted {
    /// Only games after this second of Unix time.
    pub since: u64,
    /// Only games that began by the end of this second. Chess.com is always asked for the newest.
    pub until: Option<u64>,
    /// The newest ones, at most this many. `usize::MAX` for all.
    pub most: usize,
}

/// Whether a text can be a username. Anything else must not get into an address.
pub fn is_username(name: &str) -> bool {
    (2..=30).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

/// The second of Unix time at which a game began, as its PGN says.
pub fn began(pgn: &str) -> Option<u64> {
    let parts = |text: &str, sign| {
        let mut parts = text.split(sign).map(str::parse::<u64>);
        let three = [
            parts.next()?.ok()?,
            parts.next()?.ok()?,
            parts.next()?.ok()?,
        ];
        parts.next().is_none().then_some(three)
    };
    let [year, month, day] = parts(tag(pgn, "UTCDate")?, '.')?;
    let [hour, minute, second] = parts(tag(pgn, "UTCTime")?, ':')?;
    let is_date = (1970..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second < 60;
    is_date.then(|| ((day_of(year, month, day) * 24 + hour) * 60 + minute) * 60 + second)
}

fn tag<'a>(pgn: &'a str, name: &str) -> Option<&'a str> {
    pgn.lines()
        .take_while(|line| line.trim().is_empty() || line.starts_with('['))
        .find_map(|line| {
            let value = line.strip_prefix('[')?.strip_prefix(name)?;
            value.strip_prefix(" \"")?.strip_suffix("\"]")
        })
}

/// Gives the newest games of a player to `on_game`, each as PGN, the newest first. Only the usual
/// rules of chess count. Returns how many there were.
pub fn fetch(
    hosts: &Hosts,
    site: Site,
    player: &str,
    wanted: Wanted,
    stop: &AtomicBool,
    mut on_game: impl FnMut(String) -> Result<(), String>,
) -> Result<usize, FetchError> {
    if !is_username(player) {
        return Err(FetchError::Permanent(format!(
            "“{player}” is not a username of {site}."
        )));
    }
    let client = download::client().map_err(FetchError::Permanent)?;
    let mut on_game = |game| on_game(game).map_err(FetchError::Permanent);
    let asked = Asked {
        client,
        hosts,
        site,
        player,
        stop,
    };
    match site {
        Site::Lichess => asked.lichess(wanted, &mut on_game),
        Site::ChessCom => asked.chess_com(wanted, &mut on_game),
    }
}

/// Larger pictures are left where they are.
const LARGEST_PICTURE: u64 = 4 << 20;

/// The picture that somebody shows on their profile, as the site keeps it: PNG, JPEG or WebP.
/// `accounts` all belong to one person. A picture on Chess.com comes first. Lichess has only the
/// small icon beside a name, but a profile there may link to one on Chess.com.
pub fn portrait(
    hosts: &Hosts,
    accounts: &[(Site, &str)],
    stop: &AtomicBool,
) -> Result<Option<Vec<u8>>, FetchError> {
    let client = download::client().map_err(FetchError::Permanent)?;
    let lichess = |player| Asked {
        client: client.clone(),
        hosts,
        site: Site::Lichess,
        player,
        stop,
    };
    let of = |wanted| {
        let known = accounts.iter().filter(move |(site, _)| *site == wanted);
        known
            .map(|(_, name)| *name)
            .filter(|name| is_username(name))
    };
    let mut names: Vec<String> = of(Site::ChessCom).map(str::to_owned).collect();
    let mut icon = None;
    for player in of(Site::Lichess) {
        let Some(profile) = found(lichess(player).lichess_profile())? else {
            continue;
        };
        names.extend(profile.chess_com_name());
        icon = icon.or(profile.flair.filter(|name| is_icon(name)));
    }
    for name in names {
        let chess_com = Asked {
            client: client.clone(),
            hosts,
            site: Site::ChessCom,
            player: &name,
            stop,
        };
        if let Some(picture) = found(chess_com.chess_com_portrait())?.flatten() {
            return Ok(Some(picture));
        }
    }
    let Some(icon) = icon else {
        return Ok(None);
    };
    let url = format!("{}/assets/flair/img/{icon}.webp", hosts.lichess);
    found(lichess("").picture(&url))
}

/// What a site does not have is no reason to give up, but a connection that broke is.
fn found<T>(answer: Result<T, FetchError>) -> Result<Option<T>, FetchError> {
    match answer {
        Ok(found) => Ok(Some(found)),
        Err(FetchError::Permanent(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Names of icons look like `nature.seedling`. Anything else must not get into an address.
fn is_icon(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 100
        && !name.contains("..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

#[derive(Deserialize)]
struct LichessProfile {
    flair: Option<String>,
    #[serde(default)]
    profile: LichessAbout,
}

#[derive(Default, Deserialize)]
struct LichessAbout {
    #[serde(default)]
    links: String,
}

impl LichessProfile {
    /// The account on Chess.com that the profile links to, unless it links to several.
    fn chess_com_name(&self) -> Option<String> {
        const MEMBER: &str = "chess.com/member/";
        let mut names = self.profile.links.split(MEMBER).skip(1).map(|rest| {
            let end = |letter: char| !letter.is_ascii_alphanumeric() && !"-_".contains(letter);
            rest.split(end).next().unwrap_or_default()
        });
        let name = names.next().filter(|name| is_username(name))?;
        names
            .all(|other| other.eq_ignore_ascii_case(name))
            .then(|| name.to_owned())
    }
}

#[derive(Deserialize)]
struct ChessComProfile {
    avatar: Option<String>,
}

struct Asked<'a> {
    client: Client,
    hosts: &'a Hosts,
    site: Site,
    player: &'a str,
    stop: &'a AtomicBool,
}

type OnGame<'a> = dyn FnMut(String) -> Result<(), FetchError> + 'a;

#[derive(Deserialize)]
struct Archives {
    archives: Vec<String>,
}

#[derive(Deserialize)]
struct Month {
    games: Vec<MonthGame>,
}

#[derive(Deserialize)]
struct MonthGame {
    url: String,
    pgn: Option<String>,
    #[serde(default)]
    end_time: u64,
    #[serde(default)]
    rules: String,
}

impl Asked<'_> {
    fn go_on(&self) -> Result<(), FetchError> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(FetchError::Stopped);
        }
        Ok(())
    }

    fn wait(&self) -> Result<(), FetchError> {
        let begun = Instant::now();
        while begun.elapsed() < self.hosts.pause {
            self.go_on()?;
            std::thread::sleep(Duration::from_millis(100).min(self.hosts.pause));
        }
        Ok(())
    }

    fn get(&self, url: &str, accept: &str) -> Result<Response, FetchError> {
        let mut tries = 0;
        loop {
            self.go_on()?;
            tries += 1;
            let answer = self
                .client
                .get(url)
                .header(reqwest::header::ACCEPT, accept)
                .send();
            let site = self.site;
            let status = match answer {
                Ok(answer) if answer.status().is_success() => return Ok(answer),
                Ok(answer) => answer.status(),
                Err(_) => {
                    return Err(FetchError::Transient(format!(
                        "{site} could not be reached. Check the connection and try again."
                    )));
                }
            };
            match status {
                StatusCode::NOT_FOUND | StatusCode::GONE => {
                    return Err(FetchError::Permanent(format!(
                        "{site} knows nobody called {}.",
                        self.player
                    )));
                }
                StatusCode::TOO_MANY_REQUESTS if tries < TRIES => self.wait()?,
                _ if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
                    return Err(FetchError::Transient(format!(
                        "{site} is busy. Try again in a few minutes."
                    )));
                }
                _ => {
                    return Err(FetchError::Permanent(format!(
                        "{site} refused to answer ({status})."
                    )));
                }
            }
        }
    }

    fn json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, FetchError> {
        self.get(url, "application/json")?.json().map_err(|_| {
            FetchError::Transient(format!(
                "{} sent something unreadable. Try again.",
                self.site
            ))
        })
    }

    fn lichess_profile(&self) -> Result<LichessProfile, FetchError> {
        self.json(&format!("{}/api/user/{}", self.hosts.lichess, self.player))
    }

    fn chess_com_portrait(&self) -> Result<Option<Vec<u8>>, FetchError> {
        let player = self.player.to_ascii_lowercase();
        let url = format!("{}/pub/player/{player}", self.hosts.chess_com);
        let profile: ChessComProfile = self.json(&url)?;
        let avatar = profile.avatar.filter(|url| self.is_from_chess_com(url));
        avatar.map(|url| self.picture(&url)).transpose()
    }

    /// The address comes from the answer, so it could lead anywhere.
    fn is_from_chess_com(&self, url: &str) -> bool {
        let Ok(address) = reqwest::Url::parse(url) else {
            return false;
        };
        let host = address.host_str().unwrap_or_default();
        let theirs = ["chesscomfiles.com", "chess.com"].iter().any(|own| {
            host.strip_suffix(own)
                .is_some_and(|before| before.is_empty() || before.ends_with('.'))
        });
        let asked = reqwest::Url::parse(&self.hosts.chess_com);
        address.scheme() == "https" && theirs
            || asked.is_ok_and(|asked| asked.origin() == address.origin())
    }

    fn picture(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        let mut bytes = Vec::new();
        self.get(url, "image/png,image/jpeg,image/webp")?
            .take(LARGEST_PICTURE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| {
                FetchError::Transient(format!("The picture on {} broke off.", self.site))
            })?;
        if bytes.len() as u64 > LARGEST_PICTURE {
            return Err(FetchError::Permanent(
                "The picture is too large.".to_owned(),
            ));
        }
        Ok(bytes)
    }

    /// Asks again from the oldest game on, until nothing older comes.
    fn lichess(&self, wanted: Wanted, on_game: &mut OnGame<'_>) -> Result<usize, FetchError> {
        let (mut games, mut until) = (0, wanted.until);
        // An answer begins with what the one before it ended with.
        let mut known = HashSet::new();
        loop {
            let (mut came, mut new, mut oldest) = (0, 0, until);
            let mut sent = HashSet::new();
            let left = match wanted.most {
                usize::MAX => usize::MAX,
                most => most - games,
            };
            let part = Wanted {
                until,
                most: left.saturating_add(known.len()),
                ..wanted
            };
            let ended = self.lichess_part(part, &mut |game| {
                came += 1;
                let began = began(&game);
                let id = tag(&game, "Site").map(str::to_owned);
                if id.as_ref().is_some_and(|id| known.contains(id)) || new >= left {
                    return Ok(());
                }
                on_game(game)?;
                new += 1;
                if let (Some(id), Some(began)) = (id, began) {
                    sent.insert((began, id));
                    oldest = Some(oldest.map_or(began, |oldest| oldest.min(began)));
                }
                Ok(())
            });
            games += new;
            let goes_on = new > 0 && oldest.is_some() && games < wanted.most;
            match ended {
                // It broke on the way, and goes on from there.
                Err(FetchError::Transient(_)) if goes_on => self.wait()?,
                Err(error) => return Err(error),
                Ok(()) if !goes_on || came < SHORT => return Ok(games),
                Ok(()) => {}
            }
            let last = oldest.unwrap_or_default();
            known = sent
                .into_iter()
                .filter_map(|(began, id)| (began <= last + 1).then_some(id))
                .collect();
            until = oldest;
        }
    }

    fn lichess_part(&self, wanted: Wanted, on_game: &mut OnGame<'_>) -> Result<(), FetchError> {
        // Without a limit the site sends as many as it ever does.
        let most = match wanted.most {
            usize::MAX => String::new(),
            most => format!("max={most}&"),
        };
        let until = wanted.until.map_or_else(String::new, |until| {
            format!("until={}&", until.saturating_add(1).saturating_mul(1000))
        });
        let url = format!(
            "{}/api/games/user/{}?{most}since={}&{until}perfType=ultraBullet,bullet,blitz,rapid,\
             classical,correspondence&clocks=false&evals=true&opening=true",
            self.hosts.lichess,
            self.player,
            wanted.since.saturating_mul(1000),
        );
        let answer = self.get(&url, "application/x-chess-pgn")?;
        let broken =
            |_| FetchError::Transient("The connection to Lichess broke. Try again.".to_owned());
        let (mut game, mut moves) = (String::new(), false);
        // The games arrive one after the other, as fast as the site makes them.
        for line in BufReader::new(answer).lines() {
            let line = line.map_err(broken)?;
            if moves && line.starts_with('[') {
                self.go_on()?;
                on_game(std::mem::take(&mut game))?;
                moves = false;
            }
            moves |= !line.trim().is_empty() && !line.starts_with('[');
            game.push_str(&line);
            game.push('\n');
        }
        if moves {
            on_game(game)?;
        }
        Ok(())
    }

    fn chess_com(&self, wanted: Wanted, on_game: &mut OnGame<'_>) -> Result<usize, FetchError> {
        let root = format!(
            "{}/pub/player/{}/games/archives",
            self.hosts.chess_com,
            self.player.to_ascii_lowercase()
        );
        let months: Archives = self.json(&root)?;
        let mut games = 0;
        for month in months.archives.iter().rev() {
            // Only the year and the month are taken from the answer.
            let mut parts = month.rsplit('/');
            let (Some(Ok(month)), Some(Ok(year))) = (
                parts.next().map(str::parse::<u32>),
                parts.next().map(str::parse::<u32>),
            ) else {
                continue;
            };
            let url = format!("{}/{year}/{month:02}", root.trim_end_matches("/archives"));
            let played: Month = self.json(&url)?;
            for game in played.games.into_iter().rev() {
                if games >= wanted.most || (game.end_time > 0 && game.end_time <= wanted.since) {
                    return Ok(games);
                }
                let Some(pgn) = game.pgn.filter(|_| game.rules == "chess") else {
                    continue;
                };
                self.go_on()?;
                on_game(with_address(&pgn, &game.url))?;
                games += 1;
            }
        }
        Ok(games)
    }
}

/// Chess.com names itself as the place of every game. Its address says which one it is.
fn with_address(pgn: &str, url: &str) -> String {
    let is_plain = url
        .bytes()
        .all(|byte| byte.is_ascii_graphic() && byte != b'"');
    if !is_plain {
        return pgn.to_owned();
    }
    pgn.replacen("[Site \"Chess.com\"]", &format!("[Site \"{url}\"]"), 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    /// Answers each request with the text whose path its address begins with, after
    /// telling the first ones to slow down. `{root}` in a text is the address of the site.
    fn serve(busy: usize, pages: Vec<(&'static str, String)>) -> Hosts {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let site = root.clone();
        std::thread::spawn(move || {
            for (at, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let path = first.split(' ').nth(1).unwrap().to_owned();
                let page = pages.iter().find(|(start, _)| path.starts_with(start));
                let (status, body) = match page {
                    _ if at < busy => ("429 Too Many Requests", ""),
                    Some((_, body)) => ("200 OK", &*body.replace("{root}", &site)),
                    None => ("404 Not Found", ""),
                };
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
            }
        });
        Hosts {
            lichess: root.clone(),
            chess_com: root,
            pause: Duration::from_millis(5),
        }
    }

    const ALL: Wanted = Wanted {
        since: 0,
        until: None,
        most: 100,
    };

    fn games(hosts: &Hosts, site: Site, wanted: Wanted) -> Result<Vec<String>, FetchError> {
        let mut games = Vec::new();
        let stop = AtomicBool::new(false);
        fetch(hosts, site, "Ada_1", wanted, &stop, |game| {
            games.push(game);
            Ok(())
        })
        .map(|count| {
            assert_eq!(count, games.len());
            games
        })
    }

    #[test]
    fn lichess_games_arrive_one_by_one_and_a_busy_site_is_asked_again() {
        let text = "[Site \"https://lichess.org/a\"]\n[White \"Ada_1\"]\n\n1. e4 e5 1-0\n\n\n\
                    [Site \"https://lichess.org/b\"]\n\n1. d4 { [%clk 0:03:00] } 0-1\n";
        let path = "/api/games/user/Ada_1?max=100&since=0&perfType=";
        let hosts = serve(2, vec![(path, text.to_owned())]);
        let games = games(&hosts, Site::Lichess, ALL).unwrap();
        assert_eq!(games.len(), 2);
        assert!(games[0].contains("1. e4 e5 1-0") && !games[0].contains("lichess.org/b"));
        assert!(games[1].starts_with("[Site \"https://lichess.org/b\"]"));
    }

    /// A Lichess on which Ada has played a game every second, `all` of them, and which never sends
    /// more than `cap`. The first answer breaks off after as many as `breaks` says. Counts the requests.
    fn many_games(all: u64, cap: usize, breaks: Option<usize>) -> (Hosts, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let number = |name: &str| {
                    let rest = first.split_once(name)?.1;
                    rest.split('&').next()?.parse::<u64>().ok()
                };
                // Every game began in the middle of its second.
                let until = number("until=").map_or(all, |until| ((until - 500) / 1000).min(all));
                let since = number("since=").unwrap_or(0) / 1000;
                let most = number("max=").map_or(cap, |most| cap.min(most as usize));
                let begun = count.fetch_add(1, Ordering::Relaxed);
                let sent = breaks.filter(|_| begun == 0).unwrap_or(most);
                let body = (since.max(1)..=until)
                    .rev()
                    .take(sent)
                    .map(|at| {
                        let (hour, minute, second) = (at / 3600, at / 60 % 60, at % 60);
                        format!(
                            "[Event \"Blitz\"]\n[Site \"https://lichess.org/{at}\"]\n\
                             [UTCDate \"1970.01.01\"]\n\
                             [UTCTime \"{hour:02}:{minute:02}:{second:02}\"]\n\n1. e4 1-0\n\n\n"
                        )
                    })
                    .collect::<String>();
                let missing = if sent < most { 100 } else { 0 };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len() + missing
                );
            }
        });
        let hosts = Hosts {
            lichess: root.clone(),
            chess_com: root,
            pause: Duration::from_millis(5),
        };
        (hosts, asked)
    }

    fn all_once(games: &[String], newest: u64, oldest: u64) {
        let began = games.iter().map(|game| began(game).unwrap());
        assert!(began.eq((oldest..=newest).rev()), "each once, in order");
    }

    #[test]
    fn lichess_is_asked_again_until_nothing_older_comes() {
        const EVERY: Wanted = Wanted {
            most: usize::MAX,
            ..ALL
        };
        let (hosts, asked) = many_games(2_800, SHORT, None);
        all_once(&games(&hosts, Site::Lichess, EVERY).unwrap(), 2_800, 1);
        assert_eq!(asked.load(Ordering::Relaxed), 3);
        let limited = Wanted { most: 1_500, ..ALL };
        all_once(
            &games(&hosts, Site::Lichess, limited).unwrap(),
            2_800,
            1_301,
        );
        let older = Wanted {
            until: Some(1_200),
            ..EVERY
        };
        all_once(&games(&hosts, Site::Lichess, older).unwrap(), 1_200, 1);
        let newer = Wanted {
            since: 1_700,
            ..EVERY
        };
        all_once(&games(&hosts, Site::Lichess, newer).unwrap(), 2_800, 1_700);
        // One who has few games is asked for once.
        let (hosts, asked) = many_games(20, SHORT, None);
        all_once(&games(&hosts, Site::Lichess, EVERY).unwrap(), 20, 1);
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_connection_that_breaks_goes_on_where_it_was() {
        let every = Wanted {
            most: usize::MAX,
            ..ALL
        };
        let (hosts, asked) = many_games(300, SHORT, Some(120));
        let games = games(&hosts, Site::Lichess, every).unwrap();
        all_once(&games, 300, 1);
        assert_eq!(asked.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_game_says_when_it_began() {
        let game = "[UTCDate \"2024.02.29\"]\n[UTCTime \"23:59:58\"]\n\n1. e4 1-0\n";
        assert_eq!(began(game), Some(1_709_251_198));
        for (from, to) in [("2024.02.29", "????.??.??"), ("23:59:58", "24:00:00")] {
            assert_eq!(began(&game.replace(from, to)), None);
        }
        assert_eq!(began("1. e4 1-0"), None);
    }

    fn month(games: &[(u64, &str)]) -> String {
        let games = games.iter().map(|(end, rules)| {
            serde_json::json!({
                "url": format!("https://www.chess.com/game/live/{end}"),
                "pgn": "[Event \"Live Chess\"]\n[Site \"Chess.com\"]\n\n1. e4 1-0\n",
                "end_time": end,
                "rules": rules,
            })
        });
        serde_json::json!({ "games": games.collect::<Vec<_>>() }).to_string()
    }

    fn two_months() -> Hosts {
        let archives = serde_json::json!({ "archives": [
            "https://api.chess.com/pub/player/ada_1/games/2026/11",
            "https://api.chess.com/pub/player/ada_1/games/2026/12",
        ]});
        serve(
            0,
            vec![
                ("/pub/player/ada_1/games/archives", archives.to_string()),
                (
                    "/pub/player/ada_1/games/2026/11",
                    month(&[(10, "chess"), (20, "chess")]),
                ),
                (
                    "/pub/player/ada_1/games/2026/12",
                    month(&[(30, "chess"), (40, "bughouse"), (50, "chess")]),
                ),
            ],
        )
    }

    #[test]
    fn chess_com_games_come_newest_first_with_their_address() {
        let hosts = two_months();
        let ends = |wanted| {
            let games = games(&hosts, Site::ChessCom, wanted).unwrap();
            games
                .iter()
                .map(|game| {
                    let rest = game.split("/game/live/").nth(1).unwrap();
                    rest.split('"').next().unwrap().parse::<u64>().unwrap()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(ends(ALL), [50, 30, 20, 10]);
        assert_eq!(ends(Wanted { most: 3, ..ALL }), [50, 30, 20]);
        assert_eq!(ends(Wanted { since: 20, ..ALL }), [50, 30]);
    }

    #[test]
    fn what_goes_wrong_is_said_plainly() {
        let hosts = serve(0, Vec::new());
        let error = games(&hosts, Site::Lichess, ALL).unwrap_err();
        assert_eq!(error.to_string(), "Lichess knows nobody called Ada_1.");
        let hosts = serve(9, Vec::new());
        let error = games(&hosts, Site::ChessCom, ALL).unwrap_err();
        assert!(matches!(error, FetchError::Transient(text) if text.contains("busy")));
        let never = AtomicBool::new(false);
        for name in ["", "a", "a/b", "ada?x=1", "ada lovelace"] {
            let answer = fetch(&hosts, Site::Lichess, name, ALL, &never, |_| Ok(()));
            assert!(matches!(answer, Err(FetchError::Permanent(_))), "{name}");
        }
        let stopped = AtomicBool::new(true);
        let answer = fetch(&hosts, Site::Lichess, "ada", ALL, &stopped, |_| Ok(()));
        assert_eq!(answer, Err(FetchError::Stopped));
    }

    /// A site on which Ada_1 has these profiles, and the picture at `/portrait.png`.
    fn with_profiles(lichess: &str, chess_com: Option<&str>) -> Hosts {
        let mut pages = vec![
            ("/api/user/Ada_1", lichess.to_owned()),
            ("/portrait.png", "portrait".to_owned()),
            ("/assets/flair/img/nature.seedling.webp", "icon".to_owned()),
        ];
        pages.extend(chess_com.map(|page| ("/pub/player/ada-2", page.to_owned())));
        serve(0, pages)
    }

    fn portrait_of(hosts: &Hosts, accounts: &[(Site, &str)]) -> Option<String> {
        let picture = portrait(hosts, accounts, &AtomicBool::new(false)).expect("an answer");
        picture.map(|bytes| String::from_utf8(bytes).expect("text"))
    }

    #[test]
    fn the_picture_on_chess_com_comes_before_the_icon_on_lichess() {
        let plain = r#"{"flair":"nature.seedling","profile":{}}"#;
        let linked = r#"{"flair":"nature.seedling",
            "profile":{"links":"https://ada.example\r\nwww.chess.com/member/Ada-2"}}"#;
        let lichess = [(Site::Lichess, "Ada_1")];
        let both = [(Site::Lichess, "Ada_1"), (Site::ChessCom, "Ada-2")];
        let nobody = with_profiles(plain, None);
        assert_eq!(portrait_of(&nobody, &both).as_deref(), Some("icon"));
        let somebody = with_profiles(plain, Some(r#"{"avatar":"{root}/portrait.png"}"#));
        assert_eq!(portrait_of(&somebody, &lichess).as_deref(), Some("icon"));
        assert_eq!(portrait_of(&somebody, &both).as_deref(), Some("portrait"));
        let linked = with_profiles(linked, Some(r#"{"avatar":"{root}/portrait.png"}"#));
        assert_eq!(portrait_of(&linked, &lichess).as_deref(), Some("portrait"));
        let plain = with_profiles("{}", Some("{}"));
        assert_eq!(portrait_of(&plain, &both), None);
    }

    #[test]
    fn a_connection_that_broke_is_not_taken_for_a_missing_picture() {
        let hosts = Hosts {
            lichess: "http://127.0.0.1:9".to_owned(),
            chess_com: "http://127.0.0.1:9".to_owned(),
            pause: Duration::ZERO,
        };
        let answer = portrait(&hosts, &[(Site::Lichess, "Ada_1")], &AtomicBool::new(false));
        assert!(matches!(answer, Err(FetchError::Transient(_))));
    }

    #[test]
    fn only_addresses_of_chess_com_are_followed() {
        let hosts = Hosts::default();
        let stop = AtomicBool::new(false);
        let asked = Asked {
            client: download::client().unwrap(),
            hosts: &hosts,
            site: Site::ChessCom,
            player: "ada",
            stop: &stop,
        };
        for (url, theirs) in [
            (
                "https://images.chesscomfiles.com/uploads/v1/user/1.jpeg",
                true,
            ),
            ("https://www.chess.com/bundles/noavatar.gif", true),
            ("http://images.chesscomfiles.com/1.jpeg", false),
            ("https://notchess.com/1.jpeg", false),
            ("https://chess.com.example/1.jpeg", false),
            ("http://127.0.0.1/1.jpeg", false),
            ("file:///etc/passwd", false),
            ("https://api.chess.com.example/1.jpeg", false),
            ("https://api.chess.com@example.org/1.jpeg", false),
        ] {
            assert_eq!(asked.is_from_chess_com(url), theirs, "{url}");
        }
        assert!(is_icon("people.santa-claus-light-skin-tone"));
        assert!(!is_icon("../../login") && !is_icon("a..b") && !is_icon(""));
    }

    #[test]
    fn a_profile_that_links_to_several_players_names_none() {
        let named = |links: &str| {
            let about = LichessAbout {
                links: links.to_owned(),
            };
            LichessProfile {
                flair: None,
                profile: about,
            }
            .chess_com_name()
        };
        let one = "https://www.chess.com/member/ada/games chess.com/member/Ada";
        assert_eq!(named(one).as_deref(), Some("ada"));
        assert_eq!(named("chess.com/member/ada chess.com/member/bo"), None);
        assert_eq!(named("https://ada.example"), None);
    }
}
