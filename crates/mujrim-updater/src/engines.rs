//! Engines of other authors, from the releases on their own pages.
//!
//! The newest release is looked up when it is asked for. The build that suits the processor best
//! is fetched, compared with the checksum that the page publishes for it, and only then put where
//! the app looks for engines. An engine without a published checksum is refused.

use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::download::{FetchError, client, download_until, sha256_file};

const RECORD: &str = "release.json";

/// What a build needs from the processor, from the least to the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Any processor of its kind.
    Any,
    Sse4,
    Avx2,
    Bmi2,
    Avx512,
    /// AVX-512 with the instructions of Ice Lake and Zen 4.
    Avx512Vbmi2,
    /// The dot products of newer ARM processors.
    Dotprod,
}

impl Level {
    #[cfg(target_arch = "x86_64")]
    fn runs_here(self) -> bool {
        use std::arch::is_x86_feature_detected as has;
        match self {
            Self::Any => true,
            Self::Sse4 => has!("sse4.1") && has!("popcnt"),
            Self::Avx2 => has!("avx2"),
            Self::Bmi2 => has!("avx2") && has!("bmi2") && has!("fma"),
            Self::Avx512 => {
                Self::Bmi2.runs_here()
                    && has!("avx512f")
                    && has!("avx512bw")
                    && has!("avx512cd")
                    && has!("avx512dq")
                    && has!("avx512vl")
            }
            Self::Avx512Vbmi2 => {
                Self::Avx512.runs_here()
                    && has!("avx512vbmi")
                    && has!("avx512vbmi2")
                    && has!("avx512vnni")
            }
            Self::Dotprod => false,
        }
    }

