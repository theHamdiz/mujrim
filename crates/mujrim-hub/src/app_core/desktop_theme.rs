//! Whether a Linux desktop is light or dark. Windows and macOS tell it to the window; Linux
//! answers on the session bus, in the settings of the desktop portal. Three messages are all
//! that takes, so they are written here and no library is needed.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";
/// `color-scheme` of a desktop that wants dark windows. The others are light or have no wish.
const DARK: u32 = 1;
/// Messages of the bus may be larger, but never those that matter here.
const LARGEST: usize = 1 << 20;

/// Tells `tell` whether the desktop is light, now and whenever that changes. Returns when the
/// bus is gone, or at once where there is none.
pub fn follow(tell: impl FnMut(bool)) -> io::Result<()> {
    let bus = connect()?;
    listen(BufReader::new(bus.try_clone()?), bus, tell)
}

fn connect() -> io::Result<UnixStream> {
    let named = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
    for address in named.split(';') {
        let Some(parts) = address.strip_prefix("unix:") else {
            continue;
        };
        for part in parts.split(',') {
            if let Some(path) = part.strip_prefix("path=") {
                return UnixStream::connect(unescape(path));
            }
            #[cfg(target_os = "linux")]
            if let Some(name) = part.strip_prefix("abstract=") {
                use std::os::linux::net::SocketAddrExt;
                let name = unescape(name);
                let address = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
                return UnixStream::connect_addr(&address);
            }
        }
    }
    let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?;
    UnixStream::connect(std::path::Path::new(&folder).join("bus"))
}

/// Addresses write unusual letters as `%2d`.
fn unescape(text: &str) -> String {
    let mut parts = text.split('%');
    let mut plain = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let code = part
            .get(..2)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match code {
            Some(code) => {
                plain.push(char::from(code));
                plain.push_str(&part[2..]);
            }
            None => {
                plain.push('%');
                plain.push_str(part);
            }
        }
    }
    plain
}

