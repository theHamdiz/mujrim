# Mujrim Chess Engine

# Default target
default: build

# Build the optimized engine
build:
    CARGO_BUILD_JOBS=1 cargo build --release -p mujrim

# Fat-LTO [profile.release] for every recipe that writes dist/ artifacts.
dist_cargo_env := "CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_PANIC=abort CARGO_PROFILE_RELEASE_STRIP=true CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_INCREMENTAL=false"

# Build optimized release binaries for all crates with runtime ISA dispatch.
release:
    {{dist_cargo_env}} cargo run --release -p mujrim-tooling -- release native

# Native release plus product copies into dist/<os-arch>/.
# Dist artifacts always use Cargo's fat-LTO [profile.release], never desktop-release.
dist: release

# Fat-LTO product engines into dist/<os-arch>/engines/mujrim/.
dist-engines:
    {{dist_cargo_env}} cargo run --release -p mujrim-tooling -- release engines

# Release build for macOS (aarch64 + x86_64)
release-darwin:
    {{dist_cargo_env}} cargo run --release -p mujrim-tooling -- release darwin

# Release build for Linux (x86_64 + aarch64)
release-linux:
    {{dist_cargo_env}} cargo run --release -p mujrim-tooling -- release linux

# Release build for Windows (x86_64, requires cargo-xwin or cross)
release-win:
    {{dist_cargo_env}} cargo run --release -p mujrim-tooling -- release win

# Release build for ALL platforms
release-full:
    {{dist_cargo_env}} cargo run --release -p mujrim-tooling -- release full

# Run optimized tests with a memory-safe release-derived profile.
test:
    CARGO_BUILD_JOBS=1 RUST_MIN_STACK=16777216 cargo test --profile release-test --workspace

# Run the engine in UCI mode
run:
    cargo run --release -- uci

# Run the engine in interactive play mode
play:
    cargo run --release -- play -d 8

# Analyze a FEN position
analyze fen depth="10":
    cargo run --release -- analyze -f "{{fen}}" -d {{depth}}

# Run perft test
perft depth="6":
    cargo run --release -- perft -d {{depth}}

# Run the ELO benchmark suite — auto-detects all hardware
bench depth="20" threads="" hash="256" time="30":
    @echo "Running Mujrim Benchmark Suite..."
    cargo run --release -p mujrim-benchmarker -- bench -d {{depth}} --hash {{hash}} --time {{time}} {{ if threads != "" { "--threads " + threads } else { "" } }}

# Our engines against those their networks come from. One pair is two games.
adapter-gauntlet pairs="1" nodes="20000" preset="" skip_clock="" skip_nodes="":
    cargo run --release -p mujrim-benchmarker -- gauntlet --pairs {{pairs}} --nodes {{nodes}} --json {{ if preset != "" { "--preset " + preset } else { "" } }} {{ if skip_clock != "" { "--skip-clock" } else { "" } }} {{ if skip_nodes != "" { "--skip-nodes" } else { "" } }}

# Run benchmark and emit machine-readable JSON summary
bench-json depth="20" threads="" hash="256" time="30":
    @echo "Running Mujrim Benchmark Suite (JSON)..."
    cargo run --release -p mujrim-benchmarker -- bench -d {{depth}} --hash {{hash}} --time {{time}} --json --quiet {{ if threads != "" { "--threads " + threads } else { "" } }}

# Fast paired strength match with fixed node budgets and sequential stopping
duel candidate reference nodes="5000" pairs="32" concurrency="1" checkpoint="" elo0="-30" elo1="10" reference_elo="":
    CARGO_BUILD_JOBS=1 RUST_MIN_STACK=16777216 cargo run --release -p mujrim-benchmarker -- duel "{{candidate}}" "{{reference}}" --nodes {{nodes}} --pairs {{pairs}} --concurrency {{concurrency}} --hash 16 --threads 1 --max-engine-memory 384 --max-match-memory 768 --session-pairs 1 --elo0 {{elo0}} --elo1 {{elo1}} --json {{ if checkpoint != "" { "--checkpoint \"" + checkpoint + "\"" } else { "" } }} {{ if reference_elo != "" { "--reference-elo " + reference_elo } else { "" } }}

# Benchmark an external UCI engine binary
bench-uci engine depth="16" hash="128" threads="1" time="30":
    @echo "Benchmarking external engine: {{engine}}"
    cargo run --release -p mujrim-benchmarker -- uci {{engine}} -d {{depth}} --hash {{hash}} -t {{threads}} --time {{time}}

