#!/usr/bin/env python3
"""Plays Ateed's personalities against plain Ateed and counts what sets them apart.

    scripts/style-match.py <engine> <openings.epd> [games per personality] [nodes a move] [first opening]
"""
import collections, concurrent.futures, math, subprocess, sys

ENGINE, BOOK = sys.argv[1:3]
GAMES, NODES, FIRST = (int(a) for a in (sys.argv[3:] + ["60", "20000", "1"][len(sys.argv) - 3:])[:3])
NAMES = ["Ateed", "Jinn", "Almas", "Shaheen", "Salam", "Hala", "Sabik"]
OPENINGS = [line.strip() for line in open(BOOK)]
WORTH = dict(p=1, n=3, b=3, r=5, q=9, k=0)


class Engine:
    def __init__(self, name):
        self.process = subprocess.Popen([ENGINE], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.send(f"setoption name Personality value {name}\nucinewgame")

    def send(self, text):
        self.process.stdin.write(text + "\n")
        self.process.stdin.flush()

    def move(self, fen, moves):
        self.send(f"position fen {fen}" + (" moves " + " ".join(moves) if moves else "") + f"\ngo nodes {NODES}")
        score, notes = 0, []
        for line in self.process.stdout:
            words = line.split()
            if words[0] == "bestmove":
                return words[1], score, notes
            if "score" in words:
                kind, value = words[words.index("score") + 1:][:2]
                score = int(value) if kind == "cp" else math.copysign(30_000, int(value))
            elif words[:2] == ["info", "string"]:
                notes.append(line)
        raise RuntimeError("the engine stopped")


class Board:
    def __init__(self, fen):
        ranks, side, *_ = fen.split()
        self.squares, self.white = {}, side == "w"
        for rank, row in enumerate(ranks.split("/")):
            file = 0
            for letter in row:
                if letter.isdigit():
                    file += int(letter)
                else:
                    self.squares["abcdefgh"[file] + str(8 - rank)] = letter
                    file += 1

    def balance(self, white):
        total = sum(WORTH[p.lower()] * (1 if p.isupper() else -1) for p in self.squares.values())
        return total if white else -total

    def play(self, mv):
        start, end = mv[:2], mv[2:4]
        piece = self.squares.pop(start)
        taken = self.squares.get(end)
        if piece in "Pp" and start[0] != end[0] and not taken:
            taken = self.squares.pop(end[0] + start[1])
        if piece in "Kk" and abs(ord(start[0]) - ord(end[0])) > 1:
            rook, to = ("h", "f") if end[0] == "g" else ("a", "d")
            self.squares[to + start[1]] = self.squares.pop(rook + start[1])
        if mv[4:]:
            piece = mv[4].upper() if self.white else mv[4]
        self.squares[end] = piece
        self.white = not self.white
        return piece, taken

    def key(self):
        return self.white, tuple(sorted(self.squares.items()))


def game(name, number):
    fen = OPENINGS[(FIRST + number // 2) % len(OPENINGS)]
    board, moves, count = Board(fen), [], collections.Counter()
    seat = board.white if number % 2 == 0 else not board.white
    players = {seat: Engine(name), not seat: Engine("Ateed")}
    seen, quiet, result, invested = collections.Counter([board.key()]), 0, 0.5, 0
    while len(moves) < 300:
        side = board.white
        mv, score, notes = players[side].move(fen, moves)
        if mv == "0000":
            result = 0.5 if abs(last) < 20_000 else float(side != seat)
            break
        last = score
        moves.append(mv)
        piece, taken = board.play(mv)
        if side == seat:
            count["moves"] += 1
            count["captures"] += taken is not None
            count["notes"] += any("Ateed" not in note for note in notes)
            count["distance"] += abs(int(mv[1]) - int(mv[3])) + abs(ord(mv[0]) - ord(mv[2]))
            count["premoves"] += any("had settled" in note for note in notes)
            # Down in material for a while without being worse is a sacrifice.
            down = board.balance(seat) <= -2 and -80 <= score < 20_000
            invested = invested + 1 if down else 0
            count["sacrifices"] += invested == 3
        quiet = 0 if taken or piece in "Pp" else quiet + 1
        seen[board.key()] += 1
        if quiet >= 100 or seen[board.key()] == 3 or len(board.squares) == 2:
            break
    for player in players.values():
        player.process.kill()
        player.process.wait()
    count["result"], count["draws"] = result, result == 0.5
    return count


for name in NAMES:
    with concurrent.futures.ThreadPoolExecutor(10) as pool:
        total = sum(pool.map(lambda n: game(name, n), range(GAMES)), collections.Counter())
    share = min(max(total["result"] / GAMES, 0.001), 0.999)
    moves = total["moves"]
    print(
        f"{name:8} {-400 * math.log10(1 / share - 1):+5.0f} Elo  draws {100 * total['draws'] / GAMES:3.0f}%  "
        f"sacrifices {total['sacrifices'] / GAMES:.2f} a game  captures {100 * total['captures'] / moves:4.1f}%  "
        f"own choice {100 * total['notes'] / moves:4.1f}%  step {total['distance'] / moves:.2f}  "
        f"length {moves / GAMES:.0f}  premoves {100 * total['premoves'] / moves:.0f}%",
        flush=True,
    )
