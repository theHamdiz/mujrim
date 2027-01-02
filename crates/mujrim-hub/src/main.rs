#![doc = env!("CARGO_PKG_DESCRIPTION")]
#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod agent;
mod app_core;
mod floem_ui;

fn main() -> std::process::ExitCode {
    app_core::memory::share_pools();
    let mut arguments = std::env::args_os().skip(1);
    if let Some(first) = arguments.next() {
        if first == floem_ui::FETCH_DATA {
            return fetch_data(arguments);
        }
        if first == agent::COMMAND {
            return agent::run(arguments);
        }
    }
    floem_ui::run();
    std::process::ExitCode::SUCCESS
}

/// Downloads training data in a program without a window: the folder, then the stage.
fn fetch_data(mut arguments: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    let folder = arguments.next().map(std::path::PathBuf::from);
    let stage = arguments
        .next()
        .and_then(|stage| stage.to_str()?.parse().ok());
    let fetched = match (folder, stage) {
        (Some(folder), Some(stage)) => floem_ui::fetch_data(&folder, stage),
        _ => Err("a folder and a stage are needed".to_owned()),
    };
    match fetched {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod feature_tests {
    #[test]
    fn default_backend_is_floem() {
        const {
            assert!(cfg!(feature = "floem-ui"));
        }
    }
}
