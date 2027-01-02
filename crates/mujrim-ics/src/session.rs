//! Signing in, and everything that is heard afterwards.

use std::collections::HashMap;
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::game::Game;
use crate::line::{Info, Line, Offer, Seek};
use crate::wire::{Ear, command};

/// How long a server may take to let somebody in.
const PATIENCE: Duration = Duration::from_secs(30);
/// More than this is not kept, whatever a server sends.
const MOST_SEEKS: usize = 1000;
const MOST_GAMES: usize = 64;

/// What makes the server write lines that a program can read.
const GREETING: [&str; 13] = [
    "set style 12",
    "set interface Mujrim",
    "set seek 1",
    "iset nowrap 1",
    "iset defprompt 1",
    "iset nohighlight 1",
    "iset ms 1",
    "iset startpos 1",
    "iset pendinfo 1",
    "iset gameinfo 1",
    "iset crazyhouse 1",
    "iset seekremove 1",
    "iset seekinfo 1",
];

/// Who comes. Without a name the server makes one up.
#[derive(Clone, Default)]
pub struct Guest {
    pub name: String,
    pub password: String,
}

impl fmt::Debug for Guest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = formatter.debug_struct("Guest");
        shown.field("name", &self.name).finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    Unreachable,
    /// The connection broke or the server ended it.
    Lost,
    NeedsPassword,
    WrongPassword,
    /// Somebody else is there with this name, or the server wants nobody of this name.
    NotWelcome(String),
    Silent,
}

impl fmt::Display for Trouble {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unreachable => {
                "The server could not be reached. Check the address and the connection."
            }
            Self::Lost => "The connection to the server is gone.",
            Self::NeedsPassword => "This name belongs to somebody. It needs its password.",
            Self::WrongPassword => "The server does not take this password.",
            Self::NotWelcome(words) => words,
            Self::Silent => "The server does not answer like a chess server.",
        })
    }
}

#[derive(Clone, Debug)]
pub enum News {
    /// We are in, under this name.
    Inside(String),
    Seeks(Vec<Seek>),
    Offers(Vec<Offer>),
    Game(Arc<Game>),
    /// The game with this number is no longer watched.
    Unwatched(u32),
    Said {
        name: String,
        text: String,
    },
    /// The server does not play the move that was sent.
    Refused(String),
    Text(String),
    Over(Trouble),
}

/// The connection of a visit, which another thread may end.
#[derive(Default)]
struct Wire {
    stream: Option<TcpStream>,
    ended: bool,
    /// Whether a thread sends the commands. It hangs up once the last one is out.
    writes: bool,
}

