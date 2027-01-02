<!-- One topic for each pull request. CONTRIBUTING.md has the whole guide. -->

## What changes

<!-- What people will notice, and why. Link the issue: Closes #… -->

## How you tried it

<!-- The commands you ran, and on which system. -->

## Checklist

- [ ] It has one topic
- [ ] `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets` are clean
- [ ] `cargo test --workspace` passes, and the change has a test that fails without it
- [ ] No code of another engine was copied, and ideas of others are named
- [ ] The guides in `docs` and `CHANGELOG.md` say what changed, where people will notice it
- [ ] I will answer questions and keep the checks green

## Games

<!-- Only when an engine changed. A check reads this part, and nothing is merged before it passes.
     CONTRIBUTING.md, "Testing an engine", has the commands. Keep what fits and delete the rest. -->

- [ ] It makes the engine stronger
- [ ] It makes the engine simpler
- [ ] It changes nothing in how the engine plays

Two matches against the version before, as `mujrim-benchmarker duel --evidence` prints them:

```json

```

Or the nodes that `bench` counts before and after, for every engine that the change touches:

```text
mujrim-ateed: 0 -> 0
```

Processor, and other work it did during the matches:

## Pictures

<!-- Only when the window changed: in light and in dark. -->
