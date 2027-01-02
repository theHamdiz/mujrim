# Build Mujrim

You need the newest stable [Rust](https://rustup.rs) and git.

```sh
git clone https://github.com/theHamdiz/mujrim.git
cd mujrim
scripts/fetch-networks.sh
cargo run --release -p mujrim-hub
```

`fetch-networks.sh` downloads the networks of the other engines, about 300 MB, and checks them. Ours
is in the repository.

On Debian and Ubuntu the app needs these packages first:

```sh
sudo apt-get install pkg-config clang libegl1-mesa-dev libgl1-mesa-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev libxi-dev libxcursor-dev libxrandr-dev libasound2-dev libudev-dev libgbm-dev libgtk-3-dev libvulkan-dev
```

## Everything together

```sh
scripts/package.sh
```

builds the app and every engine for each level of your processor, optimizes them with a recording of
their own work, and puts it all into `dist/<system>-<processor>`. It works on Linux, macOS and, in Git
Bash, on Windows. At the end every engine has to find a move.

One engine alone:

```sh
RUSTFLAGS="-C target-cpu=native" cargo build --release -p mujrim-ateed
```

## For another processor

The engines build for any processor that Rust knows. On Linux, with
[Zig](https://ziglang.org), `cargo install cargo-zigbuild` and `qemu-user-static`:

```sh
rustup target add riscv64gc-unknown-linux-musl
TARGET=riscv64gc-unknown-linux-musl RUN_WITH=qemu-riscv64-static scripts/package-engines.sh mujrim-riscv
```

[engines.yml](https://github.com/theHamdiz/mujrim/blob/main/.github/workflows/engines.yml) has the list that releases are built for.

## Tests

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
RUST_MIN_STACK=16777216 cargo test --workspace
```

Warnings are errors everywhere. `just` lists more: `just check-products` checks the builds that
releases use, `just verify` proves the encodings of moves and positions with Kani, and
`scripts/test-install.sh` tries the install script with a release made for it.

## Where things are

| | |
|---|---|
| `crates/mujrim-hub` | the app. `app_core` works without a window, `floem_ui` draws |
| `crates/mujrim-lichess` | a client for Lichess: signing in, games of people, and bots |
| `crates/mujrim-ics` | a client for chess servers such as FICS |
| `crates/mujrim-study` | what the app knows about chess: puzzles, openings, explanations, signs |
| `crates/mujrim-ateed` and its neighbours | one engine in each |
| `crates/mujrim-adapter`, `crates/mujrim-position` | what the engines share: UCI, memory, the rules |
| `crates/mujrim-variants` | the rules of the variants |
| `crates/mujrim-distill` | trains the network of Ateed |
| `crates/mujrim-tooling`, `crates/mujrim-updater` | the command line, updates and downloads |
| `vendor` | Floem with a few fixes of ours, and an AAC decoder with one |
