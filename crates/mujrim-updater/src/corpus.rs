//! Training positions scored by Leela, fetched in stages that double in size.
//!
//! Training starts on stage 1 while later stages arrive. Every file is pinned to
//! a dataset revision and a SHA-256, and appears under its final name only after
//! the checksum matches, so [`ready_files`] never returns a partial file.

use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::download::{Backoff, PinnedFile, download_pinned, part_path, resume_len, sha256_file};

pub const CORPUS_DIR: &str = "gendata/corpus";

/// Space left untouched on the target drive for checkpoints and everything else.
pub const RESERVED_BYTES: u64 = 40_000_000_000;

/// Which engine produced the scores; each family uses its own scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScoreSource {
    LeelaGame,
    LeelaSearchTree,
    Fishtest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CorpusRepo {
    pub name: &'static str,
    pub revision: &'static str,
    pub source: ScoreSource,
}

pub const BT6_GAMES: CorpusRepo = CorpusRepo {
    name: "xushawn/train-binpacks-bt6",
    revision: "9b46d0a3b648cf7b5ac6693a4e545704b53352e3",
    source: ScoreSource::LeelaGame,
};
pub const BT6_SEARCH_TREE: CorpusRepo = CorpusRepo {
    name: "xushawn/sf-searchtree-bt6",
    revision: "b86edb7c8fb3b351d900935d6315f59f2c7dda90",
    source: ScoreSource::LeelaSearchTree,
};
pub const BT4_GAMES: CorpusRepo = CorpusRepo {
    name: "xushawn/test80-bt4-relabel",
    revision: "9945c84208fed94cc3ff7b6c19fdcc60d56f3ce1",
    source: ScoreSource::LeelaGame,
};
pub const FISHTEST_LTC: CorpusRepo = CorpusRepo {
    name: "xushawn/fishtest-ltc-binpacks",
    revision: "ef52ca39bc0a3244a14f6bbbaa4670c64f02b342",
    source: ScoreSource::Fishtest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CorpusFile {
    pub repo: &'static CorpusRepo,
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

impl CorpusFile {
    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/datasets/{}/resolve/{}/{}",
            self.repo.name, self.repo.revision, self.name
        )
    }

    pub fn path(&self, dir: &Path) -> PathBuf {
        let folder = self.repo.name.rsplit('/').next().unwrap_or(self.repo.name);
        dir.join(folder).join(self.name)
    }

    pub fn is_ready(&self, dir: &Path) -> bool {
        self.path(dir)
            .metadata()
            .is_ok_and(|metadata| metadata.len() == self.size)
    }

    fn bytes_present(&self, dir: &Path) -> u64 {
        if self.is_ready(dir) {
            self.size
        } else {
            resume_len(&part_path(&self.path(dir))).min(self.size)
        }
    }
}

