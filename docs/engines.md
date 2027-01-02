# The engines

Mujrim brings a family of chess engines. All of them speak UCI, so they work in any chess program.

| Program | Plays with | Search and evaluation |
|---|---|---|
| `mujrim-ateed` | Ateed, our own network | our own |
| `mujrim-sf` | the network of Stockfish 19 | our own |
| `mujrim-v60` | v60, the newest network of Reckless | our own |
| `mujrim-viri` | the network of Viridithas | our own |
| `mujrim-obs` | the network of Obsidian | our own |
| `mujrim-plenty` | the network of PlentyChess | our own |
| `mujrim-ak` | the network of Akimbo | our own |
| `mujrim-hce` | no network, but rules written by hand | our own |

A network is only half an engine. The search has to trust it in the right places, and the sums behind
it have to be fast. So each engine is a crate of its own, written for one network. They share the
rules of chess and the code that talks to the chess program, and nothing else.

Each of them can use [Syzygy tables](https://syzygy-tables.info). Name their folder in the option
`SyzygyPath`, and it plays endings with few pieces without a mistake.

`mujrim` is the program for the command line. It starts the engine that you name with `--backend`, or
`mujrim-v60` when you name none. It also analyzes positions, counts moves and works on training data.

## Ateed

Ateed (عتيد) is ours from the network to the search.

- It sees every piece on its square, seen from twelve areas the king may stand in.
- It also sees which piece attacks which, and how pawns stand to each other.
- Eight small experts share these sums. The number of pieces on the board decides which one speaks.
- The file has 62 MB. It is mapped into memory, so many engines at a time share one copy.

It learns from positions that Leela Chess Zero has judged. [How it is trained](training.md)

### Personalities

The UCI option `Personality` changes how Ateed plays. It looks for the best move as always, then takes
the one it likes best among those that cost little.

| | |
|---|---|
| **Jinn** | sets traps |
| **Almas** | offers pieces when it is sound |
| **Shaheen** | hunts the king and takes risks for it |
| **Salam** | wants a draw |
| **Hala** | prefers quiet moves |
| **Sabik** | answers early |

### Bots that play like a person

Ateed can learn from the games of one person how they choose their moves: what they know, what they
like, and what they miss. The result is a small file that plays like any other engine. It gets the
picture of the account, which you can change on the page Bots.

People play differently when they are short of time. A bot therefore learns bullet, blitz and slower
games each on their own, and plays at the speed of the clock it is given.

We tried it with players from an old Lichess archive. Each bot had to guess moves from games it had not
seen.

| Rating of the person | Games | The bot guesses | The best move is right |
|---|---|---|---|
| 1273 | 696 | 30 % | 21 % |
| 1605 | 695 | 45 % | 31 % |
| 2098 | 637 | 50 % | 37 % |

In an event of 120 games the three bots finished in the order of these ratings.

Two hundred games are a good start. Make one in the app on the page Bots, or without it:

```bash
mujrim-ateed learn games.txt Somebody.likeness Somebody
mujrim-ateed --option Likeness=Somebody.likeness
```

`games.txt` has one game on each line, the oldest first, with the colour of the person in front:
`white e2e4 e7e5 g1f3`. A word for the speed may follow the
colour: `bullet`, `blitz`, `rapid` or `classical`.

### Variants

Ateed also plays Chess960, Crazyhouse, King of the Hill, Three-check, Antichess, Atomic, Horde and
Racing Kings. In the variants it judges positions by rules written by hand, not with the network, and
nobody has measured how strong it is there.

## How strong is it?

These are our own matches. One thread for each engine, 5 to 10 seconds a side with a little added for
every move, and openings that neither side had seen before. The margin is for 95 %.

| Ateed against | Elo | Games |
|---|---|---|
| Stockfish 19 | −71 ± 12 | 600 |
| Reckless | −38 ± 10 | 1000 |
| PlentyChess 8 | −20 ± 12 | 800 |
| Obsidian 16 | +8 ± 11 | 800 |
| Akimbo | +273 ± 37 | 300 |

The opponents are the official programs. Short games are not long ones, and a match at home is not a
rating list, so take this as a picture of where Ateed stands and not as a rating. It is behind
Stockfish and still learning.

`mujrim-hce`, which has no network, played 1000 games each against two engines that do have one and
whose ratings are known, with 8 seconds a side and 0.08 seconds for every move.

| The rules written by hand against | Elo | Their rating at CCRL Blitz |
|---|---|---|
| Akimbo 1.0.0 | −94 ± 17 | 3569 |
| Velvet 8.1.1 | −140 ± 16 | 3649 |

That puts it at about 3490 on that list. It is an estimate: the games of
[CCRL](https://computerchess.org.uk/ccrl/404/) are longer, and nobody there has tested it.

## Speed

Every engine has three builds for x86-64: one for any processor, one for AVX2 and one for AVX-512. On
ARM it uses NEON, and dot products where the chip has them. Start the plain program: it finds the best
build for your computer and runs that one.

The tests compare every vector routine with the plain code it replaces, and the values that a search
uses with an evaluation made from nothing. An engine that computes faster but different does not pass.

Measure yours with:

```sh
mujrim-ateed bench
```

## Use one in another program

Add the program as a UCI engine. Ateed has its network inside it, and the others find theirs in the
folder `nnue` beside them. Set
`MUJRIM_NNUE` if yours is somewhere else.