    #[cfg(target_arch = "aarch64")]
    fn runs_here(self) -> bool {
        match self {
            Self::Any => true,
            Self::Dotprod => std::arch::is_aarch64_feature_detected!("dotprod"),
            _ => false,
        }
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    fn runs_here(self) -> bool {
        self == Self::Any
    }
}

/// One of the files of a release, known by how its name ends.
#[derive(Debug, PartialEq, Eq)]
struct Build {
    os: &'static str,
    arch: &'static str,
    level: Level,
    ending: &'static str,
}

const fn build(os: &'static str, arch: &'static str, level: Level, ending: &'static str) -> Build {
    Build {
        os,
        arch,
        level,
        ending,
    }
}

const X64: &str = "x86_64";
const ARM: &str = "aarch64";

/// An engine that its authors publish as a program.
#[derive(Debug, PartialEq, Eq)]
pub struct Engine {
    /// Its name, and that of its file.
    pub name: &'static str,
    /// Where it is published on GitHub.
    pub repository: &'static str,
    pub licence: &'static str,
    /// How much is fetched, roughly.
    pub megabytes: u32,
    /// The best ones first.
    builds: &'static [Build],
}

pub const ENGINES: &[Engine] = &[
    Engine {
        name: "Stockfish",
        repository: "official-stockfish/Stockfish",
        licence: "GPL-3.0",
        megabytes: 82,
        builds: &[
            build("linux", X64, Level::Any, "linux-x86-64-universal.tar.gz"),
            build("linux", ARM, Level::Any, "linux-arm64-universal.tar.gz"),
            build("macos", X64, Level::Any, "macos-universal.tar.gz"),
            build("macos", ARM, Level::Any, "macos-universal.tar.gz"),
            build("windows", X64, Level::Any, "windows-x86-64-universal.zip"),
            build("windows", ARM, Level::Any, "windows-arm64-universal.zip"),
        ],
    },
    Engine {
        name: "Reckless",
        repository: "codedeliveryservice/Reckless",
        licence: "AGPL-3.0",
        megabytes: 65,
        builds: &[
            build("linux", X64, Level::Avx512, "linux-avx512"),
            build("linux", X64, Level::Bmi2, "linux-avx2"),
            build("linux", X64, Level::Any, "linux-generic"),
            build("macos", ARM, Level::Any, "macos"),
            build("windows", X64, Level::Avx512, "windows-avx512.exe"),
            build("windows", X64, Level::Bmi2, "windows-avx2.exe"),
            build("windows", X64, Level::Any, "windows-generic.exe"),
        ],
    },
    Engine {
        name: "PlentyChess",
        repository: "Yoshie2000/PlentyChess",
        licence: "GPL-3.0",
        megabytes: 54,
        builds: &[
            build("linux", X64, Level::Avx512Vbmi2, "linux-avx512vbmi2"),
            build("linux", X64, Level::Avx512, "linux-avx512"),
            build("linux", X64, Level::Bmi2, "linux-bmi2"),
            build("linux", X64, Level::Avx2, "linux-avx2"),
            build("linux", X64, Level::Any, "linux-generic"),
            build("linux", ARM, Level::Any, "linux-neon"),
            build("macos", ARM, Level::Any, "macos-neon"),
            build(
                "windows",
                X64,
                Level::Avx512Vbmi2,
                "windows-avx512vbmi2.exe",
            ),
            build("windows", X64, Level::Avx512, "windows-avx512.exe"),
            build("windows", X64, Level::Bmi2, "windows-bmi2.exe"),
            build("windows", X64, Level::Avx2, "windows-avx2.exe"),
            build("windows", X64, Level::Any, "windows-generic.exe"),
        ],
    },
    Engine {
        name: "Viridithas",
        repository: "cosmobobak/viridithas",
        licence: "AGPL-3.0",
        megabytes: 58,
        builds: &[
            build("linux", X64, Level::Avx512, "linux-x86-64-v4"),
            build("linux", X64, Level::Bmi2, "linux-x86-64-v3"),
            build("linux", ARM, Level::Dotprod, "linux-aarch64-dotprod"),
            build("linux", ARM, Level::Any, "linux-aarch64-generic"),
            build("macos", ARM, Level::Any, "macos-aarch64"),
            build("windows", X64, Level::Avx512, "win-x86-64-v4.exe"),
            build("windows", X64, Level::Bmi2, "win-x86-64-v3.exe"),
        ],
    },
    Engine {
        name: "Stormphrax",
        repository: "Ciekce/Stormphrax",
        licence: "GPL-3.0",
        megabytes: 57,
        builds: &[
            build("linux", X64, Level::Avx512, "-avx512"),
            build("linux", X64, Level::Bmi2, "-avx2-bmi2"),
            build("macos", ARM, Level::Any, "apple-m1"),
            build("windows", X64, Level::Avx512, "-avx512.exe"),
            build("windows", X64, Level::Bmi2, "-avx2-bmi2.exe"),
        ],
    },
    Engine {
        name: "Avalanche",
        repository: "SnowballSH/Avalanche",
        licence: "GPL-3.0",
        megabytes: 26,
        builds: &[
            build("linux", X64, Level::Avx512, "x86_64-linux-avx512"),
            build("linux", X64, Level::Bmi2, "x86_64-linux-v3"),
            build("linux", ARM, Level::Any, "aarch64-linux"),
            build("macos", X64, Level::Bmi2, "x86_64-macos-v3"),
            build("macos", ARM, Level::Any, "aarch64-macos"),
            build("windows", X64, Level::Avx512, "x86_64-windows-avx512.exe"),
            build("windows", X64, Level::Bmi2, "x86_64-windows-v3.exe"),
        ],
    },
    Engine {
        name: "Alexandria",
        repository: "PGG106/Alexandria",
        licence: "GPL-3.0",
        megabytes: 41,
        builds: &[
            build("windows", X64, Level::Avx512, "-avx512.exe"),
            build("windows", X64, Level::Bmi2, "-bmi2.exe"),
            build("windows", X64, Level::Avx2, "-avx2.exe"),
        ],
    },
    Engine {
        name: "Berserk",
        repository: "jhonnold/berserk",
        licence: "GPL-3.0",
        megabytes: 27,
        builds: &[
            build("windows", X64, Level::Avx512, "-avx512-pext.exe"),
            build("windows", X64, Level::Bmi2, "-avx2-pext.exe"),
            build("windows", X64, Level::Avx2, "-avx2.exe"),
            build("windows", X64, Level::Sse4, "-sse41.exe"),
            build("windows", X64, Level::Any, "-x86-64.exe"),
        ],
    },
    Engine {
        name: "Caissa",
        repository: "Witek902/Caissa",
        licence: "MIT",
        megabytes: 79,
        builds: &[
            build("windows", X64, Level::Avx512Vbmi2, "-avx512icl.exe"),
            build("windows", X64, Level::Avx512, "-avx512.exe"),
            build("windows", X64, Level::Bmi2, "-avx2-bmi2.exe"),
            build("windows", X64, Level::Avx2, "-avx2.exe"),
            build("windows", X64, Level::Sse4, "-sse4-popcnt.exe"),
            build("windows", X64, Level::Any, "-sse2.exe"),
        ],
    },
];

/// The engines with a build that runs on this computer.
pub fn offered() -> impl Iterator<Item = &'static Engine> {
    ENGINES
        .iter()
        .filter(|engine| engine.builds_here().next().is_some())
}

