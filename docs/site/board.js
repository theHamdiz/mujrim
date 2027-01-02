// The board on the front page: the end of Anderssen's Evergreen Game, with the verdicts and the
// words that Mujrim's own review gives.
const START = "1r2k1r1/pbppnp1p/1bn2P2/7q/Q7/B1PB1N2/P4PPP/3RR1K1";
const MOVES = [
  ["h5f3", "blunder", "Clown (blunder)", "Qxf3 threatens mate and takes the knight for nothing. Qh3 was better."],
  ["e1e7", "alpha", "Alpha", "Rxe7+ gives the rook for the knight. The only good move."],
  ["c6e7", "blunder", "Clown (blunder)", "Nxe7 takes back on e7. This allows mate in 4."],
  ["a4d7", "omega", "Omega", "Qxd7+ gives the queen for a pawn. A sacrifice that wins, and nothing else does."],
  ["e8d7", "best", "GOAT (best move)", "Kxd7 takes back on d7. Nothing was better."],
  ["d3f5", "alpha", "Alpha", "Bf5+ gives check with two pieces at once. The only good move."],
  ["d7e8", "best", "GOAT (best move)", "Ke8 steps out of check and threatens mate."],
  ["f5d7", "alpha", "Alpha", "Bd7+ gives check. The only good move."],
  ["e8f8", "best", "GOAT (best move)", "Kf8 steps out of check. White mates on the next move."],
  ["a3e7", "alpha", "Alpha", "Bxe7# is checkmate."],
];
const SHOWN_FIRST = 4; // the sacrifice of the queen

const board = document.querySelector(".board");
const verdict = document.querySelector("#verdict");
const words = document.querySelector("#words");
const play = document.querySelector("#play");
const here = new URL(".", document.currentScript.src);

// Every position, as the square of each piece. A piece that was taken has none.
const pieces = [];
START.split("/").forEach((row, down) => {
  let file = 0;
  for (const sign of row) {
    if (sign >= "1" && sign <= "8") { file += Number(sign); continue; }
    const colour = sign === sign.toUpperCase() ? "w" : "b";
    pieces.push({ name: colour + sign.toUpperCase(), square: "abcdefgh"[file] + (8 - down) });
    file += 1;
  }
});
const positions = [pieces.map((piece) => piece.square)];
for (const [move] of MOVES) {
  const [from, to] = [move.slice(0, 2), move.slice(2)];
  const next = positions.at(-1).map((square) => (square === to ? null : square === from ? to : square));
  positions.push(next);
}

const add = (kind, picture) => {
  const element = document.createElement(picture ? "img" : "div");
  element.className = kind;
  if (picture) { element.src = new URL(picture, here); element.alt = ""; }
  board.append(element);
  return element;
};
const put = (element, square) => {
  element.style.transform = `translate(${"abcdefgh".indexOf(square[0]) * 100}%, ${(8 - square[1]) * 100}%)`;
};

const from = add("from");
const to = add("to");
for (const piece of pieces) piece.element = add("piece", `pieces/${piece.name}.svg`);
const sign = add("sign", "seals/omega.svg");

let at = SHOWN_FIRST;
let clock = null;

function show(ply) {
  at = ply;
  positions[at].forEach((square, index) => {
    const { element } = pieces[index];
    element.classList.toggle("gone", !square);
    if (square) put(element, square);
  });
  const move = MOVES[at - 1];
  for (const element of [from, to, sign]) element.hidden = !move;
  if (!move) {
    verdict.textContent = "Berlin, 1852";
    words.textContent = "Anderssen is White and has the move. Dufresne has just put a rook on g8.";
    return;
  }
  put(from, move[0].slice(0, 2));
  put(to, move[0].slice(2));
  const [file, rank] = ["abcdefgh".indexOf(move[0][2]), 8 - move[0][3]];
  sign.src = new URL(`seals/${move[1]}.svg`, here);
  sign.style.left = `${Math.min(file * 12.5 + 8.2, 92.2)}%`;
  sign.style.top = `${Math.max(rank * 12.5 - 2.6, .4)}%`;
  sign.classList.remove("fresh");
  void sign.offsetWidth;
  sign.classList.add("fresh");
  verdict.textContent = move[2];
  words.textContent = move[3];
}

function stop() {
  clearInterval(clock);
  clock = null;
  play.classList.remove("running");
  play.setAttribute("aria-label", "Play the game");
}
function run() {
  if (at === MOVES.length) show(0);
  clock = setInterval(() => {
    show(at + 1);
    if (at === MOVES.length) stop();
  }, 2200);
  play.classList.add("running");
  play.setAttribute("aria-label", "Pause the game");
}

play.addEventListener("click", () => (clock ? stop() : run()));
document.querySelector("#back").addEventListener("click", () => { stop(); show(Math.max(at - 1, 0)); });
document.querySelector("#next").addEventListener("click", () => { stop(); show(Math.min(at + 1, MOVES.length)); });
document.addEventListener("visibilitychange", () => { if (document.hidden && clock) stop(); });

show(at);
if (!matchMedia("(prefers-reduced-motion: reduce)").matches) run();

const onWindows = navigator.userAgent.includes("Windows");
for (const key of document.querySelectorAll("[data-copy]")) {
  if (onWindows && key.dataset.windows) key.dataset.copy = key.dataset.windows;
  key.addEventListener("click", async () => {
    const name = key.textContent;
    try {
      await navigator.clipboard.writeText(key.dataset.copy);
      key.textContent = "Copied";
    } catch {
      key.textContent = "Select and copy it";
    }
    setTimeout(() => { key.textContent = name; }, 1600);
  });
}
