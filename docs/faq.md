# Questions and answers

## What is Mujrim?

Mujrim Hub is a free chess app for Windows, macOS and Linux. You can play, solve puzzles, learn
openings and endings, review your games and prepare for an opponent. Mujrim is the whole project: the
app and the engines that come with it.

## Is it really free?

Yes. There are no ads, no account and nothing to unlock. The source is open, and most of it is under
the MIT license. If you like it, you can [support it](https://ko-fi.com/thehamdiz).

## Does it work without the internet?

Yes. Playing, puzzles, openings, endings, reviews and engines all work offline. Mujrim goes online only
to fetch games and pictures of players from Lichess or Chess.com, to play on Lichess or a chess server, for radio, and for
downloads that you start.

## What happens to my games?

They stay on your computer, in plain files that you can copy or delete. Nothing is sent anywhere.

## Can I get my games from Lichess or Chess.com?

Yes. The app asks for your names at the first start, and you can change them in Options → Accounts.
It fetches your public games from both sites at once, all of them or as many as you choose. Then
engines look for the moves that lost: in your newest losses, in every loss or in every game. Your
newest mistakes come back as puzzles, and the front page tells you what to work on.

Work that was cut off goes on at the next start, and a game is never looked at twice. New games are
looked for as often as you like, or never.

On the page Opponents you get the same for anybody you are going to play.

## Can it play like me, or like my opponent?

Nearly. Open the page Bots and press "Make a bot". Ateed learns from the games of that person how they
choose their moves. The bot plays their openings, makes their kind of mistakes and is about as strong
as they are, in bullet, in blitz and in slower games. You can play it, enter it in an event, or run it on a Lichess bot account.
[More about these bots](engines.md#bots-that-play-like-a-person)

## Why does my board look different today?

It is a holiday, such as New Year, Ramadan, one of the two Eids or Ashura, and the app is dressed up
for it. "Back to my look" on Home ends that until the next holiday. Options → Look → Holidays
switches off some of them or all. Islamic days follow the calendar of Saudi Arabia. If your country begins a
month a day earlier or later, you can say so there.

## What do the names mean?

Mujrim (مجرم) is Arabic for a culprit, somebody guilty of a crime. Ateed (عتيد) means ready and always
present. The Quran uses the word for the watcher who is there for everything a person says (50:18), and
by tradition it is a name of the angels who write down what people do. So the culprit plays, and Ateed
misses none of the moves.

## Can I have the engine without the app?

Yes, as one file for any chess program that speaks UCI. [One line gets it](install.md#only-the-engine)

## Which engines does it have?

Nine come along, and Options → Downloads gets Stockfish, Reckless and others from their authors. Any
other UCI engine can be added. [More about the engines](engines.md)

## How strong is Ateed?

In our own matches it is level with Obsidian 16, a little behind PlentyChess 8 and Reckless, and about
70 Elo behind Stockfish 19. It is still in training. [All results](engines.md)

## Can I use the engines in another chess program?

Yes. They speak UCI, so they work in any program that takes engines. You can also download Ateed alone.

## What do Alpha, Sigma and Omega mean?

They are the signs for great moves. Alpha is the only good move, also in defence or in a trade. Sigma
is brilliant: a sacrifice that works, a hard defence, or a trade at the right moment. Omega is the
rarest: the only way to win, by a sacrifice or by a move that brings zugzwang.

## Does it run on my computer?

The app needs Windows, a Mac with Apple Silicon or Intel, or Linux with glibc 2.35. The engines alone
also run on FreeBSD, on the Raspberry Pi and on older processors. [The full list](install.md)

## Why does my system warn me at the first start?

Because the app is not signed with a paid certificate. [What to press](install.md#the-first-start)

## Can I use it with a script?

Yes. Whatever the app can do is also a command that takes JSON and answers with JSON.
[Automation](automation.md)
