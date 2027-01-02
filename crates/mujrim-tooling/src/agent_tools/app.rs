//! The tools of the desktop app. Its own program offers them with the same commands and the same
//! answers, so they are only passed on.

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// How the names of the app's tools begin.
pub const PREFIX: &str = "app.";
/// Names the program of the app when it is not beside this one.
const PROGRAM: &str = "MUJRIM_HUB";

/// The app and the commands it understands.
#[derive(Debug)]
pub struct App {
    program: PathBuf,
}

impl App {
    /// The app that `MUJRIM_HUB` names, or the one in the folder of this program.
    pub fn find() -> Result<Self, String> {
        let beside = env::current_exe()
            .ok()
            .and_then(|this| Some(this.parent()?.to_path_buf()));
        Self::at(env::var_os(PROGRAM).as_deref(), beside.as_deref())
    }

    fn at(named: Option<&OsStr>, beside: Option<&Path>) -> Result<Self, String> {
        let name = format!("mujrim-hub{}", env::consts::EXE_SUFFIX);
        let program = match (named, beside) {
            (Some(named), _) => PathBuf::from(named),
            // In a macOS app this program lies with the resources.
            (None, Some(folder)) => [folder.join(&name), folder.join("../MacOS").join(&name)]
                .into_iter()
                .find(|program| program.is_file())
                .unwrap_or_else(|| folder.join(&name)),
            (None, None) => PathBuf::from(&name),
        };
        if program.is_file() {
            return Ok(Self { program });
        }
        Err(format!(
            "the tools {PREFIX}* need the desktop app, which is not at {}. Name it with {PROGRAM}",
            program.display()
        ))
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command.arg("agent").args(arguments);
        command
    }

    fn unusable(&self, error: impl std::fmt::Display) -> String {
        format!("{} could not be used: {error}", self.program.display())
    }

    /// What the app says about each of its tools.
    pub fn tools(&self) -> Result<Vec<Value>, String> {
        let answer = self
            .command(&["list"])
            .output()
            .map_err(|error| self.unusable(error))?;
        if !answer.status.success() {
            let reason = String::from_utf8_lossy(&answer.stderr);
            return Err(self.unusable(reason.trim()));
        }
        let mut list: Value =
            serde_json::from_slice(&answer.stdout).map_err(|error| self.unusable(error))?;
        match list["tools"].take() {
            Value::Array(tools) => Ok(tools),
            _ => Err(self.unusable("it did not list its tools")),
        }
    }

    /// Lets the app answer in the place of this program, which ends with it.
    pub fn answer(&self, arguments: &[&str], pretty: bool) -> Result<(), String> {
        let mut command = self.command(arguments);
        if pretty {
            command.arg("--pretty");
        }
        self.hand_over(command)
    }

    #[cfg(unix)]
    fn hand_over(&self, mut command: Command) -> Result<(), String> {
        use std::os::unix::process::CommandExt;
        Err(self.unusable(command.exec()))
    }

    #[cfg(not(unix))]
    fn hand_over(&self, command: Command) -> Result<(), String> {
        let code = relay(command, &mut std::io::stdout(), &mut std::io::stderr())
            .map_err(|error| self.unusable(error))?;
        std::process::exit(code)
    }
}

/// Runs a program and passes on what it writes. A program with windows has no console of its own
/// on Windows and can only write to pipes.
#[cfg(any(not(unix), test))]
fn relay(
    mut command: Command,
    out: &mut impl std::io::Write,
    err: &mut (impl std::io::Write + Send),
) -> std::io::Result<i32> {
    use std::process::Stdio;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pipes = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|scope| {
        let (answer, news) = pipes;
        let news =
            scope.spawn(move || news.map_or(Ok(0), |mut news| std::io::copy(&mut news, err)));
        let passed = answer.map_or(Ok(0), |mut answer| std::io::copy(&mut answer, out));
        let news = news.join().unwrap_or(Ok(0));
        passed.and(news)
    })?;
    Ok(child.wait()?.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_app_is_named_with_the_way_to_name_it() {
        let nowhere = Path::new("/nowhere");
        let error = App::at(None, Some(nowhere)).expect_err("no app");
        assert!(
            error.contains("nowhere") && error.contains(PROGRAM),
            "{error}"
        );
        let named = OsStr::new("/elsewhere/mujrim-hub");
        let error = App::at(Some(named), Some(nowhere)).expect_err("no app");
        assert!(error.contains("elsewhere"), "{error}");
    }

    #[cfg(unix)]
    mod with_a_script {
        use super::*;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        /// A folder with a program in the place of the app.
        struct Folder(PathBuf);

        impl Folder {
            fn new(name: &str, body: &str) -> Self {
                let folder = env::temp_dir().join(format!("{name}-{}", std::process::id()));
                fs::create_dir_all(&folder).expect("a folder");
                let program = folder.join("mujrim-hub");
                let text = folder.join("script");
                fs::write(&text, format!("#!/bin/sh\n{body}\n")).expect("a script");
                fs::set_permissions(&text, fs::Permissions::from_mode(0o755)).expect("a program");
                // A file this process wrote can still be open in a program that another test is
                // starting, and is then too busy to run. A copy by another process is not.
                let copied = Command::new("cp")
                    .arg("-p")
                    .args([&text, &program])
                    .status();
                assert!(copied.is_ok_and(|status| status.success()));
                Self(folder)
            }

            fn app(&self) -> App {
                App::at(None, Some(&self.0)).expect("the app")
            }
        }

        impl Drop for Folder {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn the_app_lists_its_tools() {
            let folder = Folder::new("lists", r#"echo "{\"tools\":[{\"name\":\"$1.$2\"}]}""#);
            let tools = folder.app().tools().expect("tools");
            assert_eq!(tools[0]["name"], "agent.list");
        }

        #[test]
        fn a_list_that_fails_says_why() {
            let folder = Folder::new("fails", "echo 'error: no disk' >&2; exit 1");
            let error = folder.app().tools().expect_err("no list");
            assert!(error.contains("no disk"), "{error}");
            let folder = Folder::new("odd", "echo '{}'");
            assert!(folder.app().tools().is_err());
        }

        #[test]
        fn answers_news_and_the_code_are_passed_on() {
            let folder = Folder::new("relays", "echo \"$3\"; echo news >&2; exit 3");
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let command = folder.app().command(&["call", "app.x"]);
            let code = relay(command, &mut out, &mut err).expect("it ran");
            assert_eq!(
                (out.as_slice(), err.as_slice()),
                (&b"app.x\n"[..], &b"news\n"[..])
            );
            assert_eq!(code, 3);
        }
    }
}
