//! Bots that play like a person. Ateed learns from the games of somebody how they choose their
//! moves, and writes it into a small file that plays wherever an engine can.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use mujrim_protocols::Household;
use mujrim_protocols::likeness::{ENGINE, EXTENSION, SPEED_OPTION, is_current};
use mujrim_study::durable;
use mujrim_study::scouting::{PlayerGame, Speed};
use serde::{Deserialize, Serialize};
use updater::games::{self, Hosts};

use super::logic;
use super::players::{self, Account};
use super::portrait::{self, Portrait};
use super::storage;

/// Where they are, among the engines.
fn folder() -> PathBuf {
    storage::downloaded_engines().join("people")
}

fn list_file() -> PathBuf {
    folder().join("people.json")
}

/// Somebody who plays like a person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Double {
    pub account: Account,
    /// The file it plays from, which also gives it its name.
    pub file: String,
    pub alike: Alike,
    /// What it knows about each speed of which there are enough games.
    #[serde(default)]
    pub speeds: Vec<AtSpeed>,
    /// The day it was made, as in "2026-12-31".
    pub made: String,
    #[serde(default)]
    pub picture: Picture,
    /// Whether this version can play it, which is looked up in its file.
    #[serde(skip)]
    pub playable: bool,
}

/// Where the picture of a bot comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Picture {
    /// Nobody has looked yet.
    #[default]
    Unknown,
    /// The account has none.
    None,
    /// The one that the person shows where they play.
    Account,
    /// One that was chosen here.
    Own,
}

/// How much alike they are, on games that it had not seen. All but the counts are parts of one.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alike {
    pub games: usize,
    pub positions: usize,
    /// Positions in which the person played the move that it would most likely play.
    pub same: f64,
    /// The same for the best move that Ateed knows.
    pub engine_same: f64,
    /// What a move costs on average, in chances to win.
    pub person_loses: f64,
    pub double_loses: f64,
}

/// How it plays games of one speed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AtSpeed {
    pub speed: Speed,
    /// What the person had after their newest game of this speed.
    #[serde(default)]
    pub rating: Option<u32>,
    /// How often it would guess the move if it played every speed in the same way.
    pub same_in_general: f64,
    #[serde(flatten)]
    pub alike: Alike,
}

impl AtSpeed {
    /// "1712 · 1,820 games · guesses 47 of 100 moves".
    pub fn about(&self) -> String {
        let rating = self.rating.map(|rating| format!("{rating} · "));
        format!(
            "{}{} · guesses {:.0} of 100 moves",
            rating.unwrap_or_default(),
            logic::counted(self.alike.games, "game"),
            self.alike.same * 100.0
        )
    }
}

/// The rating after the newest of these games at `speed`. `games` has the newest first.
fn rating_at(games: &[PlayerGame], speed: Speed) -> Option<u32> {
    let rated = games
        .iter()
        .filter(|game| game.speed == Some(speed))
        .filter_map(|game| Some((&game.date, game.rating?)));
    let newest = rated.min_by(|(one, _), (other, _)| other.cmp(one));
    newest.map(|(_, rating)| rating)
}

impl Double {
    pub fn name(&self) -> &str {
        self.file
            .strip_suffix(EXTENSION)
            .map_or(&*self.file, |name| name.trim_end_matches('.'))
    }

    /// How it plays at `speed`: as the person does there, or else at the speed nearest to it. None
    /// for a bot that knows one way for everything.
    pub fn at(&self, speed: Speed) -> Option<&AtSpeed> {
        let steps = |known: &AtSpeed| (known.speed as usize).abs_diff(speed as usize);
        self.speeds.iter().min_by_key(|known| steps(known))
    }

    /// What it does in a game at this speed, in a few words.
    pub fn in_a_game_of(&self, speed: Speed) -> String {
        match self.at(speed) {
            None => "Plays as in all of their games".to_owned(),
            Some(known) if known.speed == speed => {
                let rating = known.rating.map(|rating| format!(" ({rating})"));
                format!(
                    "Plays as in their {} games{}",
                    speed.label().to_lowercase(),
                    rating.unwrap_or_default()
                )
            }
            Some(known) => format!(
                "Too few {} games: plays as in {}",
                speed.label().to_lowercase(),
                known.speed.label().to_lowercase()
            ),
        }
    }

