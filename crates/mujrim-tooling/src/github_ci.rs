//! Contracts for GitHub workflow efficiency and required CI coverage.

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn workspace_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn read(rel: impl AsRef<Path>) -> String {
        let path = workspace_root().join(rel);
        fs::read_to_string(&path).unwrap_or_else(|err| {
            panic!("failed to read {}: {err}", path.display());
        })
    }

    fn ci() -> String {
        read(".github/workflows/ci.yml")
    }

    fn release() -> String {
        read(".github/workflows/release.yml")
    }

    /// The systems without the app, which CI and releases build alike.
    fn engines() -> String {
        read(".github/workflows/engines.yml")
    }

    fn pins_serial_codegen(src: &str) -> bool {
        src.lines().any(|line| {
            let trimmed = line.trim();
            trimmed == "CARGO_BUILD_JOBS: \"1\""
        })
    }

    #[test]
    fn ci_and_release_do_not_serialize_codegen() {
        assert!(
            !pins_serial_codegen(&ci()),
            "ci.yml must not set CARGO_BUILD_JOBS=1"
        );
        assert!(
            !pins_serial_codegen(&release()),
            "release.yml must not set CARGO_BUILD_JOBS=1"
        );
    }

    #[test]
    fn ci_runs_fmt_once_on_linux_x86_64() {
        let src = ci();
        assert!(src.contains("if: matrix.fmt"));
        assert_eq!(
            src.matches("fmt: true").count(),
            1,
            "formatting should run on exactly one native job"
        );
        assert!(src.contains("cargo fmt --all -- --check"));
    }

    #[test]
    fn ci_clippy_is_dev_profile_deny_warnings() {
        let src = ci();
        assert!(src.contains("cargo clippy --workspace --all-targets -- -D warnings"));
        assert!(
            !src.contains("cargo clippy --release"),
            "clippy --release uses fat LTO and dominates wall time"
        );
    }

    #[test]
    fn ci_tests_match_quality_gate_profile() {
        let src = ci();
        assert!(src.contains("cargo test --workspace"));
        assert!(
            !src.contains("release-test"),
            "CI should not rebuild the workspace under release-test"
        );
        assert!(
            !src.contains("cargo build --release --workspace"),
            "CI check must not fat-LTO the whole workspace"
        );
    }

    #[test]
    fn ci_native_matrix_covers_required_hosts() {
        let src = ci();
        for os in [
            "ubuntu-latest",
            "ubuntu-24.04-arm",
            "macos-latest",
            "windows-latest",
            "windows-11-arm",
        ] {
            assert!(src.contains(os), "missing native runner {os}");
        }
    }

    #[test]
    fn ci_smoke_checks_uci_handshake() {
        let src = ci();
        assert!(src.contains("uciok"));
        assert!(src.contains("id name Mujrim HCE"));
        assert!(src.contains("--backend hce"));
    }

    #[test]
    fn ci_and_releases_build_the_other_systems_alike() {
        for workflow in [ci(), release()] {
            assert!(workflow.contains("uses: ./.github/workflows/engines.yml"));
        }
        let src = engines();
        assert!(src.contains("scripts/package-engines.sh"));
        for target in [
            "x86_64-unknown-linux-musl",
            "i686-unknown-linux-musl",
            "aarch64-unknown-linux-musl",
            "armv7-unknown-linux-musleabihf",
            "arm-unknown-linux-musleabihf",
            "riscv64gc-unknown-linux-musl",
            "loongarch64-unknown-linux-musl",
            "powerpc64le-unknown-linux-musl",
            "x86_64-unknown-freebsd",
            "aarch64-unknown-freebsd",
            "i686-pc-windows-gnu",
        ] {
            assert!(src.contains(&format!("target: {target}")), "{target}");
        }
        // What the build cannot run is tried on a system that can, as far as GitHub has one.
        assert_eq!(src.matches("run: none").count(), 3);
        assert_eq!(src.matches("scripts/check-package.sh").count(), 2);
    }

    #[test]
    fn what_can_run_here_is_optimized_with_a_profile() {
        for workflow in [release(), engines()] {
            assert!(workflow.contains("components: llvm-tools"));
        }
        assert!(!read("scripts/package-engines.sh").contains("PROFILE=0"));
        let script = read("scripts/build-engine-variants.sh");
        for needed in ["-Cprofile-generate=", "-Cprofile-use=", "RUN_WITH"] {
            assert!(script.contains(needed), "{needed}");
        }
    }

    /// The targets that a release has packages for.
    fn released() -> Vec<String> {
        [release(), engines()]
            .iter()
            .flat_map(|workflow| {
                workflow
                    .lines()
                    .filter_map(|line| line.split_once("target: ")?.1.split_once(','))
                    .map(|(target, _)| target.to_owned())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn the_install_script_knows_every_release() {
        let script = read("install.sh");
        let released = released();
        assert_eq!(released.len(), 17);
        for target in &released {
            // A shell on 32-bit Windows is not something to install with.
            if target == "i686-pc-windows-gnu" {
                continue;
            }
            let (processor, system) = target.split_once('-').unwrap();
            let known = match processor {
                "x86_64" | "aarch64" => script.contains(&format!("$processor-{system}")),
                _ => script.contains(&format!("target={target}")),
            };
            // The C library of Linux is chosen while it runs.
            let chosen = system == "unknown-linux-gnu" || system == "unknown-linux-musl";
            assert!(known || chosen, "{target}");
        }
        for line in script.lines().filter(|line| line.contains("target=")) {
            let named = line.split_once("target=").unwrap().1;
            let named = named.split([' ', ';']).next().unwrap();
            let fits = |target: &String| {
                let named = named
                    .replace("$processor", "x86_64")
                    .replace("$libc", "gnu");
                *target == named
            };
            assert!(released.iter().any(fits), "{named} is not released");
        }
        assert!(ci().contains("scripts/test-install.sh"));
    }

    #[test]
    fn the_install_script_for_windows_knows_its_releases() {
        let script = read("install.ps1");
        for target in released().iter().filter(|name| name.contains("windows")) {
            assert!(script.contains(&format!("'{target}'")), "{target}");
        }
        assert!(ci().contains("INSTALL_SHELL: powershell"));
        let site = read("docs/index.html");
        for text in [read("README.md"), read("docs/install.md"), release(), site] {
            assert!(text.contains("https://mujrim.cc/install.sh | sh"));
            assert!(text.contains("https://mujrim.cc/install.ps1 | iex"));
        }
    }

    #[test]
    fn the_notes_of_a_release_name_every_package() {
        let src = release();
        let notes = src.split_once("body: |").unwrap().1;
        for target in released() {
            let short = target.split_once('-').unwrap();
            let named = notes.contains(&target)
                || (notes.contains(&format!("`{}-`", short.0)) && notes.contains(short.1));
            assert!(named, "{target}");
        }
    }

    #[test]
    fn release_artifacts_use_fat_lto_release_profile() {
        let src = release();
        assert!(read("scripts/package.sh").contains("cargo build --release"));
        assert!(src.contains("CARGO_PROFILE_RELEASE_LTO: fat"));
        assert!(
            !src.contains("--profile"),
            "release.yml must not select a weaker Cargo profile for dist artifacts"
        );
        assert!(!src.contains("desktop-release"));
        let justfile = read("justfile");
        assert!(justfile.contains("CARGO_PROFILE_RELEASE_LTO=fat"));
        assert!(justfile.contains("dist: release"));
        assert!(justfile.contains("dist_cargo_env"));
        let manifest = read("Cargo.toml");
        assert!(manifest.contains("lto = \"fat\""));
        assert!(manifest.contains("codegen-units = 1"));
        assert!(manifest.contains("opt-level = 3"));
    }

    #[test]
    fn every_release_is_built_and_tried_by_the_same_scripts() {
        let src = release();
        for target in [
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "x86_64-pc-windows-msvc",
            "aarch64-pc-windows-msvc",
        ] {
            assert!(src.contains(&format!("target: {target}")), "{target}");
        }
        for script in [
            "package.sh",
            "package-engines.sh",
            "package-macos-universal.sh",
        ] {
            assert!(
                src.contains(script) || engines().contains(script),
                "{script} is not used"
            );
            let content = read(Path::new("scripts").join(script));
            assert!(content.contains("check-package.sh"), "{script}");
        }
        let check = read("scripts/check-package.sh");
        assert!(check.contains("bestmove") && check.contains("uciok"));
    }

    #[test]
    fn every_package_carries_the_license_of_fathom() {
        for script in ["package.sh", "package-engines.sh", "package-ateed.sh"] {
            let copied = read(format!("scripts/{script}")).contains("LICENSE-FATHOM");
            assert!(copied, "{script}");
        }
    }

    #[test]
    fn engines_are_tested_with_the_instructions_of_each_processor() {
        assert!(ci().contains("RUSTFLAGS: -Ctarget-cpu=native"));
    }

    #[test]
    fn shared_actions_exist() {
        let root = workspace_root();
        assert!(root.join(".github/actions/fetch-nnue/action.yml").is_file());
        assert!(
            root.join(".github/actions/linux-gui-deps/action.yml")
                .is_file()
        );
        assert!(ci().contains("./.github/actions/fetch-nnue"));
        assert!(ci().contains("./.github/actions/linux-gui-deps"));
        assert!(release().contains("./.github/actions/fetch-nnue"));
        assert!(release().contains("./.github/actions/linux-gui-deps"));
    }

    /// GitHub counts whatever it takes for a programming language.
    #[test]
    fn only_rust_counts_as_a_language() {
        const COUNTED: [&str; 14] = [
            "bat", "c", "cpp", "css", "h", "html", "inc", "js", "lua", "ps1", "py", "sh", "ts",
            "wgsl",
        ];
        let listed = Command::new("git")
            .args(["ls-files"])
            .current_dir(workspace_root())
            .output();
        let Some(listed) = listed.ok().filter(|listed| listed.status.success()) else {
            return;
        };
        let rules = read(".gitattributes");
        for file in String::from_utf8_lossy(&listed.stdout).lines() {
            let ending = Path::new(file)
                .extension()
                .and_then(|ending| ending.to_str());
            let Some(ending) = ending.filter(|ending| COUNTED.contains(ending)) else {
                continue;
            };
            let excluded = rules.lines().any(|rule| {
                rule.contains("linguist-detectable=false")
                    && rule.split_whitespace().next() == Some(&format!("*.{ending}"))
            });
            assert!(excluded, "{file}");
        }
    }
}
