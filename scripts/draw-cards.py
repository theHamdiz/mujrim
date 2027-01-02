#!/usr/bin/env python3
"""Draws the pictures that go with a link to the website or to the repository.

Every guide gets a card in docs/site/cards with its title and description from _config.yml. The
front page has docs/site/share.jpg, and GitHub shows assets/branding/social-preview.png, which is
uploaded by hand in the settings of the repository.

Needs Pillow, rsvg-convert, and the app, which draws the board: draw-cards.py <mujrim-hub>
"""

import io
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
SITE = ROOT / "docs" / "site"
GROUND, INK, QUIET, ACCENT = "#171717", "#ffffff", "#b4b4b4", "#fbbf24"
# The Evergreen Game after the queen has taken on d7.
START = "1r2k1r1/pbppnp1p/1bn2P2/7q/Q7/B1PB1N2/P4PPP/R3R1K1 w - - 1 19"
MOVES = ["a1d1", "h5f3", "e1e7", "c6e7", "a4d7"]
PICTURES = {
    "install.md": "review",
    "faq.md": "opponents",
    "lichess.md": "repertoire",
    "courses.md": "courses",
    "engines.md": "event",
    "automation.md": "coach",
    "building.md": "boards",
    "training.md": "analysis",
}


def font(size, weight):
    face = ImageFont.truetype(ROOT / "crates/mujrim-hub/assets/fonts/Onest.ttf", size)
    face.set_variation_by_axes([weight])
    return face


def wrapped(text, face, width):
    lines = [""]
    for word in text.split():
        longer = f"{lines[-1]} {word}".strip()
        if face.getlength(longer) <= width:
            lines[-1] = longer
        else:
            lines.append(word)
    return lines


def rounded(picture, radius):
    mask = Image.new("L", (picture.width * 4, picture.height * 4))
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, mask.width - 1, mask.height - 1), radius * 4, 255)
    picture.putalpha(mask.resize(picture.size, Image.Resampling.LANCZOS))
    return picture


def board(app, size):
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "board.png"
        wanted = {"fen": START, "moves": MOVES, "size": size, "path": str(path)}
        wanted |= {"theme": "Classic", "pieces": "Cburnett"}
        command = [app, "agent", "call", "app.board.picture", "--input", json.dumps(wanted)]
        subprocess.run(command, check=True, stdout=subprocess.DEVNULL)
        picture = Image.open(path).convert("RGBA")
    cell = size / 8
    side = round(cell * 0.56)
    seal = subprocess.run(
        ["rsvg-convert", "-w", str(side), "-h", str(side), SITE / "seals" / "omega.svg"],
        check=True,
        capture_output=True,
    ).stdout
    picture = rounded(picture, 14)
    picture.alpha_composite(
        Image.open(io.BytesIO(seal)).convert("RGBA"),
        (round(4 * cell - side / 2), round(cell - side * 0.6)),
    )
    return picture


def card(size, title, text, title_size, text_width):
    picture = Image.new("RGBA", size, GROUND)
    draw = ImageDraw.Draw(picture)
    logo = Image.open(ROOT / "assets/branding/mujrim-icon.png").convert("RGBA")
    logo = logo.resize((84, 84), Image.Resampling.LANCZOS)
    title_face, text_face, name_face = font(title_size, 700), font(27, 400), font(36, 700)
    lines, words = wrapped(title, title_face, text_width), wrapped(text, text_face, text_width)
    high, low = round(title_size * 1.14), 40
    top = (size[1] - 84 - 34 - high * len(lines) - 26 - low * len(words)) // 2
    picture.alpha_composite(logo, (56, top))
    draw.text((154, top + 42), "Mujrim Hub", INK, name_face, anchor="lm")
    y = top + 84 + 34
    for line in lines:
        draw.text((62, y), line, INK, title_face)
        y += high
    y += 26
    for line in words:
        draw.text((62, y), line, QUIET, text_face)
        y += low
    return picture


def front(app, size):
    title = "A free chess app with its own engines"
    text = "Play, learn, review your games and prepare for the next opponent. No account, no ads."
    picture = card(size, title, text, 68, 500)
    side = size[1] - 96
    picture.alpha_composite(board(app, side // 8 * 8), (size[0] - side - 52, 48))
    return picture.convert("RGB")


def guide(title, text, name):
    size = (1200, 630)
    picture = card(size, title, text, 58, 510)
    shot = Image.open(ROOT / "docs/pictures" / f"{name}-dark.webp").convert("RGBA")
    shot = shot.resize((1056, 660), Image.Resampling.LANCZOS)
    frame = rounded(Image.new("RGBA", (shot.width + 4, shot.height + 4), "#3a3a3a"), 18)
    frame.alpha_composite(rounded(shot, 16), (2, 2))
    picture.alpha_composite(frame.crop((0, 0, 572, 556)), (628, 74))
    ImageDraw.Draw(picture).rectangle((0, 624, 1200, 630), ACCENT)
    return picture.convert("RGB")


def main():
    app = sys.argv[1]
    (SITE / "cards").mkdir(exist_ok=True)
    front(app, (1200, 630)).save(SITE / "share.jpg", quality=90, optimize=True)
    front(app, (1280, 640)).save(ROOT / "assets/branding/social-preview.png", optimize=True)
    settings = (ROOT / "docs/_config.yml").read_text()
    entry = r'path: (\S+\.md) \}\n\s+values: \{.*?heading: "(.*?)", description: "(.*?)"'
    for name, title, text in re.findall(entry, settings):
        path = SITE / "cards" / f"{name.removesuffix('.md')}.jpg"
        guide(title, text, PICTURES[name]).save(path, quality=88, optimize=True)


if __name__ == "__main__":
    main()