    pub fn path(&self) -> PathBuf {
        folder().join(&self.file)
    }

    /// The picture on this computer, also if there is none yet.
    pub fn picture_file(&self) -> PathBuf {
        folder().join(format!("{}.png", self.file))
    }

    pub fn portrait(&self) -> Option<Portrait> {
        match self.picture {
            Picture::Unknown | Picture::None => None,
            Picture::Account | Picture::Own => Portrait::read(&self.picture_file()),
        }
    }

    /// How good it is at what it does, in a sentence.
    pub fn about(&self) -> String {
        if !self.playable {
            return "Another version made it, and this one cannot play it. Make it again."
                .to_owned();
        }
        let Alike {
            games,
            same,
            engine_same,
            person_loses,
            double_loses,
            ..
        } = self.alike;
        let hundred = |part: f64| (part * 100.0).round();
        format!(
            "Learned from {}. It guesses {} of 100 moves in games it has not seen; the best move \
             is right {} times. A move gives away {:.1} % of the winning chance, and one of {} \
             {:.1} %.",
            logic::counted(games, "game"),
            hundred(same),
            hundred(engine_same),
            double_loses * 100.0,
            self.account.name,
            person_loses * 100.0,
        )
    }
}

/// The newest first. Those whose file is gone are left out.
pub fn list() -> Vec<Double> {
    with_their_files(durable::read_to_show(&list_file()))
}

fn with_their_files(mut all: Vec<Double>) -> Vec<Double> {
    all.retain(|double| double.path().is_file());
    for double in &mut all {
        double.playable = is_current(&double.path());
    }
    all
}

fn save(all: &[Double]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(all).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&list_file(), &text)
        .map_err(|error| format!("The list of bots could not be saved: {error}"))
}

/// Changes the list. Bots are made and pictures arrive at the same time.
fn change<T>(how: impl FnOnce(&mut Vec<Double>) -> Result<T, String>) -> Result<T, String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let all = durable::read_to_change(&list_file())?;
    let mut all = with_their_files(all);
    let done = how(&mut all)?;
    save(&all)?;
    Ok(done)
}

fn place_of(all: &[Double], file: &str) -> Result<usize, String> {
    all.iter()
        .position(|double| double.file == file)
        .ok_or_else(|| format!("There is no bot '{file}'."))
}

pub fn delete(file: &str) -> Result<(), String> {
    change(|all| {
        let gone = all.remove(place_of(all, file)?);
        std::fs::remove_file(gone.path())
            .map_err(|error| format!("{} could not be deleted: {error}", gone.name()))?;
        durable::remove_file(&gone.picture_file());
        Ok(())
    })
}

/// Gives a bot the picture at `path`, of which a small copy is kept.
pub fn choose_picture(file: &str, path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("{} cannot be read: {error}", path.display()))?;
    change(|all| {
        let at = place_of(all, file)?;
        portrait::keep(&bytes, &all[at].picture_file())?;
        all[at].picture = Picture::Own;
        Ok(())
    })
}

/// Gives a bot the picture of the account it learned from, in place of any other. The accounts in `own` are all of the
/// person here, so for one of these the others count too. Returns whether there is one.
pub fn use_account_picture(
    hosts: &Hosts,
    file: &str,
    own: &[Account],
    stop: &AtomicBool,
) -> Result<bool, String> {
    fetch_picture(hosts, file, own, stop, |_| true)
}

/// Fetches the picture, and keeps it if it `replaces` the one that the bot has by then.
fn fetch_picture(
    hosts: &Hosts,
    file: &str,
    own: &[Account],
    stop: &AtomicBool,
    replaces: impl FnOnce(Picture) -> bool,
) -> Result<bool, String> {
    let all = list();
    let account = &all[place_of(&all, file)?].account;
    let mut accounts = vec![account];
    if own.iter().any(|other| other.is(account)) {
        accounts.extend(own.iter().filter(|other| !other.is(account)));
    }
    let accounts: Vec<_> = accounts
        .into_iter()
        .map(|account| (account.site, &*account.name))
        .collect();
    let bytes = games::portrait(hosts, &accounts, stop).map_err(|error| error.to_string())?;
    change(|all| {
        let at = place_of(all, file)?;
        if !replaces(all[at].picture) {
            return Ok(false);
        }
        let target = all[at].picture_file();
        // A format that the app cannot read is as good as no picture.
        let kept = bytes.is_some_and(|bytes| portrait::keep(&bytes, &target).is_ok());
        all[at].picture = if kept {
            Picture::Account
        } else {
            durable::remove_file(&target);
            Picture::None
        };
        Ok(kept)
    })
}