pub fn named(name: &str) -> Option<&'static Engine> {
    ENGINES
        .iter()
        .find(|engine| engine.name.eq_ignore_ascii_case(name.trim()))
}

/// The engines that somebody asks for, each once: by name, by the number in the list of
/// [`offered`], or `all`. Commas and spaces part them.
pub fn chosen(words: &str) -> Result<Vec<&'static Engine>, String> {
    let offered: Vec<_> = offered().collect();
    if offered.is_empty() && !words.trim().is_empty() {
        return Err("Nobody publishes another engine for this computer.".to_owned());
    }
    let mut chosen: Vec<&Engine> = Vec::new();
    let words = words
        .split([',', ' ', '\t'])
        .filter(|word| !word.is_empty());
    for word in words {
        if word.eq_ignore_ascii_case("all") {
            return Ok(offered);
        }
        let by_number = word.parse::<usize>().ok();
        let engine = match by_number {
            Some(number) => number.checked_sub(1).and_then(|at| offered.get(at)),
            None => offered
                .iter()
                .find(|one| one.name.eq_ignore_ascii_case(word)),
        };
        let Some(engine) = engine.copied() else {
            let why = match named(word) {
                Some(engine) => format!("{} has no build for this computer.", engine.name),
                None => format!("There is no engine '{word}' to download."),
            };
            let names: Vec<_> = offered.iter().map(|one| one.name).collect();
            return Err(format!("{why} You can have: {}", names.join(", ")));
        };
        if !chosen.contains(&engine) {
            chosen.push(engine);
        }
    }
    Ok(chosen)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    /// `sha256:` and the checksum. Old releases have none.
    digest: Option<String>,
    browser_download_url: String,
}

/// What is installed of an engine, kept beside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// The name that its authors gave the release.
    pub release: String,
    /// The file that was fetched.
    pub file: String,
    pub sha256: String,
}

/// How fetching an engine ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It was the newest one already.
    Current(Installed),
    Fetched(Installed),
}

/// Where releases are looked up and where their files may come from.
struct Hosts {
    api: String,
    files: String,
}

impl Default for Hosts {
    fn default() -> Self {
        Self {
            api: "https://api.github.com".to_owned(),
            files: "https://github.com".to_owned(),
        }
    }
}

impl Engine {
    fn builds_here(&self) -> impl Iterator<Item = &Build> {
        self.builds.iter().filter(|build| {
            build.os == std::env::consts::OS
                && build.arch == std::env::consts::ARCH
                && build.level.runs_here()
        })
    }

    /// Its own folder among the engines.
    fn home(&self, engines: &Path) -> PathBuf {
        engines.join(self.name)
    }

    /// Its program, whether it is there or not.
    pub fn program(&self, engines: &Path) -> PathBuf {
        let name = format!("{}{}", self.name, std::env::consts::EXE_SUFFIX);
        self.home(engines).join(name)
    }

    pub fn installed(&self, engines: &Path) -> Option<Installed> {
        let text = fs::read_to_string(self.home(engines).join(RECORD)).ok()?;
        let known = serde_json::from_str(&text).ok()?;
        self.program(engines).is_file().then_some(known)
    }

