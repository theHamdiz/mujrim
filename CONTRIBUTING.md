# Helping with Mujrim

Thank you for wanting to. You do not have to write code: a clear report of something that is broken, a
line that a course should have, or a package for your system helps as much.

| You want to | Go to |
|---|---|
| Report something or suggest something | [The forms](https://github.com/theHamdiz/mujrim/issues/new/choose) |
| Ask something | [Discussions](https://github.com/theHamdiz/mujrim/discussions) |
| Report a security hole | [SECURITY.md](SECURITY.md) |
| Build Mujrim | [Building](docs/building.md) |

## Changing the code

1. Talk about large changes in an issue first. It saves work on both sides.
2. Keep to one topic for each pull request.
3. Add a test for what you change.
4. Run the checks. Warnings are errors here, in every crate:

   ```sh
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets
   RUST_MIN_STACK=16777216 cargo test --workspace
   ```

5. Say in [CHANGELOG.md](CHANGELOG.md) what changed, if people will notice it, and keep the guides in
   `docs` right.

### The window

The window thread draws and takes input. Everything else runs beside it. A window in which nothing
moves does no work, and a test holds every screen to that. New pages have to work in light and dark,
and on a screen of 360 by 640.

### The engines

- Each engine has its own search and evaluation. Please do not copy code from other engines, and do not
  share search code between ours.
- Every change of an engine needs games. What counts stands below.
- After a change in how an engine reads commands, run `scripts/fuzz-uci.py <engine>`.

## Testing an engine

Chess engines fool their authors: most ideas that look good lose Elo. So a change in the code of an
engine, or in its network, is looked at only when these matches stand in the pull request. A check reads them.

| | Games, at least | Each move has |
|---|---|---|
| The idea | 4000 | 30,000 nodes or more |
| What it costs | 2000 | 100 ms or more |

Both are against the version before, with the same settings, one thread, and an opening for every
pair of games.

1. Build the version before and the new one into different folders:

   ```sh
   git switch main && cargo build --release -p mujrim-ateed --features embedded-network --target-dir target/before
   git switch -     && cargo build --release -p mujrim-ateed --features embedded-network --target-dir target/after
   ```

2. Play the two matches. `-c` is the number of games at a time: not more than your processor has
   cores. With `--checkpoint` a match that was interrupted goes on.

   ```sh
   before=target/before/release/mujrim-ateed after=target/after/release/mujrim-ateed
   cargo run --release -p mujrim-benchmarker -- duel "$after" "$before" --evidence -c 8 \
     --pairs 2000 --nodes 30000 --checkpoint target/nodes.jsonl
   cargo run --release -p mujrim-benchmarker -- duel "$after" "$before" --evidence -c 8 \
     --pairs 1000 --move-time-ms 100 --checkpoint target/time.jsonl
   ```

3. Put the last line of each into the pull request.

What they have to show:

- **Stronger**: the whole margin of the first match is above 0, and the middle of the second as well.
- **Simpler**: the whole margin of both is above −5 Elo. That takes more games, about 12,000 each.
- **No change in play**, as in cleaning up or making it faster: `bench` counts the same nodes
  before and after, for every engine that is touched. No games are needed.

Play on until the number of games you chose at the start, not until the result looks good. Do not
pick the better of two matches. We may play one more with openings of our own before a merge.

A network needs the same matches, and the run that trained it: its data, its settings and its length.

## After you opened a pull request

The checks run on Linux, macOS and Windows. If one fails, its log says why. Answer questions when you
can, and say so if you need more time.

Everybody here keeps to the [Code of Conduct](CODE_OF_CONDUCT.md).