fn listen(
    mut from: impl BufRead,
    mut to: impl Write,
    mut tell: impl FnMut(bool),
) -> io::Result<()> {
    // The bus sees by itself who is at the other end of the socket.
    to.write_all(b"\0AUTH EXTERNAL\r\nDATA\r\n")?;
    loop {
        let mut answer = Vec::new();
        from.by_ref().take(512).read_until(b'\n', &mut answer)?;
        if answer.starts_with(b"OK ") {
            break;
        }
        if answer != b"DATA\r\n" {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    to.write_all(b"BEGIN\r\n")?;
    let bus = Target {
        path: "/org/freedesktop/DBus",
        name: "org.freedesktop.DBus",
        interface: "org.freedesktop.DBus",
    };
    let portal = Target {
        path: "/org/freedesktop/portal/desktop",
        name: "org.freedesktop.portal.Desktop",
        interface: "org.freedesktop.portal.Settings",
    };
    let rule = format!(
        "type='signal',interface='{}',member='SettingChanged',arg0='{NAMESPACE}'",
        portal.interface
    );
    let read = 3;
    to.write_all(&call(1, &bus, "Hello", &[]))?;
    to.write_all(&call(2, &bus, "AddMatch", &[&rule]))?;
    to.write_all(&call(read, &portal, "Read", &[NAMESPACE, KEY]))?;
    loop {
        let message = receive(&mut from)?;
        let scheme = match message.kind {
            Kind::Answer(to) if to == read => number(&message.signature, &message.body),
            Kind::Signal => changed(&message),
            _ => None,
        };
        if let Some(scheme) = scheme {
            tell(scheme != DARK);
        }
    }
}

/// The value in the signal that a setting has changed, if it is the one followed here.
fn changed(message: &Message) -> Option<u32> {
    if message.signature != "ssv" {
        return None;
    }
    let mut body = Reader::new(&message.body);
    (body.text()? == NAMESPACE && body.text()? == KEY).then_some(())?;
    body.number("v")
}

fn number(signature: &str, body: &[u8]) -> Option<u32> {
    Reader::new(body).number(signature)
}

struct Target {
    path: &'static str,
    name: &'static str,
    interface: &'static str,
}

/// A call with texts as its arguments.
fn call(serial: u32, target: &Target, method: &str, texts: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    for value in texts {
        put_text(&mut body, value);
    }
    let mut fields = Vec::new();
    for (code, kind, value) in [
        (1, b'o', target.path),
        (2, b's', target.interface),
        (3, b's', method),
        (6, b's', target.name),
    ] {
        pad(&mut fields, 8);
        fields.extend([code, 1, kind, 0]);
        put_text(&mut fields, value);
    }
    if !texts.is_empty() {
        pad(&mut fields, 8);
        fields.extend([8, 1, b'g', 0, texts.len() as u8]);
        fields.extend(texts.iter().map(|_| b's'));
        fields.push(0);
    }
    let mut message = vec![b'l', 1, 0, 1];
    message.extend((body.len() as u32).to_le_bytes());
    message.extend(serial.to_le_bytes());
    message.extend((fields.len() as u32).to_le_bytes());
    message.extend(fields);
    pad(&mut message, 8);
    message.extend(body);
    message
}

fn pad(bytes: &mut Vec<u8>, to: usize) {
    bytes.resize(bytes.len().next_multiple_of(to), 0);
}

fn put_text(bytes: &mut Vec<u8>, text: &str) {
    pad(bytes, 4);
    bytes.extend((text.len() as u32).to_le_bytes());
    bytes.extend(text.as_bytes());
    bytes.push(0);
}

#[derive(Debug, PartialEq)]
enum Kind {
    Answer(u32),
    Signal,
    Other,
}

struct Message {
    kind: Kind,
    signature: String,
    body: Vec<u8>,
}

fn receive(from: &mut impl Read) -> io::Result<Message> {
    let broken = || io::Error::from(io::ErrorKind::InvalidData);
    let mut head = [0; 16];
    from.read_exact(&mut head)?;
    // The bus passes messages on in the byte order of their sender, which is this computer.
    if head[0] != b'l' {
        return Err(broken());
    }
    let size = |at: usize| {
        u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize
    };
    let (body, fields) = (size(4), size(12));
    if body > LARGEST || fields > LARGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut rest = vec![0; fields.next_multiple_of(8) + body];
    from.read_exact(&mut rest)?;
    let (mut signature, mut answers) = (String::new(), None);
    let mut reader = Reader::new(&rest[..fields]);
    while reader.at < fields {
        reader.align(8);
        let code = reader.byte().ok_or_else(broken)?;
        let kind = reader.signature().ok_or_else(broken)?;
        match kind.as_str() {
            "o" | "s" => drop(reader.text().ok_or_else(broken)?),
            "g" => {
                let text = reader.signature().ok_or_else(broken)?;
                if code == 8 {
                    signature = text;
                }
            }
            "u" => {
                let value = reader.u32().ok_or_else(broken)?;
                if code == 5 {
                    answers = Some(value);
                }
            }
            _ => return Err(broken()),
        }
    }
    let kind = match (head[1], answers) {
        (2, Some(call)) => Kind::Answer(call),
        (4, _) => Kind::Signal,
        _ => Kind::Other,
    };
    let body = rest.split_off(fields.next_multiple_of(8));
    Ok(Message {
        kind,
        signature,
        body,
    })
}

/// Reads values, each at a multiple of its own size.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    const fn align(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(count)?;
        let taken = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|byte| byte[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.align(4);
        let bytes = self.take(4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }

    fn ended_text(&mut self, length: usize) -> Option<String> {
        let text = self.take(length)?.to_vec();
        self.take(1)?;
        String::from_utf8(text).ok()
    }

    fn text(&mut self) -> Option<String> {
        let length = self.u32()?;
        self.ended_text(length as usize)
    }

    fn signature(&mut self) -> Option<String> {
        let length = self.byte()?;
        self.ended_text(length.into())
    }

    /// A number, however often it is wrapped.
    fn number(&mut self, signature: &str) -> Option<u32> {
        let mut signature = signature.to_owned();
        // Portals answer `Read` with a value in a value.
        for _ in 0..4 {
            match signature.as_str() {
                "u" => return self.u32(),
                "v" => signature = self.signature()?,
                _ => return None,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message of the bus, as it would arrive.
    fn message(kind: u8, answers: Option<u32>, signature: &str, body: &[u8]) -> Vec<u8> {
        let mut fields = Vec::new();
        if let Some(call) = answers {
            fields.extend([5, 1, b'u', 0]);
            fields.extend(call.to_le_bytes());
        }
        pad(&mut fields, 8);
        fields.extend([7, 1, b's', 0]);
        put_text(&mut fields, ":1.5");
        if !signature.is_empty() {
            pad(&mut fields, 8);
            fields.extend([8, 1, b'g', 0, signature.len() as u8]);
            fields.extend(signature.as_bytes());
            fields.push(0);
        }
        let mut message = vec![b'l', kind, 0, 1];
        message.extend((body.len() as u32).to_le_bytes());
        message.extend(9_u32.to_le_bytes());
        message.extend((fields.len() as u32).to_le_bytes());
        message.extend(fields);
        pad(&mut message, 8);
        message.extend(body);
        message
    }

    fn signal(key: &str, scheme: u32) -> Vec<u8> {
        let mut body = Vec::new();
        put_text(&mut body, NAMESPACE);
        put_text(&mut body, key);
        body.extend([1, b'u', 0]);
        pad(&mut body, 4);
        body.extend(scheme.to_le_bytes());
        message(4, None, "ssv", &body)
    }

    fn heard(bus: &[u8]) -> (Vec<bool>, Vec<u8>) {
        let (mut told, mut said) = (Vec::new(), Vec::new());
        let ended = listen(bus, &mut said, |light| told.push(light));
        assert!(ended.is_err(), "the bus has ended");
        (told, said)
    }

    #[test]
    fn the_desktop_is_asked_once_and_heard_from_then_on() {
        let mut bus = b"DATA\r\nOK 0123\r\n".to_vec();
        bus.extend(message(2, Some(1), "s", &[2, 0, 0, 0, b':', b'1', 0]));
        // A value in a value: light.
        bus.extend(message(
            2,
            Some(3),
            "v",
            &[1, b'v', 0, 1, b'u', 0, 0, 0, 2, 0, 0, 0],
        ));
        bus.extend(signal(KEY, 1));
        bus.extend(signal("contrast", 1));
        bus.extend(signal(KEY, 0));
        let (told, said) = heard(&bus);
        assert_eq!(told, [true, false, true]);
        assert!(said.starts_with(b"\0AUTH EXTERNAL\r\nDATA\r\nBEGIN\r\nl\x01"));
    }

    #[test]
    fn a_strange_bus_does_no_harm() {
        assert!(heard(b"REJECTED\r\n").0.is_empty());
        assert!(heard(&[b'x'; 2000]).0.is_empty());
        let whole = [b"OK 1\r\n".to_vec(), signal(KEY, 1)].concat();
        for end in 0..whole.len() {
            let told = heard(&whole[..end]).0;
            assert!(told.is_empty(), "{end}");
        }
        for at in 6..whole.len() {
            let mut broken = whole.clone();
            broken[at] ^= 0xff;
            heard(&broken);
        }
    }

    #[test]
    fn calls_are_written_as_the_bus_reads_them() {
        let target = Target {
            path: "/a",
            name: "b.c",
            interface: "d.e",
        };
        let call = call(7, &target, "Read", &["x", "y"]);
        let read = receive(&mut &call[..]).expect("a message");
        assert_eq!((read.kind, read.signature.as_str()), (Kind::Other, "ss"));
        let mut body = Reader::new(&read.body);
        assert_eq!(body.text().as_deref(), Some("x"));
        assert_eq!(body.text().as_deref(), Some("y"));
    }

    #[test]
    fn addresses_are_read() {
        assert_eq!(unescape("/run/user/1000/bus"), "/run/user/1000/bus");
        assert_eq!(unescape("/a%2db%zz"), "/a-b%zz");
    }
}
