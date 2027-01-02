# Automation

Whatever the app can do is also a command that takes JSON and answers with JSON. Scripts can review a
hundred games overnight, run a tournament, or draw a board for a web page. No window opens for it.

```sh
mujrim-tooling agent list
mujrim-tooling agent describe app.review.run --pretty
mujrim-tooling agent call app.position.explain --input '{"moves": ["e4", "e5", "Nf3"]}' --pretty
```

The last one says:

```text
Nf3 attacks the pawn on e5 and brings out the knight.
White threatens Nxe5, which wins the pawn on e5.
```

There are more than a hundred tools. `list` names them all, and `describe` tells what one of them takes.

| | |
|---|---|
| `app.position`, `app.analysis` | look at a position, explain it, let engines think about it |
| `app.play` | let an engine move, or two of them play a game |
| `app.review` | review a game and read the verdicts |
| `app.library` | find, import and export games |
| `app.puzzles`, `app.training`, `app.endings` | puzzles by theme, what is due today, endings |
| `app.openings`, `app.repertoire` | courses, gambits and every other opening, the explorer, your own lines |
| `app.players`, `app.lists` | fetch the games of a player and find their weak spots |
| `app.lichess` | sign in, run a bot |
| `app.servers` | see who looks for a game on a chess server such as FICS |
| `app.studies` | write studies with chapters, comments and signs |
| `app.courses` | write courses and give each to one student or to everyone |
| `app.tournaments` | run events between engines and continue them |
| `app.board`, `app.games.share` | a picture of a board, a GIF or video of a game |
| `app.settings`, `app.look`, `app.accounts` | everything in the options |
| `app.holidays` | the holidays that the app dresses up for |
| `app.engines`, `app.downloads` | the engines on this computer and those you can get |
| `engine`, `updater` | search and count moves directly, and look after networks |

## Good to know

- Long work prints one JSON object for each step to the standard error. You can stop it and call it
  again, and it goes on from there.
- Whatever deletes, replaces or downloads something only says what it would do, until you add
  `"confirm": true`.
- An open window does not see what a command changed until it reads the files again. It also writes its
  own settings over yours, so close it before you change them.