/// Each stage adds about as much data as all earlier stages together.
pub const STAGES: &[&[CorpusFile]] = &[
    // Stage 1
    &[
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-11-nov-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 6_971_866_291,
            sha256: "46497c8ed076637b5dabc8ca147ad575274c3ce98fc58941709816aa679523cb",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2024-01-jan-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 8_979_426_512,
            sha256: "3cf2fbc30d1c27c219837a3b9ace90325ffbed1b00a0b1d5d423ea5c2620f862",
        },
    ],
    // Stage 2
    &[
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.000.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_066_054_308,
            sha256: "6c66167b6172f369ae3830ae676709cd46263795c35a7377c87ec5e23116d828",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.001.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_206_226_212,
            sha256: "474f091baa4f5deea0994312a84a4f8a0bf4e66605cde3b4f8127729fd0382e1",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.002.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_213_513_862,
            sha256: "42dd71bb4ff2bfe457a79a260f9ab89e94345208f1e8e9ec9521ec3f6eb15fbf",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.003.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_218_993_562,
            sha256: "f09cbcc497f347a6aa5f1d1302909ff63e5c2dba90d1fd2c8ec93e8ed2e72b0a",
        },
    ],
    // Stage 3
    &[
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-12-dec-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 7_719_221_735,
            sha256: "f9dde74aedb109601ea538400af56d44be200efb2f371c0ee1f34fdc66d75424",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2024-02-feb-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 8_077_311_850,
            sha256: "88ddd745b4beb668f128c1f77728002fc8beb60104c42d82f0a508ffc3c16a31",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-10-oct-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 7_716_604_605,
            sha256: "72da32b4f3b2e422e80a4972a9e0dd46b23a3669ba4ce1033256a3ded2f36b31",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-09-sep-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 8_341_939_976,
            sha256: "6401ef6a97d58c9a5a0fb0da451b005ce70fb31a043fc86065eb183a5636e3db",
        },
    ],
    // Stage 4
    &[
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-08-aug-2tb7p.v6.min.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 7_042_932_612,
            sha256: "a948fdfb71849de078103e060ec06c7cd95dbb51ad5a6e22c0974be3508c1ef7",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-07-jul-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.part_0.binpack",
            size: 8_015_889_214,
            sha256: "647655cbc0284554208fa033f28a480cec33fd46ac9568702472f93989b5b3f8",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-07-jul-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.part_1.binpack",
            size: 7_975_430_534,
            sha256: "79ed6a48b1afd018ceeaff1879ff1af8dc9df1ed4b83d5bef84fdfe6ce50068a",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-06-jun-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.part_0.binpack",
            size: 8_732_785_575,
            sha256: "09739c47fbe1a2102527ba484c110d7a66646e4b185cef2d3d7b8f455fbc3893",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-06-jun-2tb7p.min-v2.v6.relabel-BT6-1024x24x32h-swa-7000000.part_1.binpack",
            size: 8_685_447_445,
            sha256: "ab17888306db8bf4558836d45c2db69f8a81495170124bcaa60c5b2f06040845",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.004.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_211_847_386,
            sha256: "c56ace401ea766c8383cd73389d2f8700343be4f5142f849bf36eddf843f343f",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.005.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_175_653_256,
            sha256: "0cee992d9c3d37bbe74f86f4359a9f55f0c7d75306b4f75ed1c15884c499748d",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.006.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_173_621_400,
            sha256: "c40b03b8761b7eefeec765f759032ce418d1410a352474c312cca533823fc70d",
        },
        CorpusFile {
            repo: &FISHTEST_LTC,
            name: "ltc-2026-10-a.v6.binpack",
            size: 656_393_953,
            sha256: "a1a61059bfbc5d337891770bffef9ab412b95796d2694b34dcd6c41db82ebb8d",
        },
        CorpusFile {
            repo: &FISHTEST_LTC,
            name: "ltc-2026-10-b.v6.binpack",
            size: 353_548_402,
            sha256: "0742e320abda6d8fb768dccad55d5512eb320449f5ce4bc11bf83f1aadb78f1f",
        },
        CorpusFile {
            repo: &FISHTEST_LTC,
            name: "ltc-2026-10-c.v6.binpack",
            size: 1_098_177_482,
            sha256: "5b94f4922524ba563bee75dfa1b9828d6a14dfd927506437d134af3ad2518279",
        },
        CorpusFile {
            repo: &FISHTEST_LTC,
            name: "ltc-2026-11-a.v6.binpack",
            size: 776_162_110,
            sha256: "24985830a9e306007d1a12485f941ec5055252eb8e430e365365978ec19f0837",
        },
        CorpusFile {
            repo: &FISHTEST_LTC,
            name: "ltc-2026-11-b.v6.binpack",
            size: 581_187_119,
            sha256: "018155868376732cf9ef4658482f8b30990b83de843d0031325138ae35713d8d",
        },
        CorpusFile {
            repo: &FISHTEST_LTC,
            name: "ltc-2026-11-c.v6.binpack",
            size: 456_406_684,
            sha256: "e8d36b888cb9be006bf13cb46ad11d79bb704c2a0a8251023c6c7c9b15c7c1b0",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-05-may-2tb7p.v6.min.relabel-BT6-1024x24x32h-swa-7000000.part_0.binpack",
            size: 7_421_167_100,
            sha256: "dbf10632483151e73b3da27f5be798f2b387e5421c48fdbe79c62d2e13c93151",
        },
    ],
    // Stage 5
    &[
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-05-may-2tb7p.v6.min.relabel-BT6-1024x24x32h-swa-7000000.part_1.binpack",
            size: 7_375_584_783,
            sha256: "ae6b5d6935f447b9dfdf8f4bd79cdd2955eff2752295283d6de01f8d19a3b910",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-04-apr-2tb7p.v6-sk16.min.relabel-BT6-1024x24x32h-swa-7000000.part_0.binpack",
            size: 7_296_050_728,
            sha256: "9701091dd26af8310d377255367281b6a0a73140ce0e98e16c012cab5a8762b1",
        },
        CorpusFile {
            repo: &BT6_GAMES,
            name: "test80-2023-04-apr-2tb7p.v6-sk16.min.relabel-BT6-1024x24x32h-swa-7000000.part_1.binpack",
            size: 7_259_378_365,
            sha256: "a3cca5a9e2255444aaf45f107b3e2fef564dba6e71281d433dd14da967204b59",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.007.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_216_033_482,
            sha256: "9668fc40de2213ca6434fb7a9a9ea94f53f6b33d54a6aabc281dbee1eab86bc0",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.008.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_233_816_196,
            sha256: "f9f271428b3b851756876e188940dd8677b5e73cd8d95b25c42f518d8193ee69",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.009.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_219_857_060,
            sha256: "d6039607ad078b678b501ad840b8fcb1c6854e6119b3e73153d30ee49f6a1133",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.010.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_181_461_704,
            sha256: "e33dad5ce5d0c262fae9c8dae1e6c59f5bfde1a5f3ec06b944b859f31d4833ee",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.011.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_582_804_032,
            sha256: "76fe4dfbee15b38990fb95f5e7776afb127bab38801746ca6e9ebd3e208fb0f0",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.012.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_241_727_516,
            sha256: "1cac7809b4770e1cd049a036ccc7c4c6772bbe9c06a599f2d96f6c30c866a170",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.013.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_200_918_560,
            sha256: "19c3543a80e909afc3d407d849fc412fba56cb9638ffb9410abaf9496d5151ac",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.014.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_195_910_744,
            sha256: "a64945bc89e3e7bd2114725e19bdb68ddf3e9a34c1efa7c3729d2bb83daa2c90",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.015.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 4_203_601_890,
            sha256: "0202db1beb8f664bbdd396e713b300601166f122c3dca9ef77bc12ca834ec250",
        },
        CorpusFile {
            repo: &BT6_SEARCH_TREE,
            name: "sf-searchtree-n200k.016.relabel-BT6-1024x24x32h-swa-7000000.binpack",
            size: 706_410_646,
            sha256: "293d0d9c88f0fe87441afd1b3a48f935d6b9854b161954745ab79ad3102fcfcc",
        },
        CorpusFile {
            repo: &BT4_GAMES,
            name: "test80-2024-03-mar-2tb7p.min-v2.v6.relabel-BT4-tf13tune-histfix.binpack",
            size: 10_555_979_821,
            sha256: "ac371ec6e01f63717b8c3ac20e051fcf9fd972e56f59c83a7381112075dd72ff",
        },
        CorpusFile {
            repo: &BT4_GAMES,
            name: "test80-2024-04-apr-2tb7p.min-v2.v6.relabel-BT4-tf13tune-histfix.binpack",
            size: 14_818_926_227,
            sha256: "6136559f3be6c17d8356dc8c3acb7904742961c9ec58ed9722489efa4f286d87",
        },
        CorpusFile {
            repo: &BT4_GAMES,
            name: "test80-2024-05-may-2tb7p.min-v2.v6.relabel-BT4-tf13tune-histfix.binpack",
            size: 10_646_987_310,
            sha256: "e9fef7e8cc7429cb95649d6e8ea5d04950caaa5f0233c6606196c11b093428ed",
        },
        CorpusFile {
            repo: &BT4_GAMES,
            name: "test80-2024-06-jun-2tb7p.min-v2.v6.relabel-BT4-tf13tune-histfix.binpack",
            size: 9_516_044_713,
            sha256: "bc7f02d0a86fe9be5f8a987237486899392ec48dff32d5a1d5057b0f98aaa44a",
        },
    ],
];

