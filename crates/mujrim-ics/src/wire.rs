//! From bytes to lines: what belongs to telnet and to the prompt is taken out.

/// Longer lines are cut, so that a server cannot fill the memory.
const LONGEST: usize = 8 * 1024;
const PROMPT: &str = "fics% ";

const INTERPRET: u8 = 255;
const WILL: u8 = 251;
const DONT: u8 = 254;

/// Puts lines together from whatever arrives.
#[derive(Default)]
pub struct Ear {
    line: Vec<u8>,
    /// How many bytes of a telnet command are still to be skipped.
    skip: u8,
}

impl Ear {
    /// Calls `each` with every line that is complete.
    pub fn hear(&mut self, bytes: &[u8], mut each: impl FnMut(&str)) {
        for &byte in bytes {
            match byte {
                _ if self.skip > 0 => {
                    // WILL, WONT, DO and DONT name an option behind them.
                    let more = self.skip == 2 && (WILL..=DONT).contains(&byte);
                    self.skip = u8::from(more);
                }
                INTERPRET => self.skip = 2,
                b'\n' => {
                    each(clean(&String::from_utf8_lossy(&self.line)));
                    self.line.clear();
                }
                // Bells and the like.
                0..=8 | 11..=31 | 127 => {}
                _ if self.line.len() < LONGEST => self.line.push(byte),
                _ => {}
            }
        }
    }

    /// What has arrived of the next line. Questions end without one.
    pub fn rest(&self) -> String {
        String::from_utf8_lossy(&self.line).into_owned()
    }

    /// Forgets a question that was answered.
    pub fn answered(&mut self) {
        self.line.clear();
    }
}

fn clean(mut line: &str) -> &str {
    while let Some(rest) = line.strip_prefix(PROMPT) {
        line = rest;
    }
    line.trim_end()
}

/// Makes one line of a command that the server can read. Nothing that a person types can begin a
/// second command.
pub fn command(text: &str) -> String {
    let readable = |letter: char| match letter {
        ' '..='~' => letter,
        _ if letter.is_whitespace() => ' ',
        _ => '?',
    };
    let mut line: String = text.trim().chars().map(readable).take(400).collect();
    line.push('\n');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(bytes: &[u8]) -> Vec<String> {
        let (mut ear, mut lines) = (Ear::default(), Vec::new());
        // However it is cut into packets.
        for part in bytes.chunks(3) {
            ear.hear(part, |line| lines.push(line.to_owned()));
        }
        lines
    }

    #[test]
    fn prompts_bells_and_telnet_do_not_belong_to_a_line() {
        let heard =
            b"\xff\xfb\x01\xff\xfe\x01fics% fics% \x07Hello there\n\r<sc>\n\r\xff\xf1plain\n";
        assert_eq!(lines(heard), ["Hello there", "<sc>", "plain"]);
    }

    #[test]
    fn a_question_stands_at_the_end_without_a_line() {
        let mut ear = Ear::default();
        ear.hear(b"Welcome\n\rlogin: ", |_| {});
        assert_eq!(ear.rest(), "login: ");
        ear.answered();
        assert_eq!(ear.rest(), "");
    }

    #[test]
    fn an_endless_line_is_cut() {
        let mut long = vec![b'a'; 3 * LONGEST];
        long.push(b'\n');
        assert_eq!(lines(&long)[0].len(), LONGEST);
    }

    #[test]
    fn a_message_cannot_hide_a_second_command() {
        assert_eq!(command(" say hi\nresign\r "), "say hi resign\n");
        assert_eq!(command("say für dich"), "say f?r dich\n");
        assert_eq!(command(&"a".repeat(900)).len(), 401);
    }
}