/// Fetches the pictures that nobody has looked for yet. What cannot be reached now is asked for
/// another time.
pub fn look_for_pictures(hosts: &Hosts, own: &[Account], stop: &AtomicBool) {
    for double in list() {
        // Somebody may choose one while this is asked for.
        let unknown = |picture| picture == Picture::Unknown;
        if unknown(double.picture)
            && fetch_picture(hosts, &double.file, own, stop, unknown).is_err()
        {
            return;
        }
    }
}

/// The file for somebody: the one they have already, or a new one that nobody else has.
fn file_for(account: &Account, all: &[Double]) -> String {
    if let Some(known) = all.iter().find(|double| double.account.is(account)) {
        return known.file.clone();
    }
    let name = format!("Like {}", account.name);
    let taken = |file: &String| {
        all.iter()
            .any(|double| double.file.eq_ignore_ascii_case(file))
    };
    let plain = format!("{name}.{EXTENSION}");
    if taken(&plain) {
        format!("{name} ({}).{EXTENSION}", account.site)
    } else {
        plain
    }
}

/// The word of Ateed for the speed of a game, if it has one. Nobody has a clock in games by letter.
fn speed_word(speed: Option<Speed>) -> Option<String> {
    let speed = speed.filter(|speed| *speed != Speed::Correspondence);
    speed.map(|speed| format!("{} ", speed.label().to_lowercase()))
}

/// Tells an engine that plays like a person how fast a game is. The clock that it hears may have
/// run already.
pub fn speed_option(speed: Speed) -> Option<(String, String)> {
    let word = speed_word(Some(speed))?;
    Some((SPEED_OPTION.to_owned(), word.trim_end().to_owned()))
}

/// One game on a line, the oldest first, as Ateed wants them.
fn games_text(mut games: Vec<PlayerGame>) -> String {
    games.reverse();
    games.sort_by(|one, other| one.date.cmp(&other.date));
    let line = |game: &PlayerGame| {
        let side = if game.white { "white" } else { "black" };
        let speed = speed_word(game.speed).unwrap_or_default();
        format!("{side} {speed}{}\n", game.moves.as_str())
    };
    games.iter().map(line).collect()
}

/// The engine that learns and plays them.
pub fn teacher() -> Result<PathBuf, String> {
    logic::find_engines(&storage::engine_dirs(), &[])
        .into_iter()
        .map(|engine| engine.path)
        .find(|path| path.file_stem().is_some_and(|name| name == ENGINE))
        .ok_or_else(|| "Mujrim Ateed is not installed, and it does the learning.".to_owned())
}

/// Makes the bot, or makes it again from the games that are here now. `engine` is Ateed. `tell`
/// hears how much is done, as a part of one.
pub fn make(
    engine: &Path,
    account: &Account,
    stop: &AtomicBool,
    tell: impl FnMut(f32) + Send,
) -> Result<Double, String> {
    let games = players::read(account);
    if games.is_empty() {
        return Err(format!("There are no games of {} here.", account.name));
    }
    let _running = Running::new();
    let file = file_for(account, &list());
    std::fs::create_dir_all(folder())
        .map_err(|error| format!("The folder for bots could not be made: {error}"))?;
    let ratings = Speed::ALL.map(|speed| (speed, rating_at(&games, speed)));
    let text = folder().join(format!("{file}.games.txt"));
    std::fs::write(&text, games_text(games))
        .map_err(|error| format!("The games could not be written: {error}"))?;
    // The bot that is there plays on until the new one is whole.
    let new = folder().join(format!("{file}.new"));
    let learned = learn(engine, &text, &new, account, stop, tell);
    let _ = std::fs::remove_file(&text);
    let mut learned = learned.inspect_err(|_| durable::remove_file(&new))?;
    for known in &mut learned.speeds {
        let rating = ratings.iter().find(|(speed, _)| *speed == known.speed);
        known.rating = rating.and_then(|(_, rating)| *rating);
    }
    let mut double = Double {
        account: account.clone(),
        file,
        alike: learned.alike,
        speeds: learned.speeds,
        made: logic::pgn_date(logic::today_day()).replace('.', "-"),
        picture: Picture::Unknown,
        playable: is_current(&new),
    };
    let kept = change(|all| {
        // Whoever deletes the bot stops this first.
        if stop.load(Ordering::Relaxed) {
            return Err("Stopped.".to_owned());
        }
        std::fs::rename(&new, double.path())
            .map_err(|error| format!("The bot could not be saved: {error}"))?;
        if let Some(known) = all.iter().find(|known| known.file == double.file) {
            double.picture = known.picture;
        }
        all.retain(|known| known.file != double.file);
        all.insert(0, double.clone());
        Ok(())
    });
    kept.inspect_err(|_| durable::remove_file(&new))?;
    Ok(double)
}