fn files_through(stage: usize) -> impl Iterator<Item = &'static CorpusFile> {
    STAGES.iter().take(stage).flat_map(|files| files.iter())
}

pub fn stage_bytes(stage: usize) -> u64 {
    files_through(stage).map(|file| file.size).sum()
}

/// Number of leading stages whose files are all present.
pub fn completed_stages(dir: &Path) -> usize {
    STAGES
        .iter()
        .take_while(|files| files.iter().all(|file| file.is_ready(dir)))
        .count()
}

/// Files that can be trained on now, in stage order.
pub fn ready_files(dir: &Path) -> Vec<(PathBuf, ScoreSource)> {
    files_through(STAGES.len())
        .filter(|file| file.is_ready(dir))
        .map(|file| (file.path(dir), file.repo.source))
        .collect()
}

fn ensure_space(free: u64, missing: u64) -> Result<(), String> {
    if missing > 0 && free < missing.saturating_add(RESERVED_BYTES) {
        return Err(format!(
            "not enough disk space: {:.0} GB to download plus {:.0} GB kept free, {:.0} GB available",
            missing as f64 / 1e9,
            RESERVED_BYTES as f64 / 1e9,
            free as f64 / 1e9
        ));
    }
    Ok(())
}

/// Downloads every missing file through `stage`. Safe to run again after any
/// interruption; a second copy running at the same time is refused.
pub fn fetch_through(
    dir: &Path,
    stage: usize,
    mut on_progress: impl FnMut(u64, u64),
    mut on_note: impl FnMut(&str),
) -> Result<(), String> {
    if stage == 0 || stage > STAGES.len() {
        return Err(format!("stage must be between 1 and {}", STAGES.len()));
    }
    fs::create_dir_all(dir).map_err(|e| format!("Create {}: {e}", dir.display()))?;
    let lock = File::create(dir.join(".fetch.lock")).map_err(|e| format!("Lock: {e}"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(format!("another download is using {}", dir.display()));
        }
        Err(TryLockError::Error(error)) => return Err(format!("Lock: {error}")),
    }

    let total = stage_bytes(stage);
    let mut done: u64 = files_through(stage)
        .map(|file| file.bytes_present(dir))
        .sum();
    let free = fs4::available_space(dir).map_err(|e| format!("Free space: {e}"))?;
    ensure_space(free, total - done)?;

    for file in files_through(stage).filter(|file| !file.is_ready(dir)) {
        let others = done - file.bytes_present(dir);
        on_note(&format!("fetching {}", file.name));
        download_pinned(
            PinnedFile {
                url: &file.url(),
                size: file.size,
                sha256: file.sha256,
            },
            &file.path(dir),
            Backoff::default(),
            |bytes, _| on_progress(others + bytes, total),
            |reason, pause: Duration| {
                on_note(&format!("{reason}; retrying in {}s", pause.as_secs()));
            },
        )?;
        done = others + file.size;
    }
    Ok(())
}

