#!/bin/sh
# Installs Mujrim for you alone: no root, no package manager. Run it again for the newest release.
#
#   curl -fsSL https://mujrim.cc/install.sh | sh
#
#   --version 1.2.0   installs that release
#   --dir FOLDER      puts it somewhere else
#   --engines NAMES   downloads the newest engines of other authors as well: all, none, or names such as
#                     stockfish,reckless. Without it you choose from a list.
#   --engine-only     installs the engine Ateed and nothing else: one file in ~/.local/bin, or in the FOLDER
#                     of --dir. No app, no menu entry, no questions.
#   --uninstall       takes it off again, and asks about your games and settings
#   --all             with --uninstall: deletes them as well, without a question
#   --keep            with --uninstall: keeps them, without a question
#
# Linux, macOS, FreeBSD, and Windows with Git Bash.
set -eu

releases=${MUJRIM_RELEASES:-https://github.com/theHamdiz/mujrim/releases}
version=
home=${MUJRIM_DIR:-}
remove=
belongings=
engines=
only=
work=
mark=.mujrim-download

say() { printf '%s\n' "$*"; }
fail() {
    printf 'install: %s\n' "$*" >&2
    exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

# Releases have the app where there is one. The static builds run on everything else.
find_target() {
    system=$(uname -s)
    processor=$(uname -m)
    case "$system" in
        MINGW* | MSYS* | CYGWIN*)
            # Git Bash for Intel runs on ARM as well, and says what it is itself.
            case "${PROCESSOR_ARCHITEW6432:-${PROCESSOR_ARCHITECTURE:-}}${PROCESSOR_IDENTIFIER:-}" in
                *ARM*) processor=aarch64 ;;
            esac
            ;;
        Darwin)
            # A terminal under Rosetta says Intel.
            [ "$(sysctl -n hw.optional.arm64 2>/dev/null || :)" != 1 ] || processor=aarch64
            ;;
    esac
    case "$processor" in
        amd64 | x86_64) processor=x86_64 ;;
        arm64 | aarch64) processor=aarch64 ;;
    esac
    case "$system-$processor" in
        Linux-x86_64 | Linux-aarch64)
            libc=musl
            [ "$(getconf LONG_BIT 2>/dev/null || echo 64)" != 64 ] || ! new_glibc || libc=gnu
            target=$processor-unknown-linux-$libc
            ;;
        Linux-armv7* | Linux-armv8*) target=armv7-unknown-linux-musleabihf ;;
        Linux-armv6*) target=arm-unknown-linux-musleabihf ;;
        Linux-i?86) target=i686-unknown-linux-musl ;;
        Linux-riscv64) target=riscv64gc-unknown-linux-musl ;;
        Linux-loongarch64) target=loongarch64-unknown-linux-musl ;;
        Linux-ppc64le) target=powerpc64le-unknown-linux-musl ;;
        Darwin-x86_64 | Darwin-aarch64) target=$processor-apple-darwin ;;
        FreeBSD-x86_64 | FreeBSD-aarch64) target=$processor-unknown-freebsd ;;
        MINGW*-x86_64 | MSYS*-x86_64 | CYGWIN*-x86_64 | MINGW*-aarch64 | MSYS*-aarch64 | CYGWIN*-aarch64)
            target=$processor-pc-windows-msvc
            ;;
        *) fail "there is no build for $system on $processor. docs/building.md says how to make one." ;;
    esac
}

# The app needs the C library of Ubuntu 22.04 or a newer one.
new_glibc() {
    found=$(getconf GNU_LIBC_VERSION 2>/dev/null) || return 1
    found=${found#glibc }
    major=${found%%.*}
    minor=${found#*.}
    minor=${minor%%[!0-9]*}
    [ "$major" -gt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -ge 35 ]; }
}

find_home() {
    [ -z "$home" ] || return 0
    if [ -n "$only" ]; then
        case "$(uname -s)" in
            MINGW* | MSYS* | CYGWIN*) home=$(cygpath -u "${LOCALAPPDATA:?}")/Programs/Mujrim-Ateed ;;
            *) home=$HOME/.local/bin ;;
        esac
        return
    fi
    case "$(uname -s)" in
        Darwin) home=$HOME/Applications/Mujrim ;;
        MINGW* | MSYS* | CYGWIN*) home=$(cygpath -u "${LOCALAPPDATA:?}")/Programs/Mujrim ;;
        *) home=$HOME/.local/lib/mujrim ;;
    esac
}

