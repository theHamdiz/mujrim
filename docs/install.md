# Install Mujrim

> The first release is on its way. Until it is out, the command finds nothing to install.

## Linux, macOS and FreeBSD

```sh
curl -fsSL https://mujrim.cc/install.sh | sh
```

## Windows

Paste this into PowerShell:

```powershell
irm https://mujrim.cc/install.ps1 | iex
```

## Only the engine

For people who have a chess program already, such as Arena, Cute Chess or En Croissant. You get Ateed as
one file with its network inside: no app, no other engines, no menu entry, no questions.

Linux, macOS and FreeBSD:

```sh
curl -fsSL https://mujrim.cc/install.sh | sh -s -- --engine-only
```

Windows:

```powershell
& ([scriptblock]::Create((irm https://mujrim.cc/install.ps1))) -EngineOnly
```

The script says where the file is: `~/.local/bin/mujrim-ateed`, or
`%LOCALAPPDATA%\Programs\Mujrim-Ateed\mujrim-ateed.exe`. Add it to your program as a UCI engine. Add
`--dir FOLDER` (`-Dir FOLDER`) for another place. Run the line again to update it. To remove it, delete
the file, or add `--uninstall` (`-Uninstall`).

The download has a build for each kind of processor, and the script keeps only the one that suits yours.

## What it does

The script finds the release for your computer, compares it with its published checksum and installs
it for you alone. It needs no root and changes nothing outside your home folder. You can read it
first: [for Linux, macOS and FreeBSD](https://github.com/theHamdiz/mujrim/blob/main/install.sh),
[for Windows](https://github.com/theHamdiz/mujrim/blob/main/install.ps1).

| | Where it goes |
|---|---|
| Linux, FreeBSD | `~/.local/lib/mujrim` |
| macOS | `~/Applications/Mujrim` |
| Windows | `%LOCALAPPDATA%\Programs\Mujrim` |

You find Mujrim with its icon in the menu of your desktop and by searching for "chess": in the
launcher on Linux, in Launchpad and Spotlight on a Mac (there as "Mujrim Hub"), and in the Start menu on
Windows.

Outside Windows you also get the commands `mujrim-hub`, `mujrim-ateed`, `mujrim`, `mujrim-tooling` and
`mujrim-updater` in `~/.local/bin`.

A download that stops goes on where it was when you run the line again.

To give the script an option, write it after `-s --`:

```sh
curl -fsSL https://mujrim.cc/install.sh | sh -s -- --dir ~/chess
```

| Option | |
|---|---|
| `--version 1.0.0` | that release and not the newest |
| `--dir FOLDER` | another place: a new folder, or an empty one |
| `--engines all` | download the newest engines of other authors as well |
| `--engines stockfish,reckless` | only these. `none` asks nothing and downloads none |
| `--engine-only` | [the engine Ateed and nothing else](#only-the-engine) |
| `--uninstall` | take Mujrim off again. It asks about your games and settings |
| `--uninstall --all` | delete them as well, without a question |
| `--uninstall --keep` | keep them, without a question |

In PowerShell the options are `-Version`, `-Dir`, `-Engines`, `-EngineOnly`, `-Uninstall`, `-All` and `-Keep`:

```powershell
& ([scriptblock]::Create((irm https://mujrim.cc/install.ps1))) -Dir D:\chess
```

## More engines

Mujrim brings its own engines. At the end the script lists those of other authors that run on your
computer, such as Stockfish, Reckless and PlentyChess. Type numbers or names, `all`, or nothing. Each comes
from the newest release on the page of its authors, in the build that suits your processor best, and
is compared with its published checksum.

Later the same is done by

```sh
mujrim-updater engines
mujrim-updater engines stockfish plentychess
```

or in the app under Options → Downloads. To get the newest versions, name the engines again.

## By hand

Take the file for your system from the [releases](https://github.com/theHamdiz/mujrim/releases),
unpack it anywhere and start `mujrim-hub`, or `Mujrim Hub.app` on a Mac. Everything it needs is in the
folder.

| With the app | File ends with |
|---|---|
| Windows | `x86_64-pc-windows-msvc.zip` |
| Windows on ARM | `aarch64-pc-windows-msvc.zip` |
| macOS | `universal-apple-darwin.tar.gz`, or one for Apple Silicon or Intel alone |
| Linux | `x86_64-unknown-linux-gnu.tar.gz` |
| Linux on ARM | `aarch64-unknown-linux-gnu.tar.gz` |

The app on Linux needs glibc 2.35, which came with Ubuntu 22.04.

| Engines only | File ends with |
|---|---|
| Older Linux, Alpine | `x86_64-unknown-linux-musl.tar.gz`, `aarch64-unknown-linux-musl.tar.gz` |
| Linux, 32-bit Intel and AMD | `i686-unknown-linux-musl.tar.gz` |
| Raspberry Pi 2 and newer, 32-bit | `armv7-unknown-linux-musleabihf.tar.gz` |
| Raspberry Pi 1 and Zero | `arm-unknown-linux-musleabihf.tar.gz` |
| RISC-V, LoongArch, POWER | `riscv64gc-`, `loongarch64-`, `powerpc64le-unknown-linux-musl.tar.gz` |
| FreeBSD | `x86_64-unknown-freebsd.tar.gz`, `aarch64-unknown-freebsd.tar.gz` |
| Windows, 32-bit | `i686-pc-windows-gnu.zip` |

`mujrim-ateed-…` holds Ateed alone, for a chess program you have already. Tell that program where
`mujrim-ateed` is. Its network is inside.

### The first start

The app is not signed with a paid certificate, so the system warns you once.

- **macOS**: open System Settings → Privacy & Security and press "Open Anyway".
- **Windows**: press "More info", then "Run anyway".

## Update

```sh
mujrim-updater update
```

It replaces what came with the release. Networks and engines that you added stay, and so do your
games and settings. On a Mac, tables and networks belong in the folders `syzygy` and `nnue` of
`~/Library/Application Support/Mujrim`, where the app also downloads them to.

## Remove

```sh
mujrim-updater uninstall
```

On Windows press "Uninstall" under Settings → Apps → Installed apps.

It takes away the programs, the menu entry, the icon, the commands and the cache. Then it asks whether
your games, settings and downloads should go too. If you keep them, they are here:

| | Games and downloads | Settings |
|---|---|---|
| Linux, FreeBSD | `~/.local/share/Mujrim` | `~/.config/mujrim` |
| macOS | `~/Library/Application Support/Mujrim` | in the same folder |
| Windows | `%LOCALAPPDATA%\Mujrim` | `%APPDATA%\mujrim` |

## More to download

Options → Downloads in the app has the newest Stockfish, Reckless, PlentyChess and others, straight
from the pages of their authors, and endgame tables. Videos need [ffmpeg](https://ffmpeg.org), and
reading aloud on Linux needs `spd-say`.