impl Wire {
    fn hang_up(&mut self) {
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

type Door = Arc<Mutex<Wire>>;

/// Hangs up when it is dropped, after the commands that were given before.
pub struct Visit {
    commands: Sender<String>,
    door: Door,
}

impl Visit {
    /// Sends one command. What a person types cannot become a second one.
    pub fn say(&self, text: &str) {
        let _ = self.commands.send(command(text));
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        let mut door = self.door.lock().unwrap_or_else(PoisonError::into_inner);
        door.ended = true;
        if !door.writes {
            door.hang_up();
        }
    }
}

/// Goes to a server and tells what happens there. `tell` says whether anybody still listens.
/// Both directions have a thread of their own.
pub fn visit(
    address: &str,
    guest: Guest,
    tell: impl FnMut(News) -> bool + Send + 'static,
) -> Visit {
    let (commands, sent) = channel();
    let door = Door::default();
    let (address, own, voice) = (address.to_owned(), Arc::clone(&door), commands.clone());
    std::thread::spawn(move || {
        let mut tell = tell;
        let trouble = stay(&address, &guest, &own, sent, voice, &mut tell);
        let ended = own.lock().unwrap_or_else(PoisonError::into_inner).ended;
        if !ended {
            tell(News::Over(trouble));
        }
    });
    Visit { commands, door }
}

fn connect(address: &str, door: &Door) -> Result<TcpStream, Trouble> {
    // A server that is named without a port has the usual one.
    let address = if address.contains(':') {
        address.to_owned()
    } else {
        format!("{address}:5000")
    };
    let hosts = address
        .to_socket_addrs()
        .map_err(|_| Trouble::Unreachable)?;
    let stream = hosts
        .take(4)
        .find_map(|host| TcpStream::connect_timeout(&host, Duration::from_secs(10)).ok())
        .ok_or(Trouble::Unreachable)?;
    let _ = stream.set_nodelay(true);
    let mut door = door.lock().unwrap_or_else(PoisonError::into_inner);
    if door.ended {
        return Err(Trouble::Lost);
    }
    door.stream = stream.try_clone().ok();
    Ok(stream)
}

fn stay(
    address: &str,
    guest: &Guest,
    door: &Door,
    sent: Receiver<String>,
    voice: Sender<String>,
    tell: &mut dyn FnMut(News) -> bool,
) -> Trouble {
    let mut stream = match connect(address, door) {
        Ok(stream) => stream,
        Err(trouble) => return trouble,
    };
    let mut ear = Ear::default();
    let name = match enter(&mut stream, &mut ear, guest, tell) {
        Ok(name) => name,
        Err(trouble) => return trouble,
    };
    let Ok(mut mouth) = stream.try_clone() else {
        return Trouble::Lost;
    };
    // A server that no longer reads is as good as gone.
    let _ = mouth.set_write_timeout(Some(Duration::from_secs(10)));
    door.lock().unwrap_or_else(PoisonError::into_inner).writes = true;
    let exit = Arc::clone(door);
    std::thread::spawn(move || {
        for command in sent {
            if mouth.write_all(command.as_bytes()).is_err() {
                break;
            }
        }
        exit.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .hang_up();
    });
    for command in GREETING {
        let _ = voice.send(format!("{command}\n"));
    }
    // From here on only the visitor speaks.
    drop(voice);
    if !tell(News::Inside(name)) {
        return Trouble::Lost;
    }
    let _ = stream.set_read_timeout(LOOK_UP);
    let mut room = Room::default();
    let mut buffer = [0; 4096];
    loop {
        let read = match stream.read(&mut buffer) {
            Err(error) if is_late(&error) && !hung_up(door) => continue,
            Ok(0) | Err(_) => return Trouble::Lost,
            Ok(read) => read,
        };
        let mut listened = true;
        ear.hear(&buffer[..read], |line| {
            room.hear(Line::read(line), &mut |news| listened &= tell(news));
        });
        // Lists come line by line, and are told once.
        room.tell_lists(&mut |news| listened &= tell(news));
        if !listened {
            return Trouble::Lost;
        }
    }
}

/// Hanging up wakes whoever waits for the server, but not on Windows, where the connection would
/// even stay open until the server says something. There the thread looks up by itself.
const LOOK_UP: Option<Duration> = if cfg!(windows) {
    Some(Duration::from_millis(500))
} else {
    None
};

fn is_late(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

fn hung_up(door: &Door) -> bool {
    let door = door.lock().unwrap_or_else(PoisonError::into_inner);
    door.stream.is_none()
}

/// Answers the questions at the door. Returns the name that the server uses.
fn enter(
    stream: &mut TcpStream,
    ear: &mut Ear,
    guest: &Guest,
    tell: &mut dyn FnMut(News) -> bool,
) -> Result<String, Trouble> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let began = Instant::now();
    let (mut named, mut trusted, mut inside) = (false, false, None);
    let mut last = String::new();
    let mut buffer = [0; 1024];
    let answer = |text: &str, mut stream: &TcpStream| {
        let sent = stream.write_all(command(text).as_bytes());
        sent.map_err(|_| Trouble::Lost)
    };
    while inside.is_none() {
        if began.elapsed() > PATIENCE {
            return Err(Trouble::Silent);
        }
        let read = match stream.read(&mut buffer) {
            Ok(0) => return Err(Trouble::Lost),
            Ok(read) => read,
            Err(error) if is_late(&error) => {
                continue;
            }
            Err(_) => return Err(Trouble::Lost),
        };
        let mut waits = false;
        ear.hear(&buffer[..read], |line| {
            waits |= line.to_lowercase().starts_with("press return");
            inside = inside.take().or_else(|| greeted(line));
            if !line.trim().is_empty() {
                last = line.trim().to_owned();
                tell(News::Text(line.to_owned()));
            }
        });
        let question = ear.rest().to_lowercase();
        let question = question.trim_end();
        if question.ends_with("login:") {
            if trusted {
                return Err(Trouble::WrongPassword);
            }
            if named {
                return Err(Trouble::NotWelcome(last));
            }
            named = true;
            let name = guest.name.trim();
            answer(if name.is_empty() { "guest" } else { name }, stream)?;
        } else if question.ends_with("password:") {
            if guest.password.is_empty() {
                return Err(Trouble::NeedsPassword);
            }
            if trusted {
                return Err(Trouble::WrongPassword);
            }
            trusted = true;
            answer(&guest.password, stream)?;
        } else if waits || question.starts_with("press return") && question.ends_with(':') {
            answer("", stream)?;
        } else {
            continue;
        }
        ear.answered();
    }
    let _ = stream.set_read_timeout(None);
    Ok(inside.unwrap_or_default())
}

/// `**** Starting FICS session as GuestLXFL(U) ****`
fn greeted(line: &str) -> Option<String> {
    let (_, name) = line
        .strip_prefix("**** Starting ")?
        .split_once(" session as ")?;
    let name = name.split(['(', ' ']).next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// `nowrap set.`, which nobody asked for but the app.
fn answers_greeting(line: &str) -> bool {
    let what = line.strip_suffix(" set.").unwrap_or_default();
    let asked = format!("iset {what} 1");
    line == "Style 12 set." || GREETING.contains(&asked.as_str())
}

/// What is known inside.
#[derive(Default)]
struct Room {
    seeks: Vec<Seek>,
    offers: Vec<Offer>,
    new_seeks: bool,
    new_offers: bool,
    infos: HashMap<u32, Info>,
    games: HashMap<u32, Game>,
}

impl Room {
    fn tell_lists(&mut self, tell: &mut dyn FnMut(News)) {
        if std::mem::take(&mut self.new_seeks) {
            tell(News::Seeks(self.seeks.clone()));
        }
        if std::mem::take(&mut self.new_offers) {
            tell(News::Offers(self.offers.clone()));
        }
    }

    fn hear(&mut self, line: Line, tell: &mut dyn FnMut(News)) {
        match line {
            Line::NoSeeks => {
                self.seeks.clear();
                self.new_seeks = true;
            }
            Line::Seek(seek) => {
                self.seeks.retain(|other| other.number != seek.number);
                if self.seeks.len() < MOST_SEEKS {
                    self.seeks.push(seek);
                }
                self.new_seeks = true;
            }
            Line::SeeksGone(gone) => {
                self.seeks.retain(|seek| !gone.contains(&seek.number));
                self.new_seeks = true;
            }
            Line::Offer(offer) => {
                self.offers.retain(|other| other.number != offer.number);
                if self.offers.len() < MOST_SEEKS {
                    self.offers.push(offer);
                }
                self.new_offers = true;
            }
            Line::OfferGone(number) => {
                self.offers.retain(|offer| offer.number != number);
                self.new_offers = true;
            }
            Line::Info(info) => {
                // The same number is used again for the next game.
                self.games.remove(&info.game);
                if self.infos.len() < MOST_GAMES || self.infos.contains_key(&info.game) {
                    self.infos.insert(info.game, info);
                }
            }
            Line::Diagram(diagram) => {
                let number = diagram.game;
                if let Some(game) = self.games.get_mut(&number) {
                    game.follow(&diagram);
                } else if self.games.len() < MOST_GAMES
                    && let Some(game) = Game::begin(&diagram, self.infos.get(&number))
                {
                    self.games.insert(number, game);
                }
                if let Some(game) = self.games.get(&number) {
                    tell(News::Game(Arc::new(game.clone())));
                }
            }
            Line::Ended {
                game,
                words,
                result,
            } => {
                self.infos.remove(&game);
                if let Some(mut game) = self.games.remove(&game) {
                    game.finish(words, result);
                    tell(News::Game(Arc::new(game)));
                }
            }
            Line::Unwatched(number) => {
                self.infos.remove(&number);
                if self.games.remove(&number).is_some() {
                    tell(News::Unwatched(number));
                }
            }
            Line::Said { name, text } => tell(News::Said { name, text }),
            Line::Refused(words) => tell(News::Refused(words)),
            Line::Hands { game, hands } => {
                if let Some(game) = self.games.get_mut(&game) {
                    game.hold(&hands);
                }
            }
            Line::Text(text) if text.is_empty() || answers_greeting(&text) => {}
            Line::Text(text) => tell(News::Text(text)),
        }
    }
}

#[cfg(test)]
mod tests {
    use types::{Board, Color, Variant};

    use super::*;
    use crate::server::{Server, diagram as line};

    fn guest(name: &str, password: &str) -> Guest {
        Guest {
            name: name.to_owned(),
            password: password.to_owned(),
        }
    }

    fn go(server: &Server, guest: Guest) -> (Visit, Receiver<News>) {
        let (sender, news) = channel();
        let visit = visit(&server.address(), guest, move |one| {
            sender.send(one).is_ok()
        });
        (visit, news)
    }

    /// Waits for what `of` looks for and passes over everything else.
    fn until<T>(news: &Receiver<News>, of: impl Fn(News) -> Option<T>) -> T {
        loop {
            let one = news.recv_timeout(Duration::from_secs(20)).expect("news");
            if let Some(found) = of(one) {
                return found;
            }
        }
    }

    fn name(news: News) -> Option<String> {
        match news {
            News::Inside(name) => Some(name),
            News::Over(trouble) => panic!("{trouble}"),
            _ => None,
        }
    }

    fn trouble(news: News) -> Option<Trouble> {
        match news {
            News::Over(trouble) => Some(trouble),
            News::Inside(name) => panic!("{name} is inside"),
            _ => None,
        }
    }

    fn game(news: News) -> Option<Arc<Game>> {
        match news {
            News::Game(game) => Some(game),
            _ => None,
        }
    }

    #[test]
    fn a_guest_gets_a_name_and_an_account_needs_its_password() {
        let server = Server::start();
        let (_visit, news) = go(&server, Guest::default());
        assert_eq!(until(&news, name), "GuestABCD");
        server.wait_for("iset seekinfo 1");

        let server = Server::start();
        let (_visit, news) = go(&server, guest("ada", "secret"));
        assert_eq!(until(&news, name), "ada");

        for (who, expected) in [
            (guest("ada", ""), Trouble::NeedsPassword),
            (guest("ada", "wrong"), Trouble::WrongPassword),
        ] {
            let server = Server::start();
            let (_visit, news) = go(&server, who);
            assert_eq!(until(&news, trouble), expected);
        }
    }

    #[test]
    fn a_name_that_is_refused_says_why() {
        let server = Server::start();
        let (_visit, news) = go(&server, guest("x1", ""));
        let Trouble::NotWelcome(words) = until(&news, trouble) else {
            panic!("another reason");
        };
        assert!(words.contains("letters"), "{words}");
    }

    #[test]
    fn nobody_at_the_address_is_said() {
        let (sender, news) = channel();
        let _visit = visit("127.0.0.1:9", Guest::default(), move |one| {
            sender.send(one).is_ok()
        });
        assert_eq!(until(&news, trouble), Trouble::Unreachable);
    }

    #[test]
    fn a_game_is_played_to_its_end() {
        let server = Server::start();
        let (visit, news) = go(&server, guest("ada", "secret"));
        until(&news, name);
        let mut board = Board::start(Variant::Standard);
        server.say("<g1> 7 p=0 t=blitz r=1 u=1,1 it=300,3 i=300,3 pt=0 rt=1800,1500P ts=1,0");
        server.say(&line(&board, 7, 1));
        let first = until(&news, game);
        assert_eq!(first.me, Some(Color::White));
        assert_eq!(first.white.rating, Some(1800));
        assert!(first.rated && first.is_my_turn());

        visit.say(&first.for_server("e2e4").unwrap());
        server.wait_for("e2e4");
        let mv = types::Move::from_uci("e2e4").unwrap();
        let moves = board.generate_legal_moves();
        board.make_move(
            *moves
                .iter()
                .find(|one| one.to_uci() == mv.to_uci())
                .unwrap(),
        );
        server.say(&line(&board, 7, -1));
        assert_eq!(until(&news, game).moves, ["e2e4"]);

        server.say("Bob(U)[7] says: good luck");
        let said = until(&news, |news| match news {
            News::Said { name, text } => Some((name, text)),
            _ => None,
        });
        assert_eq!(said, ("Bob".to_owned(), "good luck".to_owned()));
        server.say("{Game 7 (Ada vs. Bob) Bob resigns} 1-0");
        let over = until(&news, game);
        assert_eq!(over.end.as_ref().unwrap().result, "1-0");
        // The number may belong to another game now.
        server.say(&line(&Board::start(Variant::Standard), 7, 0));
        assert!(until(&news, game).me.is_none());
    }

    #[test]
    fn lists_of_seeks_and_offers_are_kept() {
        let server = Server::start();
        let (_visit, news) = go(&server, Guest::default());
        until(&news, name);
        let seek = |number: u32| {
            format!("<s> {number} w=Bob ti=00 rt=1500E t=5 i=0 r=r tp=blitz c=? rr=0-9999 a=t f=f")
        };
        let seeks = |wanted: usize| {
            until(&news, |news| match news {
                News::Seeks(seeks) if seeks.len() == wanted => Some(seeks),
                _ => None,
            })
        };
        server.say(&seek(1));
        server.say(&seek(2));
        seeks(2);
        server.say("<sr> 1");
        assert_eq!(seeks(1)[0].number, 2);
        server.say("<sc>");
        seeks(0);
        server.say("<pf> 3 w=Bob t=match p=Bob (1500) Ada (1800) rated blitz 5 0");
        let offers = until(&news, |news| match news {
            News::Offers(offers) => Some(offers),
            _ => None,
        });
        assert_eq!(offers[0].terms, "rated blitz 5 0");
    }

    #[test]
    fn answers_to_the_greeting_are_not_news() {
        assert!(answers_greeting("nowrap set.") && answers_greeting("Style 12 set."));
        assert!(!answers_greeting("Your table is set.") && !answers_greeting("hello"));
    }

    #[test]
    fn leaving_hangs_up_and_a_lost_connection_is_told() {
        let server = Server::start();
        let (visit, news) = go(&server, Guest::default());
        until(&news, name);
        visit.say("quit");
        drop(visit);
        server.wait_for("quit");
        server.wait_until_left();
        // Whoever has left hears nothing more, and no thread stays behind.
        loop {
            match news.recv_timeout(Duration::from_secs(20)) {
                Ok(News::Over(trouble)) => panic!("{trouble}"),
                Ok(_) => {}
                Err(error) => {
                    break assert_eq!(
                        error.to_string(),
                        "channel is empty and sending half is closed"
                    );
                }
            }
        }

        let server = Server::start();
        let (_visit, news) = go(&server, Guest::default());
        until(&news, name);
        drop(server);
        let lost = until(&news, |news| match news {
            News::Over(trouble) => Some(trouble),
            _ => None,
        });
        assert_eq!(lost, Trouble::Lost);
    }
}