/// How many bots are being made.
static MAKING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

struct Running;

impl Running {
    fn new() -> Self {
        *MAKING.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *MAKING.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        MAKING.1.notify_all();
    }
}

/// Waits a moment for what was stopped, so that no teacher is left when the app closes.
pub fn finish() {
    const PATIENCE: Duration = Duration::from_secs(2);
    let count = MAKING.0.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = MAKING
        .1
        .wait_timeout_while(count, PATIENCE, |count| *count > 0);
}

/// What Ateed says at the end.
#[derive(Deserialize)]
struct Learned {
    #[serde(flatten)]
    alike: Alike,
    #[serde(default)]
    speeds: Vec<AtSpeed>,
}

fn learn(
    engine: &Path,
    games: &Path,
    target: &Path,
    account: &Account,
    stop: &AtomicBool,
    mut tell: impl FnMut(f32) + Send,
) -> Result<Learned, String> {
    const LOOK_EVERY: Duration = Duration::from_millis(100);
    #[derive(Deserialize)]
    struct Step {
        positions: usize,
        done: usize,
    }
    let mut command = Command::new(engine);
    command
        .arg("learn")
        .args([games, target])
        .arg(&account.name)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut teacher = Household::spawn(&mut command)
        .map_err(|error| format!("Ateed could not be started: {error}"))?;
    let (output, errors) = (teacher.child.stdout.take(), teacher.child.stderr.take());
    std::thread::scope(|scope| {
        let result = scope.spawn(move || {
            let mut learned = None;
            for line in BufReader::new(output?).lines().map_while(Result::ok) {
                if let Ok(step) = serde_json::from_str::<Step>(&line) {
                    tell(step.done as f32 / step.positions.max(1) as f32);
                } else if let Ok(found) = serde_json::from_str(&line) {
                    learned = Some(found);
                }
            }
            learned
        });
        let said = scope.spawn(move || {
            let mut text = String::new();
            let _ = errors?.read_to_string(&mut text);
            Some(text)
        });
        let ended = loop {
            match teacher.child.try_wait() {
                Ok(None) if stop.load(Ordering::Relaxed) => {
                    teacher.end();
                    return Err("Stopped.".to_owned());
                }
                Ok(None) => std::thread::sleep(LOOK_EVERY),
                Ok(Some(status)) => break status,
                Err(error) => {
                    teacher.end();
                    return Err(format!("Ateed was lost: {error}"));
                }
            }
        };
        let learned: Option<Learned> = result.join().ok().flatten();
        let said = said.join().ok().flatten().unwrap_or_default();
        match learned {
            Some(learned) if ended.success() => Ok(learned),
            _ => Err(match said.trim().lines().last() {
                Some(reason) => format!("Ateed could not learn from the games: {reason}."),
                None => "This version of Ateed cannot learn from games.".to_owned(),
            }),
        }
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::app_core::players::tests::{ada, game, keep};

    /// Ateed, as far as this page needs it.
    #[cfg(unix)]
    pub const TEACHER: &str = r#"[ "$1" = learn ] || exit 2
echo '{"positions":10,"done":5}'
echo "Mujrim likeness 2" > "$3"; cat "$2" >> "$3"; echo "name $4" >> "$3"
echo '{"games":2,"positions":10,"same":0.512,"engine_same":0.40,"person_loses":0.031,"double_loses":0.029,"speeds":[
{"speed":"blitz","same_in_general":0.49,"games":2,"positions":10,"same":0.512,"engine_same":0.40,"person_loses":0.031,"double_loses":0.029}]}' | tr -d '\n'; echo"#;

    /// A site with these pages. `{root}` in a page is its address.
    pub fn site(pages: Vec<(&'static str, Vec<u8>)>) -> Hosts {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let root = format!("http://{}", listener.local_addr().expect("an address"));
        let address = root.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.expect("a request");
                let mut lines = BufReader::new(stream.try_clone().expect("the stream")).lines();
                let first = lines.next().expect("a line").expect("text");
                lines.find(|line| line.as_ref().is_ok_and(String::is_empty));
                let path = first.split(' ').nth(1).expect("an address");
                let page = pages.iter().find(|(name, _)| *name == path);
                let (status, page) = page.map_or(("404 Not Found", Vec::new()), |(_, page)| {
                    let text = std::str::from_utf8(page);
                    let with_root = text.map(|text| text.replace("{root}", &root).into_bytes());
                    ("200 OK", with_root.unwrap_or_else(|_| page.clone()))
                });
                let length = page.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let answer = [head.into_bytes(), page].concat();
                stream.write_all(&answer).expect("answered");
            }
        });
        Hosts {
            lichess: address.clone(),
            chess_com: address,
            pause: Duration::ZERO,
        }
    }

    #[test]
    fn games_are_written_with_the_oldest_first() {
        keep(&[game(3, true), game(2, false)]);
        let mut games = players::read(&ada());
        assert!(games_text(games.clone()).ends_with(" d1h5 g8f6 h5f7\n"));
        games[0].speed = Some(Speed::Correspondence);
        games[1].date = "2026.12.31".to_owned();
        let text = games_text(games);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("black e2e4 e7e5 "), "{text}");
        assert!(lines[1].starts_with("black blitz e2e4 c7c5 "), "{text}");
    }

    #[test]
    fn a_speed_is_told_in_the_word_of_ateed() {
        let told = speed_option(Speed::Blitz);
        assert_eq!(told, Some(("LikenessSpeed".to_owned(), "blitz".to_owned())));
        assert_eq!(speed_option(Speed::Correspondence), None);
    }

    #[test]
    fn two_people_of_one_name_have_two_bots() {
        let account = |site| Account { site, ..ada() };
        let double = |account: Account, file: String| Double {
            account,
            file,
            alike: Alike {
                games: 1,
                positions: 300,
                same: 0.5,
                engine_same: 0.4,
                person_loses: 0.02,
                double_loses: 0.02,
            },
            speeds: Vec::new(),
            made: "2027-01-01".to_owned(),
            picture: Picture::Unknown,
            playable: true,
        };
        use updater::games::Site;
        let first = file_for(&account(Site::Lichess), &[]);
        assert_eq!(first, "Like Ada.likeness");
        let all = [double(account(Site::Lichess), first.clone())];
        assert_eq!(all[0].name(), "Like Ada");
        assert_eq!(file_for(&account(Site::Lichess), &all), first, "made again");
        let second = file_for(&account(Site::ChessCom), &all);
        assert_eq!(second, "Like Ada (Chess.com).likeness");
    }

    #[cfg(unix)]
    #[test]
    fn a_bot_is_made_listed_found_among_the_engines_and_deleted() {
        let teacher = storage::test_support::script("teacher", TEACHER);
        let free = AtomicBool::new(false);
        let missing = make(&teacher, &ada(), &free, |_| {});
        assert!(missing.is_err_and(|error| error.contains("no games of Ada")));
        keep(&[game(1, true), game(2, false)]);
        let mut told = Vec::new();
        let made = make(&teacher, &ada(), &free, |part| told.push(part)).expect("a bot");
        assert_eq!(told, [0.5]);
        assert!(
            made.about()
                .starts_with("Learned from 2 games. It guesses 51 of 100 moves")
        );
        assert_eq!(list(), std::slice::from_ref(&made));
        let engines = logic::find_engines(&storage::engine_dirs(), &[]);
        let found = engines.iter().find(|engine| engine.path == made.path());
        assert_eq!(found.map(|engine| &*engine.name), Some("Like Ada"));
        assert!(!engines.iter().any(|engine| engine.name.contains("people")));
        std::fs::write(made.path(), "Mujrim likeness 1\nname Ada\n").expect("an old one");
        assert!(list()[0].about().ends_with("Make it again."));
        make(&teacher, &ada(), &free, |_| {}).expect("made again");
        assert_eq!(list(), std::slice::from_ref(&made));
        let stopped = AtomicBool::new(true);
        assert!(make(&teacher, &ada(), &stopped, |_| {}).is_err());
        let left = std::fs::read_dir(folder()).expect("the folder").flatten();
        let left = left.filter(|file| !file.path().ends_with("people.json"));
        assert_eq!(left.count(), 1, "nothing but the bot itself");
        finish();
        delete(&made.file).expect("deleted");
        assert!(list().is_empty() && !made.path().exists());
        assert!(delete(&made.file).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_bot_has_the_picture_of_its_account_until_another_is_chosen() {
        use crate::app_core::portrait::tests::plain;
        use updater::games::Site;
        keep(&[game(1, true)]);
        let free = AtomicBool::new(false);
        let teacher = storage::test_support::script("teacher", TEACHER);
        let made = make(&teacher, &ada(), &free, |_| {}).expect("a bot");
        let now = || list().remove(0);
        // Without a connection it is asked for another time.
        let nobody = "http://127.0.0.1:9".to_owned();
        let away = Hosts {
            lichess: nobody.clone(),
            chess_com: nobody,
            pause: Duration::ZERO,
        };
        look_for_pictures(&away, &[], &free);
        assert_eq!((now().picture, now().portrait()), (Picture::Unknown, None));

        let own = [
            ada(),
            Account::new(Site::ChessCom, "ada-2").expect("a name"),
        ];
        let site = site(vec![
            ("/api/user/Ada", b"{}".to_vec()),
            (
                "/pub/player/ada-2",
                br#"{"avatar":"{root}/1.png"}"#.to_vec(),
            ),
            ("/1.png", plain(40, 40, [9, 9, 200])),
        ]);
        look_for_pictures(&site, &[], &free);
        assert_eq!(
            now().picture,
            Picture::None,
            "the other account is not known"
        );
        assert_eq!(
            use_account_picture(&site, &made.file, &own, &free),
            Ok(true)
        );
        assert_eq!(now().picture, Picture::Account);
        let late = fetch_picture(&site, &made.file, &own, &free, |now| {
            now == Picture::Unknown
        });
        assert_eq!(late, Ok(false), "another one came first");
        assert_eq!(now().picture, Picture::Account);
        assert!(now().portrait().is_some());

        let chosen = folder().join("chosen.jpg");
        std::fs::write(&chosen, plain(10, 30, [1, 2, 3])).expect("a file");
        choose_picture(&made.file, &chosen).expect("chosen");
        std::fs::write(&chosen, "text").expect("a file");
        assert!(choose_picture(&made.file, &chosen).is_err());
        make(&teacher, &ada(), &free, |_| {}).expect("made again");
        look_for_pictures(&site, &own, &free);
        assert_eq!(now().picture, Picture::Own, "nothing takes its place");
        assert!(now().portrait().is_some());
        let picture = now().picture_file();
        delete(&made.file).expect("deleted");
        assert!(!picture.exists());
    }

    #[cfg(unix)]
    #[test]
    fn what_goes_wrong_is_said() {
        keep(&[game(1, true)]);
        let run = |body: &str, stop: bool| {
            let engine = storage::test_support::script("other", body);
            make(&engine, &ada(), &AtomicBool::new(stop), |_| {})
        };
        let few = run("echo 'too few games' >&2; exit 1", false);
        assert!(few.is_err_and(|error| error.contains("too few games.")));
        let old = run("exit 0", false);
        assert!(old.is_err_and(|error| error.contains("cannot learn")));
        assert_eq!(run("exec sleep 20", true), Err("Stopped.".to_owned()));
        assert!(list().is_empty());
    }
}