# Continues what an earlier run left behind.
download() {
    if has curl; then
        curl -fL --retry 3 --progress-bar -C - -o "$2" "$1"
    elif has wget; then
        wget -c -O "$2" "$1"
    else
        fail "curl or wget is needed"
    fi
}

checksum() {
    if has sha256sum; then
        sha256sum "$1"
    elif has shasum; then
        shasum -a 256 "$1"
    elif has sha256; then
        sha256 -q "$1"
    else
        fail "sha256sum, shasum or sha256 is needed to check the download"
    fi | cut -d ' ' -f 1
}

# The programs of a package: an app of macOS has them inside.
updater_in() {
    for place in "$1/mujrim-updater" "$1/mujrim-updater.exe" \
        "$1/Mujrim Hub.app/Contents/Resources/mujrim-updater"; do
        if [ -f "$place" ]; then
            say "$place"
            return
        fi
    done
    return 1
}

# Files of anything else could have the names of ours, and would be replaced now and deleted later.
# The updater looks again, but by then the release was downloaded.
check_home() {
    if [ ! -d "$home" ] || [ -f "$home/.installed" ]; then return 0; fi
    # A release that was only unpacked there.
    if known=$(updater_in "$home") && [ -d "${known%/*}/nnue" ]; then return 0; fi
    for entry in "$home"/* "$home"/.[!.]*; do
        case "${entry##*/}" in
            # Downloads that an earlier one left behind, and what systems add to every folder.
            engines | nnue | syzygy | .arriving | .DS_Store | desktop.ini) continue ;;
        esac
        [ ! -e "$entry" ] ||
            fail "$home is not a folder of Mujrim and has other files in it, such as ${entry##*/}. Name a new or an empty one with --dir."
    done
}

uninstall() {
    updater=$(updater_in "$home") || fail "Mujrim is not in $home"
    # shellcheck disable=SC2086 # It is one word or none.
    "$updater" uninstall --dir "$home" $belongings
}

# Engines of other authors: those that were named, or those the person chooses. The input may be this
# script, so the terminal itself is asked. Without one nothing is downloaded.
add_engines() {
    updater=$(updater_in "$home")
    if [ -z "$engines" ]; then
        (: </dev/tty >/dev/tty) 2>/dev/null || return 0
        list=$("$updater" engines)
        [ -n "$list" ] || return 0
        {
            printf '\nMujrim brings its own engines. Would you like others as well?\n\n%s\n' "$list"
            printf '\nNumbers or names, "all", or Enter for none: '
        } >/dev/tty
        read -r engines </dev/tty || engines=
    fi
    case "$engines" in
        '' | [Nn]one) return 0 ;;
    esac
    "$updater" engines "$engines" || fail "Mujrim is installed, but not every engine is."
}

# The folder for the download has a mark in it, so that one of somebody else is never touched.
open_work() {
    work=$home.download
    if [ -e "$work" ] && [ ! -f "$work/$mark" ] && [ -n "$(ls -A "$work")" ]; then
        fail "$work is in the way: the download would go there. Rename it, or name another folder with --dir."
    fi
    mkdir -p "$work" || fail "$work cannot be written"
    : >"$work/$mark"
}

# Leaves what has arrived of a release, to continue it.
leave_work() {
    rm -f "$work/$mark"
    rmdir "$work" 2>/dev/null || : >"$work/$mark"
}

