//! A small Lichess for the tests. Each connection carries one request.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::{Client, Site};

/// A request as it arrived.
#[derive(Clone, Debug)]
pub struct Asked {
    pub number: usize,
    pub method: String,
    /// With everything behind a question mark.
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Asked {
    pub fn header(&self, name: &str) -> Option<&str> {
        let same = |(other, _): &&(String, String)| other.eq_ignore_ascii_case(name);
        self.headers
            .iter()
            .find(same)
            .map(|(_, value)| value.as_str())
    }
}

enum Body {
    Whole(String),
    /// What arrives is passed on until the other end is gone. `None` breaks the connection.
    Stream(Receiver<Option<String>>),
}

pub struct Reply {
    status: u16,
    body: Body,
    after: Duration,
}

impl Reply {
    pub fn ok(body: &str) -> Self {
        Self::json(200, body)
    }

    pub fn json(status: u16, body: &str) -> Self {
        Self {
            status,
            body: Body::Whole(body.to_owned()),
            after: Duration::ZERO,
        }
    }

    pub fn status(status: u16) -> Self {
        Self::json(status, "")
    }

    pub fn slowly(self, after: Duration) -> Self {
        Self { after, ..self }
    }

    pub fn stream() -> (Self, Sender<Option<String>>) {
        let (sender, receiver) = channel();
        let reply = Self {
            status: 200,
            body: Body::Stream(receiver),
            after: Duration::ZERO,
        };
        (reply, sender)
    }

    /// A stream that says this and then ends, or breaks.
    pub fn told(text: &str, breaks: bool) -> Self {
        let (reply, sender) = Self::stream();
        sender.send(Some(text.to_owned())).unwrap();
        if breaks {
            sender.send(None).unwrap();
        }
        reply
    }

    fn write(self, mut stream: TcpStream) -> std::io::Result<()> {
        std::thread::sleep(self.after);
        let status = self.status;
        match self.body {
            Body::Whole(body) => write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
            Body::Stream(lines) => {
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                )?;
                for text in lines {
                    let Some(text) = text else { return Ok(()) };
                    write!(stream, "{:x}\r\n{text}\r\n", text.len())?;
                }
                write!(stream, "0\r\n\r\n")
            }
        }
    }
}

pub struct Server {
    root: String,
    asked: Arc<Mutex<Vec<Asked>>>,
    most: Arc<AtomicUsize>,
}

impl Server {
    pub fn start(answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let most = Arc::new(AtomicUsize::new(0));
        let server = Self {
            root,
            asked: Arc::clone(&asked),
            most: Arc::clone(&most),
        };
        let (answer, now) = (Arc::new(answer), Arc::new(AtomicUsize::new(0)));
        std::thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                let (answer, asked) = (Arc::clone(&answer), Arc::clone(&asked));
                let (most, now) = (Arc::clone(&most), Arc::clone(&now));
                std::thread::spawn(move || {
                    let Some(mut request) = read(&stream) else {
                        return;
                    };
                    {
                        let mut asked = asked.lock().unwrap();
                        request.number = asked.len();
                        asked.push(request.clone());
                    }
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    let reply = answer(&request);
                    if matches!(reply.body, Body::Stream(_)) {
                        now.fetch_sub(1, Ordering::SeqCst);
                        let _ = reply.write(stream);
                    } else {
                        std::thread::sleep(reply.after);
                        now.fetch_sub(1, Ordering::SeqCst);
                        let _ = reply.slowly(Duration::ZERO).write(stream);
                    }
                });
            }
        });
        server
    }

    pub fn site(&self) -> Site {
        Site {
            root: self.root.clone(),
            pause: Duration::from_millis(60),
            silence: Duration::from_millis(1500),
            return_after: Duration::from_millis(10),
        }
    }

    pub fn client(&self) -> Client {
        Client::new(self.site(), None).unwrap()
    }

    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    /// The paths of what was posted, with the forms behind them.
    pub fn posted(&self) -> Vec<String> {
        let posts = self
            .asked()
            .into_iter()
            .filter(|asked| asked.method == "POST");
        posts
            .map(|asked| format!("{} {}", asked.path, asked.body).trim().to_owned())
            .collect()
    }

    pub fn most_at_once(&self) -> usize {
        self.most.load(Ordering::SeqCst)
    }
}

fn read(stream: &TcpStream) -> Option<Asked> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut words = line.split(' ');
    let (method, path) = (words.next()?.to_owned(), words.next()?.to_owned());
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim().split_once(": ") else {
            break;
        };
        headers.push((name.to_owned(), value.to_owned()));
    }
    let mut asked = Asked {
        number: 0,
        method,
        path,
        headers,
        body: String::new(),
    };
    let length = asked
        .header("content-length")
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    asked.body = String::from_utf8(body).ok()?;
    Some(asked)
}
