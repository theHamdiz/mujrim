//! The functions of the app for other programs: `mujrim-hub agent list|describe|call`. Answers are
//! JSON on the standard output, the progress of long work is JSON lines on the standard error.
//! No window is opened and no sound is played.

mod about;
mod analysis;
mod bots;
mod courses;
mod develop;
mod downloads;
mod endings;
mod engines;
mod holidays;
mod input;
mod library;
mod lichess;
mod openings;
mod pictures;
mod play;
mod player_lists;
mod players;
mod position;
mod puzzles;
mod radio;
mod rating;
mod review;
mod servers;
mod settings;
mod studies;
#[cfg(test)]
mod tests;
mod tournaments;

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use mujrim_study::database::StudyDatabase;
use mujrim_study::durable;
use serde_json::{Value, json};

use crate::app_core::{background, logic, uci_process};

/// The first argument of the program that leads here.
pub const COMMAND: &str = "agent";

const USAGE: &str =
    "usage: mujrim-hub agent list | describe <tool> | call <tool> --input '<json>' [--pretty]";

/// One function of the app.
pub struct Tool {
    pub name: &'static str,
    pub about: &'static str,
    pub schema: fn() -> Value,
    pub run: fn(&Value) -> Result<Value, String>,
}

impl Tool {
    fn spec(&self) -> Value {
        json!({
            "name": self.name,
            "domain": "app",
            "description": self.about,
            "input_schema": (self.schema)(),
        })
    }
}

fn tools() -> impl Iterator<Item = &'static Tool> {
    [
        settings::TOOLS,
        engines::TOOLS,
        position::TOOLS,
        play::TOOLS,
        players::TOOLS,
        bots::TOOLS,
        lichess::TOOLS,
        servers::TOOLS,
        player_lists::TOOLS,
        analysis::TOOLS,
        library::TOOLS,
        review::TOOLS,
        puzzles::TOOLS,
        holidays::TOOLS,
        radio::TOOLS,
        rating::TOOLS,
        endings::TOOLS,
        openings::TOOLS,
        studies::TOOLS,
        courses::TOOLS,
        tournaments::TOOLS,
        downloads::TOOLS,
        develop::TOOLS,
        pictures::TOOLS,
        about::TOOLS,
    ]
    .into_iter()
    .flatten()
}

fn tool(name: &str) -> Result<&'static Tool, String> {
    tools()
        .find(|tool| tool.name == name)
        .ok_or_else(|| format!("unknown tool '{name}'"))
}

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Request {
    List,
    Describe(String),
    Call { tool: String, input: String },
}

fn parse(arguments: impl Iterator<Item = OsString>) -> Result<(Request, bool), String> {
    let (mut words, mut input, mut pretty) = (Vec::new(), None, false);
    let mut arguments = arguments.map(|argument| {
        argument
            .into_string()
            .map_err(|_| "an argument is not valid UTF-8".to_owned())
    });
    while let Some(argument) = arguments.next().transpose()? {
        if argument == "--pretty" {
            pretty = true;
        } else if argument == "--input" {
            input = Some(arguments.next().ok_or("--input needs a JSON object")??);
        } else if let Some(text) = argument.strip_prefix("--input=") {
            input = Some(text.to_owned());
        } else if argument.starts_with('-') {
            return Err(format!("unknown option '{argument}'\n{USAGE}"));
        } else {
            words.push(argument);
        }
    }
    let words = words.iter().map(String::as_str).collect::<Vec<_>>();
    let request = match (words.as_slice(), input) {
        (["list"], None) => Request::List,
        (["describe", tool], None) => Request::Describe((*tool).to_owned()),
        (["call", tool], input) => Request::Call {
            tool: (*tool).to_owned(),
            input: input.unwrap_or_else(|| "{}".to_owned()),
        },
        _ => return Err(USAGE.to_owned()),
    };
    Ok((request, pretty))
}

fn answer(request: &Request) -> Result<Value, String> {
    match request {
        Request::List => Ok(json!({ "tools": tools().map(Tool::spec).collect::<Vec<_>>() })),
        Request::Describe(name) => Ok(json!({ "tool": tool(name)?.spec() })),
        Request::Call { tool: name, input } => {
            let tool = tool(name)?;
            let input = serde_json::from_str::<Value>(input)
                .map_err(|error| format!("invalid JSON in --input: {error}"))?;
            Ok(json!({ "tool": name, "result": (tool.run)(&input)? }))
        }
    }
}

/// Answers one request and ends with the code for it.
pub fn run(arguments: impl Iterator<Item = OsString>) -> ExitCode {
    let answered = parse(arguments).and_then(|(request, pretty)| {
        let found = on_a_large_stack(move || answer(&request))?;
        let text = if pretty {
            serde_json::to_string_pretty(&found)
        } else {
            serde_json::to_string(&found)
        }
        .map_err(|error| format!("failed to encode JSON output: {error}"))?;
        writeln!(std::io::stdout(), "{text}")
            .map_err(|error| format!("the answer could not be written: {error}"))
    });
    uci_process::shutdown_external_engines();
    mujrim_protocols::kill_all_engine_processes();
    match answered {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The main thread of some systems is too small for a deep tree of variations.
fn on_a_large_stack<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (give, wait) = std::sync::mpsc::channel();
    if !background::beside("mujrim-agent", move || {
        let _ = give.send(work());
    }) {
        return Err("the system has no thread left".to_owned());
    }
    wait.recv()
        .unwrap_or_else(|_| Err("the tool stopped because of an error in the program".to_owned()))
}

/// Tells how far long work has come.
fn progress(news: &Value) {
    let _ = writeln!(std::io::stderr(), "{news}");
}

fn open_library() -> Result<StudyDatabase, String> {
    StudyDatabase::open(logic::study_database_path())
}

fn text_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Writes a file, and replaces another one only if that was asked for.
fn write_file(path: &Path, bytes: &[u8], confirmed: bool) -> Result<Value, String> {
    may_write(path, confirmed)?;
    durable::atomic_write(path, bytes)
        .map_err(|error| format!("{} could not be written: {error}", path.display()))?;
    Ok(json!({ "path": text_of(path), "bytes": bytes.len() }))
}

fn may_write(path: &Path, confirmed: bool) -> Result<(), String> {
    if path.exists() && !confirmed {
        return Err(format!(
            "{} exists already. Add \"confirm\": true to replace it.",
            path.display()
        ));
    }
    Ok(())
}

/// The answer to a step that was not confirmed: nothing is done, and it says what would be.
fn unconfirmed(would: &str, what: &Value) -> Value {
    json!({
        "done": false,
        would: what,
        "note": "Nothing was changed. Call again with \"confirm\": true to do it.",
    })
}
