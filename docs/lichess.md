# Play on Lichess

On the page **Lichess** of the app you play with your own account and run bots.

## Sign in

Press "Sign in with Lichess". Your browser opens Lichess, where you allow Mujrim to play for you. Mujrim never sees
your password. What it gets is a key, kept in a file that only you can read. "Sign out" gives it back.

You can add more than one account.

## Play with your own account

Choose the time and press "Find a game". You can also challenge somebody by name, play the computer of
Lichess, or answer a challenge. Games of less than ten minutes
need a name: Lichess finds strangers only for longer ones.

In a game you can offer a draw, ask for a move back, write messages and resign. If the connection
drops, the game goes on when it returns.

**Engines rest while you play.** Lichess forbids help, so engines, opening names with results and
hints of Mujrim stay off until the game is over. Then you can review it like any other.

## Run a bot

A bot is an account that an engine plays with. Lichess has rules for it:

- The account must be new, with no game played yet.
- Once it is a bot it stays one.
- It plays those who challenge it, and can challenge other bots. Nobody meets it by chance.

Sign in with that account, press "Make it a bot", and choose an engine and what it accepts. Every
engine in your list will do, also one of the personalities of Ateed. The bot plays as long as the
app runs. You can watch its games and stop it at any time.

Without a window:

```sh
mujrim-hub agent call app.lichess.run_bot --input '{"name": "my-bot", "engine": "Mujrim Ateed"}'
```

`mujrim-hub agent describe app.lichess.run_bot --pretty` lists all of its choices.

## Other chess servers

The page **Servers** connects to FICS, the Free Internet Chess Server, and to others that speak its
language. Come as a guest, or type your name there.

You can ask for a game, take one from the list of those who wait, and watch the best game that is
being played. Chess960, Crazyhouse, Antichess and Atomic work as well. Tournaments, news and talk go
through commands on the second page. Engines rest here too while you play.

These servers know no encryption, so your password travels in the open. Use one that you have
nowhere else. Mujrim does not keep it.