    /// Fetches the newest release into the folder of the engines. What has arrived of it stays
    /// when `stop` is set, and the next call goes on from there.
    pub fn fetch(
        &self,
        engines: &Path,
        on_progress: impl FnMut(u64, Option<u64>),
        stop: &AtomicBool,
    ) -> Result<Outcome, FetchError> {
        self.fetch_from(&Hosts::default(), engines, on_progress, stop)
    }

    fn fetch_from(
        &self,
        hosts: &Hosts,
        engines: &Path,
        on_progress: impl FnMut(u64, Option<u64>),
        stop: &AtomicBool,
    ) -> Result<Outcome, FetchError> {
        let client = client().map_err(FetchError::Permanent)?;
        let address = format!("{}/repos/{}/releases/latest", hosts.api, self.repository);
        let release = client
            .get(&address)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .and_then(reqwest::blocking::Response::json::<Release>)
            .map_err(|error| FetchError::Transient(format!("Release of {}: {error}", self.name)))?;
        let asset = self
            .builds_here()
            .find_map(|build| {
                let fits = |asset: &&Asset| asset.name.to_ascii_lowercase().ends_with(build.ending);
                release.assets.iter().find(fits)
            })
            .ok_or_else(|| {
                let (name, tag) = (self.name, &release.tag_name);
                FetchError::Permanent(format!("{name} {tag} has no build for this computer"))
            })?;
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            // It becomes part of the name of a file.
            .filter(|sum| sum.len() == 64 && sum.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| refused(&asset.name, "has no published checksum"))?
            .to_ascii_lowercase();
        let source = format!("{}/{}/releases/download/", hosts.files, self.repository);
        // Parsed, because `..` in an address leads out of a folder.
        let address = reqwest::Url::parse(&asset.browser_download_url)
            .ok()
            .filter(|address| address.as_str().starts_with(&source));
        let Some(address) = address else {
            return Err(refused(
                &asset.name,
                "does not come from the page of the engine",
            ));
        };
        let new = Installed {
            release: release.tag_name.clone(),
            file: asset.name.clone(),
            sha256,
        };
        if self.installed(engines).as_ref() == Some(&new) {
            return Ok(Outcome::Current(new));
        }

        // Nothing is looked for as an engine in here. The checksum keeps releases apart.
        let arriving = engines.with_extension("arriving");
        fs::create_dir_all(&arriving).map_err(|error| disk("Create a folder", &error))?;
        let file = arriving.join(format!("{}-{}", self.name, new.sha256));
        let address = address.as_str();
        download_until(&client, address, &file, Some(asset.size), on_progress, stop)?;
        let actual = sha256_file(&file).map_err(|error| disk("Checksum", &error))?;
        if actual != new.sha256 {
            let _ = fs::remove_file(&file);
            return Err(refused(
                &asset.name,
                "does not match its published checksum",
            ));
        }
        if stop.load(Ordering::Relaxed) {
            return Err(FetchError::Stopped);
        }
        let put = self.put(&file, &new, engines);
        let _ = fs::remove_file(&file);
        put.map_err(|error| disk("Install", &error))?;
        Ok(Outcome::Fetched(new))
    }

    /// Takes the program out of what was fetched and puts it in its place in one step.
    fn put(&self, fetched: &Path, new: &Installed, engines: &Path) -> std::io::Result<()> {
        let home = self.home(engines);
        fs::create_dir_all(&home)?;
        let staged = fetched.with_extension("program");
        let mut out = File::create(&staged)?;
        if new.file.ends_with(".tar.gz") {
            from_tar(fetched, &mut out)?;
        } else if new.file.ends_with(".zip") {
            from_zip(fetched, &mut out)?;
        } else {
            std::io::copy(&mut File::open(fetched)?, &mut out)?;
        }
        out.sync_all()?;
        drop(out);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&staged, self.program(engines))?;
        let record = home.join("release.new");
        let mut out = File::create(&record)?;
        out.write_all(&serde_json::to_vec_pretty(new)?)?;
        out.sync_all()?;
        fs::rename(record, home.join(RECORD))
    }

    /// Takes the engine off this computer, if it came from here.
    pub fn remove(&self, engines: &Path) -> Result<bool, String> {
        if self.installed(engines).is_none() {
            return Ok(false);
        }
        fs::remove_file(self.program(engines))
            .and_then(|()| fs::remove_file(self.home(engines).join(RECORD)))
            .map_err(|error| format!("Remove {}: {error}", self.name))?;
        // Something of the person's own may lie in it.
        let _ = fs::remove_dir(self.home(engines));
        Ok(true)
    }
}

