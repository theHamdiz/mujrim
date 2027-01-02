//! What Windows wants to know about an app: a shortcut in the Start menu, which its search reads as
//! well, and an entry among the installed apps in the settings. The tools for both come with
//! Windows.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{ffi::OsStr, io, os::windows::ffi::OsStrExt, os::windows::process::CommandExt};

use crate::desktop::{APP_COMMENT, APP_NAME};
use crate::packages::ASIDE;

/// Below it Windows keeps what it knows about the apps of a person.
pub const REGISTRY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The path in the form that the shell of Windows reads. `canonicalize` gives another one.
pub fn plain(path: &Path) -> String {
    let path = path.display().to_string();
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
}

/// Writes the shortcut `link` to `app`, whose icon it takes.
pub fn add_shortcut(link: &Path, app: &Path) -> io::Result<()> {
    // The names go by the environment, where nothing in them can be taken for a command.
    let script = "$ErrorActionPreference = 'Stop'; \
        $link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:MUJRIM_LINK); \
        $link.TargetPath = $env:MUJRIM_APP; \
        $link.WorkingDirectory = $env:MUJRIM_FOLDER; \
        $link.Description = $env:MUJRIM_COMMENT; \
        $link.Save()";
    let made = powershell(script)
        .env("MUJRIM_LINK", plain(link))
        .env("MUJRIM_APP", plain(app))
        .env("MUJRIM_FOLDER", plain(app.parent().unwrap_or(app)))
        .env("MUJRIM_COMMENT", APP_COMMENT)
        .output()?;
    succeeded(&made)
}

fn powershell(script: &str) -> Command {
    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW);
    command
}

fn reg(arguments: &[&str]) -> io::Result<Output> {
    Command::new("reg")
        .args(arguments)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

fn succeeded(output: &Output) -> io::Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(io::Error::other(why))
}

fn keys(registry: &str) -> [String; 2] {
    [
        format!(r"{registry}\Uninstall\Mujrim"),
        // With it "mujrim" starts the app from the Run window.
        format!(r"{registry}\App Paths\mujrim.exe"),
    ]
}

/// Lists the package in `home` among the installed apps, with a button that uninstalls it.
pub fn register(registry: &str, home: &Path, version: &str, kilobytes: u64) -> io::Result<()> {
    let app = plain(&home.join("mujrim-hub.exe"));
    let updater = plain(&home.join("mujrim-updater.exe"));
    let folder = plain(home);
    let size = kilobytes.min(u64::from(u32::MAX)).to_string();
    let [installed, started] = keys(registry);
    let remove = format!("\"{updater}\" uninstall");
    let quietly = format!("{remove} --keep");
    for (name, value) in [
        ("DisplayName", APP_NAME),
        ("DisplayVersion", version),
        ("DisplayIcon", &app),
        ("Publisher", "Mujrim"),
        ("URLInfoAbout", "https://mujrim.cc/"),
        ("InstallLocation", &folder),
        ("UninstallString", &remove),
        ("QuietUninstallString", &quietly),
    ] {
        let arguments = [
            "add", &installed, "/v", name, "/t", "REG_SZ", "/d", value, "/f",
        ];
        succeeded(&reg(&arguments)?)?;
    }
    for (name, value) in [
        ("EstimatedSize", size.as_str()),
        ("NoModify", "1"),
        ("NoRepair", "1"),
    ] {
        let arguments = [
            "add",
            &installed,
            "/v",
            name,
            "/t",
            "REG_DWORD",
            "/d",
            value,
            "/f",
        ];
        succeeded(&reg(&arguments)?)?;
    }
    succeeded(&reg(&["add", &started, "/ve", "/d", &app, "/f"])?)
}

/// Whether the entry among the installed apps is about the package in `home`.
pub fn is_registered(registry: &str, home: &Path) -> bool {
    let [installed, _] = keys(registry);
    reg(&["query", &installed, "/v", "InstallLocation"]).is_ok_and(|answer| {
        let text = String::from_utf8_lossy(&answer.stdout);
        text.lines()
            .any(|line| line.trim_end().ends_with(&plain(home)))
    })
}

pub fn unregister(registry: &str) -> io::Result<()> {
    for key in keys(registry) {
        if reg(&["query", &key])?.status.success() {
            succeeded(&reg(&["delete", &key, "/f"])?)?;
        }
    }
    Ok(())
}

/// Windows keeps programs that run, so this one and its like were moved to the folder for
/// temporary files. They are deleted as soon as this program has ended.
pub fn delete_what_was_set_aside() {
    let script = "Wait-Process -Id $env:MUJRIM_WAIT -ErrorAction SilentlyContinue; \
        Remove-Item -Path (Join-Path $env:TEMP ($env:MUJRIM_ASIDE + '*')) -Recurse -Force";
    let _ = powershell(script)
        .env("MUJRIM_WAIT", std::process::id().to_string())
        .env("MUJRIM_ASIDE", ASIDE)
        // The folder a program works in cannot be deleted either.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// What a person answers to a question in a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    Cancel,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(owner: isize, text: *const u16, title: *const u16, kind: u32) -> i32;
}

fn window(text: &str, kind: u32) -> i32 {
    let wide = |text: &str| -> Vec<u16> { OsStr::new(text).encode_wide().chain([0]).collect() };
    let (text, title) = (wide(text), wide(APP_NAME));
    // SAFETY: both texts end with a zero and live until the window is closed.
    unsafe { MessageBoxW(0, text.as_ptr(), title.as_ptr(), kind) }
}

/// Asks with the buttons Yes, No and Cancel. No is chosen at first.
pub fn ask(question: &str) -> Answer {
    const YES_NO_CANCEL: u32 = 0x3;
    const QUESTION: u32 = 0x20;
    const SECOND_BUTTON: u32 = 0x100;
    match window(question, YES_NO_CANCEL | QUESTION | SECOND_BUTTON) {
        6 => Answer::Yes,
        7 => Answer::No,
        _ => Answer::Cancel,
    }
}

pub fn tell(text: &str) {
    const INFORMATION: u32 = 0x40;
    window(text, INFORMATION);
}

/// The shortcut of the app in the folder `programs` of the Start menu.
pub fn shortcut(programs: &Path) -> PathBuf {
    programs.join(format!("{APP_NAME}.lnk"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_is_listed_and_taken_off_the_list() {
        let registry = format!(r"HKCU\Software\MujrimTest{}", std::process::id());
        let home = Path::new(r"\\?\C:\it's a folder\Mujrim");
        register(&registry, home, "1.2.3", 5_000).unwrap();
        assert!(is_registered(&registry, home));
        assert!(!is_registered(&registry, Path::new(r"C:\elsewhere")));
        let listed = reg(&["query", &keys(&registry)[0]]).unwrap();
        let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
        let remove = r#""C:\it's a folder\Mujrim\mujrim-updater.exe" uninstall"#;
        for value in [APP_NAME, "1.2.3", remove, "0x1388"] {
            assert!(listed.contains(value), "{value} in {listed}");
        }
        unregister(&registry).unwrap();
        assert!(!is_registered(&registry, home));
        unregister(&registry).unwrap();
        let _ = reg(&["delete", &registry, "/f"]);
    }
}