/// Re-reads every present file and returns those whose checksum is wrong.
pub fn corrupt_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut corrupt = Vec::new();
    for file in files_through(STAGES.len()).filter(|file| file.is_ready(dir)) {
        let path = file.path(dir);
        let actual = sha256_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if actual != file.sha256 {
            corrupt.push(path);
        }
    }
    Ok(corrupt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mujrim-corpus-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A file of this length that takes no space on the drive.
    fn place(file: &CorpusFile, dir: &Path, len: u64) {
        let path = file.path(dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let empty = File::create(&path).unwrap();
        // Windows sets the space aside unless it is told that the file has holes.
        #[cfg(windows)]
        assert!(
            std::process::Command::new("fsutil")
                .args(["sparse", "setflag"])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        empty.set_len(len).unwrap();
    }

    #[test]
    fn stages_start_with_the_sample_and_roughly_double() {
        assert_eq!(STAGES.len(), 5);
        assert_eq!(stage_bytes(1), 15_951_292_803);
        for stage in 2..STAGES.len() {
            let growth = stage_bytes(stage) as f64 / stage_bytes(stage - 1) as f64;
            assert!((1.9..=2.1).contains(&growth), "stage {stage}: x{growth}");
        }
        assert!(stage_bytes(STAGES.len()) < 240_000_000_000);
    }

    #[test]
    fn every_file_is_pinned_and_listed_once() {
        let mut names = std::collections::HashSet::new();
        for file in files_through(STAGES.len()) {
            assert!(names.insert(file.name), "{} is listed twice", file.name);
            assert_eq!(file.sha256.len(), 64);
            assert_eq!(file.repo.revision.len(), 40);
            assert!(file.url().contains(file.repo.revision));
        }
    }

    #[test]
    fn partial_files_are_not_ready_for_training() {
        let dir = workspace("ready");
        let (first, second) = (&STAGES[0][0], &STAGES[0][1]);
        place(first, &dir, first.size);
        place(second, &dir, second.size - 1);
        assert_eq!(
            ready_files(&dir),
            [(first.path(&dir), ScoreSource::LeelaGame)]
        );
        assert_eq!(completed_stages(&dir), 0);
        place(second, &dir, second.size);
        assert_eq!(completed_stages(&dir), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_finished_stage_needs_no_network_and_a_second_fetcher_is_refused() {
        let dir = workspace("lock");
        for file in STAGES[0] {
            place(file, &dir, file.size);
        }
        fetch_through(&dir, 1, |_, _| {}, |_| {}).unwrap();
        let held = File::create(dir.join(".fetch.lock")).unwrap();
        held.lock().unwrap();
        let error = fetch_through(&dir, 1, |_, _| {}, |_| {}).unwrap_err();
        assert!(error.contains("another download"), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_full_drive_is_refused_before_downloading() {
        assert!(ensure_space(RESERVED_BYTES + 10, 10).is_ok());
        assert!(
            ensure_space(0, 0).is_ok(),
            "nothing to download needs no space"
        );
        assert!(
            ensure_space(RESERVED_BYTES, 10)
                .unwrap_err()
                .contains("disk space")
        );
    }
}
