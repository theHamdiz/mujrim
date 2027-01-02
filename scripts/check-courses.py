#!/usr/bin/env python3
"""Let an engine look for mistakes in the opening courses.

Usage: cargo run -q -p mujrim-study --example course_lines | scripts/check-courses.py <engine> [nodes]

Prints every move of the learning side that is clearly worse than the engine's choice, and every
line that ends badly for that side. Gambits are expected to show up here.
"""
import re
import subprocess
import sys

LOSS, BAD = 60, -60


def main():
    nodes = int(sys.argv[2]) if len(sys.argv) > 2 else 400_000
    engine = subprocess.Popen([sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def send(text):
        engine.stdin.write(text + "\n")
        engine.stdin.flush()

    known = {}

    def judge(moves):
        """The score for the side to move in centipawns, and the best move."""
        key = " ".join(moves)
        if key not in known:
            send(f"position startpos moves {key}" if key else "position startpos")
            send(f"go nodes {nodes}")
            score = 0
            for row in engine.stdout:
                if found := re.search(r"score (cp|mate) (-?\d+)", row):
                    kind, value = found[1], int(found[2])
                    score = value if kind == "cp" else (10_000 if value > 0 else -10_000)
                if row.startswith("bestmove"):
                    known[key] = score, row.split()[1]
                    break
        return known[key]

    send("uci")
    send("setoption name Hash value 256")
    for row in sys.stdin:
        course, side, name, moves = row.strip().split("|")
        moves = moves.split()
        for ply in range(side == "black", len(moves), 2):
            before, best = judge(moves[:ply])
            after = -judge(moves[: ply + 1])[0]
            if before - after > LOSS and best != moves[ply]:
                print(f"{course}: {name}: move {ply // 2 + 1} {moves[ply]} loses {before - after}"
                      f" ({before} -> {after}), better {best}", flush=True)
        end = judge(moves)[0]
        ours = (len(moves) % 2 == 0) == (side == "white")
        if (end if ours else -end) < BAD:
            print(f"{course}: {name}: ends at {end if ours else -end}", flush=True)
    send("quit")


if __name__ == "__main__":
    main()
