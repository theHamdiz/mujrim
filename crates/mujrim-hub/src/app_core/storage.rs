//! Where the app keeps its files. Every path the UI writes to starts here.
//!
//! Tests get a temporary folder of their own per thread, so a test can never read or change the
//! settings, games or tournaments of the person running it.

use std::path::PathBuf;

use mujrim_protocols::catalog::DiscoveredEngine;

/// Settings and the resume files, for example `~/.config/mujrim`.
pub fn config_dir() -> PathBuf {
    root::config().join("mujrim")
}

/// The game library, studies and tournaments, for example `~/.local/share/Mujrim`.
pub fn data_dir() -> PathBuf {
    root::data().join("Mujrim")
}

/// The folders engines are looked for in: beside the app, below the folder it runs in, and where
/// the app puts those that it downloads.
pub fn engine_dirs() -> Vec<PathBuf> {
    let mut folders = root::engines();
    folders.push(downloaded_engines());
    folders
}

/// The engines that the app has downloaded.
pub fn downloaded_engines() -> PathBuf {
    data_dir().join("engines")
}

/// The engines among them that the app knows by name.
pub fn bundled_engines() -> Vec<DiscoveredEngine> {
    root::bundled()
}

/// Where the search for the folder with the training files begins.
pub fn workshop_starts() -> Vec<PathBuf> {
    root::workshop()
}

/// Where the browser saves files, if the system says.
pub fn download_dir() -> Option<PathBuf> {
    root::downloads()
}

/// The folders of this thread, to be used by another one that works for it. In the app there is
/// only one set of them, but every test has its own.
pub use root::Here;

#[cfg(not(test))]
mod root {
    use std::path::PathBuf;

    pub struct Here;

    impl Here {
        pub fn of_this_thread() -> Self {
            Self
        }

        pub fn use_it(self) {}
    }

    pub fn config() -> PathBuf {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn data() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    pub fn downloads() -> Option<PathBuf> {
        dirs::download_dir()
    }

    pub fn workshop() -> Vec<PathBuf> {
        let here = std::env::current_dir().ok();
        let app = std::env::current_exe().ok();
        let app = app.and_then(|app| app.parent().map(std::path::Path::to_path_buf));
        here.into_iter().chain(app).collect()
    }

    pub fn engines() -> Vec<PathBuf> {
        let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        std::env::current_exe().map_or_else(
            |_| Vec::new(),
            |app| mujrim_protocols::catalog::engine_search_roots(&app, &here),
        )
    }

    pub fn bundled() -> Vec<super::DiscoveredEngine> {
        mujrim_protocols::catalog::discover_bundled_engines_from_environment().unwrap_or_default()
    }
}

#[cfg(test)]
mod root {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn create() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "mujrim-hub-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).expect("temporary test folder");
            Self(path)
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    thread_local! {
        static ROOT: RefCell<Arc<TestRoot>> = RefCell::new(Arc::new(TestRoot::create()));
    }

    pub struct Here(Arc<TestRoot>);

    impl Here {
        pub fn of_this_thread() -> Self {
            Self(ROOT.with_borrow(Arc::clone))
        }

        pub fn use_it(self) {
            ROOT.set(self.0);
        }
    }

    fn folder(name: &str) -> PathBuf {
        ROOT.with_borrow(|root| root.0.join(name))
    }

    pub fn config() -> PathBuf {
        folder("config")
    }

    pub fn data() -> PathBuf {
        folder("data")
    }

    pub fn downloads() -> Option<PathBuf> {
        Some(folder("downloads"))
    }

    pub fn engines() -> Vec<PathBuf> {
        vec![folder("engines")]
    }

    pub fn bundled() -> Vec<super::DiscoveredEngine> {
        Vec::new()
    }

    pub fn workshop() -> Vec<PathBuf> {
        vec![folder("workshop")]
    }
}

#[cfg(all(test, unix))]
pub mod test_support {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// A program for a test: a shell script in the temporary folder of the test.
    pub fn script(name: &str, body: &str) -> PathBuf {
        let folder = super::data_dir().join("programs");
        write_script(&folder, name, body)
    }

    /// Moves its knights out and back, so that every game is drawn by repetition.
    pub const KNIGHTS: &str = r#"n=0
while read -r line; do case "$line" in
uci) echo "id name Knights"; echo uciok;;
isready) echo readyok;;
position*moves*) set -- ${line#*moves }; n=$#;;
position*) n=0;;
go*) case $((n % 4)) in 0) m=g1f3;; 1) m=g8f6;; 2) m=f3g1;; *) m=f6g8;; esac
echo "info depth 3 score cp 12 nodes 9 nps 900 pv $m"; echo "bestmove $m";;
quit) exit 0;;
esac; done"#;

    /// The same, where the app finds it as an engine.
    pub fn engine(name: &str, body: &str) -> PathBuf {
        write_script(&super::engine_dirs()[0], name, body)
    }

    pub fn write_script(folder: &std::path::Path, name: &str, body: &str) -> PathBuf {
        std::fs::create_dir_all(folder).expect("folder for test programs");
        let (text, program) = (folder.join(format!("{name}.txt")), folder.join(name));
        std::fs::write(&text, format!("#!/bin/sh\n{body}\n")).expect("test program");
        std::fs::set_permissions(&text, std::fs::Permissions::from_mode(0o755))
            .expect("permission to run");
        // Another process writes the file that is run. One this process wrote could still be
        // open in a program that another test is just starting, and then it is "busy".
        let copied = std::process::Command::new("cp")
            .arg("-p")
            .args([&text, &program])
            .status();
        assert!(copied.is_ok_and(|status| status.success()));
        program
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_use_a_temporary_folder_of_their_own() {
        let here = config_dir();
        assert!(here.starts_with(std::env::temp_dir()));
        assert!(data_dir().starts_with(std::env::temp_dir()));
        let other = std::thread::spawn(config_dir).join().expect("thread");
        assert_ne!(here, other);
        let root = Here::of_this_thread();
        let shared = std::thread::spawn(move || {
            root.use_it();
            config_dir()
        });
        assert_eq!(here, shared.join().expect("thread"));
    }
}