# Benchmark an external XBoard engine binary
bench-xboard engine depth="16" hash="128" threads="1" time="30":
    @echo "Benchmarking external XBoard engine: {{engine}}"
    cargo run --release -p mujrim-benchmarker -- xboard {{engine}} -d {{depth}} --hash {{hash}} -t {{threads}} --time {{time}}

# Show the hardware and the engines found
engine-info:
    cargo run --release -p mujrim-benchmarker -- info

# Run a quick NPS benchmark at depth 16
nps:
    @echo "NPS Benchmark (depth 16, startpos, JSON summary)..."
    @cargo run --release -p mujrim-benchmarker -- bench -d 16 --time 5 --json --quiet

# Build and run the GUI application (Floem default)
ui:
    @echo "Building Mujrim GUI..."
    {{dist_cargo_env}} CARGO_BUILD_JOBS=1 CARGO_TARGET_DIR=target/ui-dist cargo build --release -p mujrim-hub
    @echo "Launching Mujrim Hub..."
    {{dist_cargo_env}} CARGO_TARGET_DIR=target/ui-dist cargo run --release -p mujrim-hub

# Build the app and every engine for this computer into dist
package *args:
    scripts/package.sh {{args}}

# Try the install script with a release made for it
test-install:
    scripts/test-install.sh

# Build the updater
updater:
    cargo build --release -p mujrim-updater

# Say whether there is a newer release
update:
    cargo run --release -p mujrim-updater -- check

# The dedicated engines for every CPU level, optimized for what they do in a benchmark
engines:
    scripts/build-engine-variants.sh

# Clean build artifacts
clean:
    cargo clean

# Keep build folders and the cargo cache below 40 GB
prune:
    scripts/prune-builds.sh

# Format all code
fmt:
    cargo fmt --all

# Prove the packed encodings (cargo install --locked kani-verifier && cargo kani setup)
verify:
    cargo kani -p mujrim-types -p mujrim-study -p mujrim-locker
    cargo kani -p mujrim-hce --lib

# Run clippy lints
lint:
    CARGO_BUILD_JOBS=1 cargo clippy --release --workspace --all-targets -- -D warnings

# Check without building
check:
    CARGO_BUILD_JOBS=1 cargo check --release --workspace --all-targets

# Check what the workspace check does not see: feature sets, tuning builds, other processors
check-products:
    scripts/check-product-features.sh --processors

# Build the documentation; a broken link is an error
check-docs:
    scripts/check-docs.sh

# Build one engine, or everything
build-variant variant="full":
    cargo run --release -p mujrim-tooling -- build-variant {{variant}}

# List what build-variant can build
build-variants:
    cargo run --release -p mujrim-tooling -- build-variant list

# ──────────────────────────────────────────────────────────────
# NNUE Network Downloads
# Download latest networks from top open-source engines.
# All networks are saved to networks/
# and excluded from Git via .gitignore.
# ──────────────────────────────────────────────────────────────

# Directory for all downloaded networks
nets_dir := "networks"

# Download ALL latest NNUE networks from supported engines
nets:
    cargo run --release -p mujrim-tooling -- nnue all --dir "{{nets_dir}}"
    cargo run --release -p mujrim-tooling -- nnue status --dir "{{nets_dir}}"

# Show all downloaded NNUE networks
net-status:
    cargo run --release -p mujrim-tooling -- nnue status --dir "{{nets_dir}}"

# Benchmark one of our engines with a network file of your own
bench-net engine net_path depth="16" hash="128" time="30":
    cargo run --release -p mujrim-benchmarker -- bench --engine {{engine}} --option "EvalFile={{net_path}}" -d {{depth}} --hash {{hash}} --time {{time}}

# ──────────────────────────────────────────────────────────────
# Install Mujrim
# - macOS:   .app bundle in ~/Applications with CLI engine + updater
# - Linux:   ~/.local/bin + .desktop entry
# - Windows: %LOCALAPPDATA%/Mujrim with Start Menu shortcut
# ──────────────────────────────────────────────────────────────
install:
    cargo run --release -p mujrim-tooling -- install

# Uninstall Mujrim from all platforms
uninstall:
    cargo run --release -p mujrim-tooling -- uninstall