# Finds the archive whose name begins with $1, and leaves it unpacked as $package.
fetch() {
    find_target
    if [ -n "$version" ]; then
        from=$releases/download/v${version#v}
    else
        from=$releases/latest/download
    fi
    # Beside the place it goes to, so that the files only have to be moved there.
    open_work

    say "Looking for the release for $target"
    rm -f "$work/sums"
    download "$from/SHA256SUMS.txt" "$work/sums" ||
        { leave_work; fail "no release was found at $releases. Either there is none yet, or the network is down."; }
    line=$(grep -E "^[0-9a-f]{64} [ *]$1-v[^ ]*-$target\.(tar\.gz|zip)\$" "$work/sums") ||
        fail "this release has no build for $target"
    expected=${line%% *}
    file=${line##*[ *]}
    rm -f "$work/sums"

    # Named by its checksum: what is left of another release is never continued.
    archive=$work/$expected
    if [ ! -f "$archive" ] || [ "$(checksum "$archive")" != "$expected" ]; then
        say "Downloading $file"
        download "$from/$file" "$archive" || fail "the download stopped. Run this again to continue it."
    fi
    if [ "$(checksum "$archive")" != "$expected" ]; then
        rm -f "$archive"
        fail "$file does not match its checksum, so nothing was installed. Please try again."
    fi

    rm -rf "$work/unpacked"
    mkdir "$work/unpacked"
    case "$file" in
        *.zip)
            has unzip || fail "unzip is needed"
            unzip -q "$archive" -d "$work/unpacked"
            ;;
        *) tar -xzf "$archive" -C "$work/unpacked" ;;
    esac
    package=$work/unpacked/${file%.tar.gz}
    package=${package%.zip}
}

install() {
    check_home
    fetch mujrim
    updater=$(updater_in "$package") || fail "$file is not a package of Mujrim"
    "$updater" install "$package" --dir "$home"
    rm -rf "$work"
    add_engines
    [ -n "$(find "$home" -maxdepth 4 -name 'mujrim-hub*' | head -n 1)" ] ||
        say "There is no app for this system. The engines work in any chess program that speaks UCI."
}

# The engine for a chess program that is here already. The archive has a build for each kind of
# processor, and only the one that suits this computer stays.
install_engine() {
    exe=
    case "$(uname -s)" in
        MINGW* | MSYS* | CYGWIN*) exe=.exe ;;
    esac
    engine=$home/mujrim-ateed$exe
    # Commands of an installed Mujrim are scripts that say who wrote them.
    if [ -L "$engine" ] || [ -f "$home/.installed" ] ||
        { [ -f "$engine" ] && head -c 200 "$engine" | grep -q 'Written by mujrim-updater'; }; then
        fail "$engine belongs to an installed Mujrim. Name another folder with --dir."
    fi
    if [ -n "$remove" ]; then
        [ -f "$engine" ] || fail "there is no $engine"
        rm -f "$engine"
        say "Removed $engine"
        return
    fi
    fetch mujrim-ateed
    best=$("$package/mujrim-ateed$exe" build | tr -d '\r') || fail "$file does not run on this computer"
    [ -z "$exe" ] || best=$(cygpath -u "$best")
    [ -f "$best" ] || fail "$file does not run on this computer"
    mkdir -p "$home"
    # A rename, so that an engine that is running keeps its file.
    mv -f "$best" "$engine"
    rm -rf "$work"
    say "Mujrim Ateed is installed. Add this file to your chess program as a UCI engine:"
    say "  $engine"
}

while [ $# -gt 0 ]; do
    case "$1" in
        --uninstall) remove=1 ;;
        --engine-only) only=1 ;;
        --all | --keep) belongings=$1 ;;
        --version | --dir | --engines)
            [ $# -ge 2 ] || fail "$1 needs a value"
            case "$1" in
                --dir) home=$2 ;;
                --engines) engines=${2:-none} ;;
                *) version=$2 ;;
            esac
            shift
            ;;
        -h | --help)
            say "Usage: install.sh [--version VERSION] [--dir FOLDER] [--engines all|none|NAMES | --engine-only] [--uninstall [--all | --keep]]"
            exit 0
            ;;
        *) fail "what does $1 mean? Try --help." ;;
    esac
    shift
done
[ -n "${HOME:-}" ] || fail "HOME is not set"
[ -z "$engines" ] || [ -z "$remove" ] || fail "--engines does not go with --uninstall"
[ -z "$only" ] || [ -z "$engines$belongings" ] || fail "--engine-only goes with --version, --dir and --uninstall"
[ -z "$belongings" ] || [ -n "$remove" ] || fail "$belongings goes with --uninstall"
find_home
# Everything was read before this line, so a download of this script that stopped does nothing.
if [ -n "$only" ]; then
    install_engine
elif [ -n "$remove" ]; then
    uninstall
else
    install
fi
