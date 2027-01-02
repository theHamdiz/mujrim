//! Opens pages in the browser of the person.

use std::process::{Command, Stdio};

/// Opens an address. Only what begins like one goes to the system.
pub fn open(address: &str) -> Result<(), String> {
    let refused = || format!("No browser could be opened. Go to {address}");
    if !address.starts_with("https://") && !address.starts_with("http://127.0.0.1:") {
        return Err(refused());
    }
    // Tests must not open pages on the desktop they run on.
    if cfg!(test) {
        return Ok(());
    }
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else {
        Command::new("xdg-open")
    };
    let browser = command
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match browser {
        Ok(status) if status.success() => Ok(()),
        _ => Err(refused()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_go_to_the_browser() {
        assert!(open("https://lichess.org/oauth?a=b").is_ok());
        for other in ["/etc/passwd", "file:///etc/passwd", "--help", "http://x.y"] {
            assert!(open(other).is_err(), "{other}");
        }
    }
}
