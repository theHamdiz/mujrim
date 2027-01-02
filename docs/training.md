# Train the network

Ateed learns from positions that Leela Chess Zero has judged. You need a good graphics card, some
hundred gigabytes of disk, and patience. Everything here can be stopped at any time, also by a power
cut, and goes on with the same command.

## 1. The data

```sh
mujrim train corpus            # what is there, and how large the next stage is
mujrim train corpus --next     # fetch it
```

The data comes in stages, and each one about doubles what you have. Every file is checked. Training can
begin on the first stage while the next one arrives.

It is public data by others, who deserve the thanks: the Leela and Stockfish projects, and the people
who prepared it on [Hugging Face](https://huggingface.co/xushawn).

## 2. The training

Build the trainer for your card, with `rocm` for AMD or `cuda` for NVIDIA:

```sh
HIP_PATH=/opt/rocm cargo build --release -p mujrim-distill --features rocm
```

Then start a run:

```sh
target/release/mujrim-distill train runs/first --superbatches 300
```

A superbatch is 100 million positions. An RX 9070 XT takes about three and a half minutes for one.
Every checkpoint is a network that the engine can play with at once.

One chunk in a thousand is held back. Every checkpoint is tested on it, and the result stands as
`unseen` in `progress.jsonl`. If it stops falling while the loss goes on falling, the network is
learning by heart.

A new run can begin with the weights of an old one:

```sh
target/release/mujrim-distill train runs/second --from runs/first/checkpoint-000300 --seed 2
```

## 3. Learn from stronger engines

When training no longer helps much, let the network play engines that are stronger than it:

```sh
mujrim train drill gendata/drills/first --student runs/first/checkpoint-000300 \
    --teacher stockfish --teacher reckless --stranger obsidian
```

In the app this is Develop → Fine-tuning. It goes through these steps:

1. The network plays 20,000 games against the teachers. The first teacher scores every position.
2. Positions the network judged wrongly become lessons. You see in which kinds of positions it loses
   the most points.
3. It learns from them in a short training. Most positions in it still come from the usual data, so
   that nothing is forgotten.
4. An exam: the error has to fall on practice games that nothing was learnt from, and may not rise on
   the training data.
5. A match against the old network, until it is clear whether the new one is stronger.
6. A match against the stranger, an engine that taught nothing. The new network may not do worse there
   than the old one.

A network that fails one of them is thrown away, and the old one stays. The same command goes on after
a stop.

## 4. Is it better?

A smaller error does not mean more wins. Only games tell, and many of them: the margin after a hundred
games is wider than most improvements. Develop → Strength tests in the app plays a checkpoint against
the network you have, and offers it only when the gain is larger than the margin.

Develop is hidden at first. Switch it on in Options → Show and hide.

To play any two engines against each other without the app, and to score a position:

```sh
mujrim-benchmarker duel --help
mujrim-tooling agent call engine.analyze --input '{"depth": 16}'   # or with "fen"
```

## What the network looks like

| | |
|---|---|
| Inputs | 768 pieces on squares for each of 12 king areas, and attacks between pieces and pairs of pawns |
| Sums | 768 for each side |
| Behind them | 16, then 32, then one value |
| Experts | 8, chosen by the number of pieces |

`inputs.rs` and `network.rs` in `crates/mujrim-ateed` define it once, for the engine and the trainer.
The trainer stands on [bullet](https://github.com/jw1912/bullet).
