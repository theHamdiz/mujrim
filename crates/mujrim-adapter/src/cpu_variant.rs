//! Hands over to a build tuned for the host CPU.
//!
//! The network code picks its vector instructions at compile time. The portable
//! build runs on any machine of its kind and starts a better one from its own
//! directory when the CPU supports it: `<name>.avx512` or `<name>.avx2` on
//! x86-64, `<name>.dotprod` on ARM.

use std::path::{Path, PathBuf};

/// A build for a part of the machines.
#[derive(Clone, Copy)]
struct Variant {
    name: &'static str,
    /// Whether this CPU runs it.
    runs: bool,
    /// Whether the program that runs now has the same instructions or better ones.
    reached: bool,
}

/// Variants faster than this build, best first.
fn faster(variants: &[Variant]) -> impl Iterator<Item = &'static str> {
    variants
        .iter()
        .take_while(|variant| !variant.reached)
        .filter(|variant| variant.runs)
        .map(|variant| variant.name)
}

// The features of each variant are those that scripts/build-engine-variants.sh enables for it.
#[cfg(target_arch = "x86_64")]
fn variants() -> [Variant; 2] {
    use std::arch::is_x86_feature_detected as has;
    let avx2 = has!("avx2")
        && has!("bmi1")
        && has!("bmi2")
        && has!("fma")
        && has!("lzcnt")
        && has!("movbe");
    let avx512 = avx2
        && has!("avx512f")
        && has!("avx512bw")
        && has!("avx512cd")
        && has!("avx512dq")
        && has!("avx512vl")
        && has!("avx512vbmi")
        && has!("avx512vbmi2")
        && has!("avx512vnni")
        && has!("avx512bitalg")
        && has!("avx512vpopcntdq")
        && has!("gfni");
    [
        Variant {
            name: "avx512",
            runs: avx512,
            reached: cfg!(target_feature = "avx512vbmi2"),
        },
        Variant {
            name: "avx2",
            runs: avx2,
            reached: cfg!(target_feature = "avx2"),
        },
    ]
}

#[cfg(target_arch = "aarch64")]
fn variants() -> [Variant; 1] {
    use std::arch::is_aarch64_feature_detected as has;
    [Variant {
        name: "dotprod",
        runs: has!("dotprod") && has!("lse"),
        reached: cfg!(target_feature = "dotprod"),
    }]
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn variants() -> [Variant; 0] {
    []
}

fn sibling(executable: &Path, variant: &str) -> Option<PathBuf> {
    let name = executable.file_name()?.to_str()?;
    let (stem, exe) = name
        .strip_suffix(".exe")
        .map_or((name, ""), |stem| (stem, ".exe"));
    let stem = stem.strip_suffix(".avx2").unwrap_or(stem);
    Some(executable.with_file_name(format!("{stem}.{variant}{exe}")))
}

/// Replaces this process with the fastest suitable build. Returns when this
/// build is the one to run.
pub fn hand_over(arguments: &[String]) {
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    for variant in faster(&variants()) {
        let Some(path) = sibling(&executable, variant).filter(|path| path.is_file()) else {
            continue;
        };
        let mut command = std::process::Command::new(path);
        command.args(arguments);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Only returns on failure, in which case the next build is tried.
            let _ = command.exec();
        }
        #[cfg(not(unix))]
        if let Ok(status) = command.status() {
            std::process::exit(status.code().unwrap_or(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_are_offered_best_first_and_only_when_supported() {
        let offered = |runs: [bool; 2], reached: [bool; 2]| {
            let of = |at: usize, name| Variant {
                name,
                runs: runs[at],
                reached: reached[at],
            };
            faster(&[of(0, "best"), of(1, "good")]).collect::<Vec<_>>()
        };
        assert_eq!(offered([true, true], [false, false]), ["best", "good"]);
        assert_eq!(offered([false, true], [false, false]), ["good"]);
        assert_eq!(offered([true, true], [false, true]), ["best"]);
        assert!(offered([true, true], [true, true]).is_empty());
        assert!(offered([false, false], [false, false]).is_empty());
    }

    #[test]
    fn siblings_share_the_product_name() {
        let name = |path: &str, variant| sibling(Path::new(path), variant).unwrap();
        assert_eq!(
            name("/e/mujrim-v60", "avx2"),
            Path::new("/e/mujrim-v60.avx2")
        );
        assert_eq!(
            name("/e/mujrim-v60.avx2", "avx512"),
            Path::new("/e/mujrim-v60.avx512")
        );
        assert_eq!(
            name("/e/mujrim-v60.exe", "avx2"),
            Path::new("/e/mujrim-v60.avx2.exe")
        );
    }
}
