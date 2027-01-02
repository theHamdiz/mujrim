//! A small chess server for the tests. It lets one visitor in, and the test says the rest.

use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use types::Board;

#[derive(Default)]
struct Heard {
    commands: Vec<String>,
    left: bool,
}

pub struct Server {
    address: SocketAddr,
    visitor: Arc<Mutex<Option<TcpStream>>>,
    heard: Arc<(Mutex<Heard>, Condvar)>,
}

impl Server {
    /// Knows `ada` with the password `secret`. Other names have to be made of letters.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let address = listener.local_addr().expect("an address");
        let (visitor, heard) = (Arc::default(), Arc::<(Mutex<Heard>, Condvar)>::default());
        let (there, ears) = (Arc::clone(&visitor), Arc::clone(&heard));
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let _ = receive(stream, &there, &ears);
            }
            ears.0.lock().expect("the commands").left = true;
            ears.1.notify_all();
        });
        Self {
            address,
            visitor,
            heard,
        }
    }

    pub fn address(&self) -> String {
        self.address.to_string()
    }

    /// Sends a line, with a prompt in front as a real server does.
    pub fn say(&self, line: &str) {
        let visitor = self.visitor.lock().expect("a visitor");
        let mut visitor = visitor.as_ref().expect("somebody is inside");
        let line = format!("\n\rfics% {line}\n\r");
        visitor.write_all(line.as_bytes()).expect("it is open");
    }

    /// The commands so far.
    pub fn heard(&self) -> Vec<String> {
        self.heard.0.lock().expect("the commands").commands.clone()
    }

    pub fn wait_for(&self, command: &str) {
        self.wait(command, |heard| {
            heard.commands.iter().any(|one| one == command)
        });
    }

    pub fn wait_until_left(&self) {
        self.wait("leaving", |heard| heard.left);
    }

    fn wait(&self, what: &str, holds: impl Fn(&Heard) -> bool) {
        let heard = self.heard.0.lock().expect("the commands");
        let patience = Duration::from_secs(20);
        let waits = |heard: &mut Heard| !holds(heard);
        let (heard, late) = self
            .heard
            .1
            .wait_timeout_while(heard, patience, waits)
            .expect("the commands");
        assert!(
            !late.timed_out(),
            "{what} did not come: {:?}",
            heard.commands
        );
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(visitor) = self.visitor.lock()
            && let Some(visitor) = visitor.as_ref()
        {
            let _ = visitor.shutdown(Shutdown::Both);
        }
    }
}

fn receive(
    mut stream: TcpStream,
    visitor: &Mutex<Option<TcpStream>>,
    heard: &(Mutex<Heard>, Condvar),
) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let mut next = || lines.next().unwrap_or_else(|| Ok(String::new()));
    stream.write_all(b"\xff\xfb\x01Welcome to a small server.\n\r\n\rlogin: ")?;
    let mut name = next()?;
    if name == "guest" {
        name = "GuestABCD".to_owned();
        stream.write_all(b"\n\rPress return to enter the server as \"GuestABCD\":\n\r")?;
        next()?;
    } else if name == "ada" {
        stream.write_all(b"\"ada\" is a registered name.\n\rpassword: ")?;
        if next()? != "secret" {
            stream.write_all(b"\n\r**** Invalid password! ****\n\r\n\rlogin: ")?;
            next()?;
            return Ok(());
        }
    } else {
        stream.write_all(b"\n\rA name can only have letters.\n\r\n\rlogin: ")?;
        next()?;
        return Ok(());
    }
    *visitor.lock().expect("a visitor") = Some(stream.try_clone()?);
    stream.write_all(format!("\n\r**** Starting FICS session as {name}(U) ****\n\r").as_bytes())?;
    for line in lines {
        heard.0.lock().expect("the commands").commands.push(line?);
        heard.1.notify_all();
    }
    Ok(())
}

/// The line a server sends for a position.
pub fn diagram(board: &Board, game: u32, relation: i32) -> String {
    let fen = board.to_fen();
    let fields: Vec<&str> = fen.split(' ').collect();
    let fields = &fields[fields.len() - 6..];
    let pieces = fields[0]
        .split('[')
        .next()
        .expect("a FEN has pieces")
        .replace('~', "");
    let ranks: String = pieces
        .chars()
        .map(|letter| match letter.to_digit(10) {
            Some(empty) => "-".repeat(empty as usize),
            None if letter == '/' => " ".to_owned(),
            None => letter.to_string(),
        })
        .collect();
    // Chess960 names the files of the rooks. A server only says on which side they stand.
    let king = board.find_king(types::Color::White);
    let can = |side: char| {
        let wide = side.eq_ignore_ascii_case(&'q');
        let right = |letter: char| match letter.to_ascii_uppercase() {
            'K' => !wide,
            'Q' => wide,
            file => king.is_some_and(|king| {
                wide == ((file as u8 - b'A') < king.to_string().as_bytes()[0] - b'a')
            }),
        };
        let mut rights = fields[2].chars().filter(|&letter| letter != '-');
        u8::from(rights.any(|letter| {
            letter.is_ascii_uppercase() == side.is_ascii_uppercase() && right(letter)
        }))
    };
    let file = fields[3].bytes().next().filter(|&file| file != b'-');
    format!(
        "<12> {ranks} {} {} {} {} {} {} {} {game} Ada Bob {relation} 5 3 39 39 290000 280000 {} none (0:00.000) none 0 1 0",
        fields[1].to_uppercase(),
        file.map_or(-1, |file| i32::from(file) - i32::from(b'a')),
        can('K'),
        can('Q'),
        can('k'),
        can('q'),
        fields[4],
        fields[5]
    )
}