fn refused(file: &str, why: &str) -> FetchError {
    FetchError::Permanent(format!("{file} {why}, so it was not installed"))
}

fn disk(action: &str, error: &std::io::Error) -> FetchError {
    FetchError::Permanent(format!("{action}: {error}"))
}

fn no_program() -> std::io::Error {
    std::io::Error::other("there is no program in the archive")
}

/// The program is by far the largest file of an archive: its network is inside it. Only its
/// contents are used, so names in the archive cannot lead anywhere.
fn from_tar(archive: &Path, out: &mut File) -> std::io::Result<()> {
    let open = || -> std::io::Result<_> {
        let file = BufReader::new(File::open(archive)?);
        Ok(tar::Archive::new(flate2::read::GzDecoder::new(file)))
    };
    let mut largest = (0, 0);
    for (at, entry) in open()?.entries()?.enumerate() {
        let entry = entry?;
        if entry.header().entry_type().is_file() {
            largest = largest.max((entry.size(), at));
        }
    }
    if largest.0 == 0 {
        return Err(no_program());
    }
    let mut again = open()?;
    let mut entry = again.entries()?.nth(largest.1).ok_or_else(no_program)??;
    std::io::copy(&mut entry, out)?;
    Ok(())
}

fn from_zip(archive: &Path, out: &mut File) -> std::io::Result<()> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(archive)?))?;
    let mut largest = (0, 0);
    for at in 0..zip.len() {
        let entry = zip.by_index(at)?;
        if entry.is_file() {
            largest = largest.max((entry.size(), at));
        }
    }
    if largest.0 == 0 {
        return Err(no_program());
    }
    let entry = zip.by_index(largest.1)?;
    std::io::copy(&mut entry.take(largest.0), out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::net::TcpListener;

    const EVERYWHERE: &[Build] = &[build(
        std::env::consts::OS,
        std::env::consts::ARCH,
        Level::Any,
        "-build.tar.gz",
    )];

    const TOY: Engine = Engine {
        name: "Toy",
        repository: "ada/toy",
        licence: "MIT",
        megabytes: 1,
        builds: EVERYWHERE,
    };

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("mujrim-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn archive(program: &[u8]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, body) in [("toy/readme", &b"read me"[..]), ("toy/toy", program)] {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    /// A page with one release. Its description is made from the address of the page.
    fn page(body: Vec<u8>, about: impl Fn(&str) -> String + Send + 'static) -> Hosts {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let here = root.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let told = about(&here).into_bytes();
                let answer = if first.contains("/releases/latest") {
                    &told
                } else {
                    &body
                };
                let length = answer.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(answer);
            }
        });
        Hosts {
            api: root.clone(),
            files: root,
        }
    }

    fn told(tag: &str, size: usize, digest: &str, source: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","assets":[{{"name":"Toy-{tag}-build.tar.gz","size":{size},
            "digest":{digest},"browser_download_url":"{source}"}}]}}"#
        )
    }

    fn digest(body: &[u8]) -> String {
        let file = folder("digest").join("body");
        fs::write(&file, body).unwrap();
        sha256_file(&file).unwrap()
    }

    fn fetch(hosts: &Hosts, engines: &Path) -> Result<Outcome, FetchError> {
        TOY.fetch_from(hosts, engines, |_, _| {}, &AtomicBool::new(false))
    }

    #[test]
    fn an_engine_is_fetched_once_and_can_be_removed() {
        let root = folder("toy-engine");
        let engines = root.join("engines");
        let body = archive(b"a program that is longer than its readme");
        let (size, sum) = (body.len(), digest(&body));
        let hosts = page(body, move |root| {
            let source = format!("{root}/ada/toy/releases/download/v1/toy.tar.gz");
            told("v1", size, &format!("\"sha256:{sum}\""), &source)
        });
        assert!(
            matches!(fetch(&hosts, &engines), Ok(Outcome::Fetched(new)) if new.release == "v1")
        );
        let program = TOY.program(&engines);
        assert!(fs::read(&program).unwrap().starts_with(b"a program"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                program.metadata().unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        assert!(matches!(fetch(&hosts, &engines), Ok(Outcome::Current(_))));
        assert_eq!(
            fs::read_dir(root.join("engines.arriving")).unwrap().count(),
            0
        );
        assert_eq!(TOY.remove(&engines), Ok(true));
        assert!(!program.exists() && TOY.installed(&engines).is_none());
        assert_eq!(TOY.remove(&engines), Ok(false));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn what_cannot_be_trusted_is_not_installed() {
        let root = folder("toy-doubt");
        let engines = root.join("engines");
        let body = archive(b"another program that nobody has vouched for");
        let size = body.len();
        let sum = format!("\"sha256:{}\"", digest(&body));
        let wrong = format!("\"sha256:{}\"", "0".repeat(64));
        let own = "ada/toy/releases/download/v1/toy.tar.gz";
        for (sum, place, why) in [
            (wrong, own, "does not match"),
            ("null".to_owned(), own, "no published checksum"),
            (
                format!("\"sha256:/../../{}\"", "0".repeat(57)),
                own,
                "no published checksum",
            ),
            (
                sum.clone(),
                "ada/toy/releases/download/../../../../eve/toy.tar.gz",
                "the page of the engine",
            ),
            (
                sum,
                "eve/toy/releases/download/v1/toy.tar.gz",
                "the page of the engine",
            ),
        ] {
            let hosts = page(body.clone(), move |root| {
                told("v1", size, &sum, &format!("{root}/{place}"))
            });
            let problem = fetch(&hosts, &engines).unwrap_err().to_string();
            assert!(problem.contains(why), "{problem}");
            assert!(!TOY.program(&engines).exists());
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn the_largest_file_of_a_zip_is_the_program() {
        let root = folder("toy-zip");
        let file = root.join("toy.zip");
        let mut zip = zip::ZipWriter::new(File::create(&file).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, body) in [("../../out", "x"), ("toy.exe", "the program")] {
            zip.start_file(name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let program = root.join("program");
        from_zip(&file, &mut File::create(&program).unwrap()).unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"the program");
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn engines_are_chosen_by_name_by_number_or_all() {
        let names = |words: &str| -> Result<Vec<&str>, String> {
            Ok(chosen(words)?.iter().map(|one| one.name).collect())
        };
        assert_eq!(names(""), Ok(Vec::new()));
        assert_eq!(names("stockfish, 1  Stockfish"), Ok(vec!["Stockfish"]));
        let all = offered().count();
        assert_eq!(chosen("All").map(|all| all.len()), Ok(all));
        assert_eq!(chosen(&all.to_string()).map(|last| last.len()), Ok(1));
        for wrong in ["0", "99", "Deep Blue"] {
            let error = names(wrong).expect_err("there is none");
            assert!(error.contains("Stockfish"), "{error}");
        }
        #[cfg(not(windows))]
        assert!(
            names("Caissa")
                .expect_err("only Windows")
                .contains("no build for this")
        );
    }

    #[test]
    fn every_engine_has_its_best_build_first() {
        for engine in ENGINES {
            assert!(named(&engine.name.to_lowercase()).is_some());
            for (at, build) in engine.builds.iter().enumerate() {
                let same = |other: &&Build| other.os == build.os && other.arch == build.arch;
                for later in engine.builds[at + 1..].iter().filter(same) {
                    assert!(
                        later.level < build.level,
                        "{} {}",
                        engine.name,
                        build.ending
                    );
                }
            }
        }
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        assert!(offered().any(|engine| engine.name == "Stockfish"));
    }
}
