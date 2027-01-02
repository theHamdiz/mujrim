//! A tree of moves as a book prints it: the moves of a line one after the other, what is said to
//! them in between, and variations where they leave the line.

use crate::move_tree::{MoveNode, MoveTree};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// A move with its number and sign, and its place in the tree.
    Move { path: Vec<usize>, text: String },
    /// What is said to the move before.
    Words(String),
    /// A variation in place of the move before.
    Side(Vec<Part>),
}

pub fn parts(tree: &MoveTree) -> Vec<Part> {
    let mut out = Vec::new();
    read(
        &tree.children,
        Vec::new(),
        before(&tree.start_fen),
        &mut out,
    );
    out
}

/// How many half-moves came before a position, by what its FEN says.
pub fn before(fen: &str) -> usize {
    let mut fields = fen.split_whitespace().skip(1);
    let black_begins = fields.next() == Some("b");
    let number: usize = fields
        .nth(3)
        .and_then(|number| number.parse().ok())
        .unwrap_or(1);
    (number.clamp(1, 9_999) - 1) * 2 + usize::from(black_begins)
}

/// Writes the first of `nodes` with what follows it, and the others as variations.
fn read(nodes: &[MoveNode], path: Vec<usize>, ply: usize, out: &mut Vec<Part>) {
    let (mut nodes, mut path, mut ply) = (nodes, path, ply);
    let mut numbered = true;
    while let Some((first, others)) = nodes.split_first() {
        path.push(0);
        write(first, &path, ply, numbered, out);
        for (index, other) in others.iter().enumerate() {
            let mut side = Vec::new();
            let mut beside = path.clone();
            if let Some(last) = beside.last_mut() {
                *last = index + 1;
            }
            write(other, &beside, ply, true, &mut side);
            let broken = !other.comment.trim().is_empty();
            follow(other, beside, ply + 1, broken, &mut side);
            out.push(Part::Side(side));
        }
        numbered = !others.is_empty() || !first.comment.trim().is_empty();
        nodes = &first.children;
        ply += 1;
    }
}

/// What comes after a move that begins a variation.
fn follow(node: &MoveNode, path: Vec<usize>, ply: usize, numbered: bool, out: &mut Vec<Part>) {
    let at = out.len();
    read(&node.children, path, ply, out);
    // Right after its first move the number of Black would only repeat that of White.
    if !numbered
        && !ply.is_multiple_of(2)
        && let Some(Part::Move { text, .. }) = out.get_mut(at)
        && let Some((_, bare)) = text.split_once("… ")
    {
        *text = bare.to_owned();
    }
}

fn write(node: &MoveNode, path: &[usize], ply: usize, numbered: bool, out: &mut Vec<Part>) {
    let number = match (ply.is_multiple_of(2), numbered) {
        (true, _) => format!("{}. ", ply / 2 + 1),
        (false, true) => format!("{}… ", ply / 2 + 1),
        (false, false) => String::new(),
    };
    out.push(Part::Move {
        path: path.to_vec(),
        text: format!("{number}{}{}", node.san, node.glyphs),
    });
    let words = node.comment.trim();
    if !words.is_empty() {
        out.push(Part::Words(words.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opening::START_FEN;

    fn print(parts: &[Part]) -> String {
        let shown = parts.iter().map(|part| match part {
            Part::Move { text, .. } => text.clone(),
            Part::Words(words) => format!("{{{words}}}"),
            Part::Side(side) => format!("({})", print(side)),
        });
        shown.collect::<Vec<_>>().join(" ")
    }

    fn of(fen: &str, pgn: &str) -> Vec<Part> {
        parts(&MoveTree::from_pgn(fen, pgn).expect("moves"))
    }

    #[test]
    fn a_line_reads_like_a_book() {
        let line = "1. e4 {Space.} e5 (1... c5 2. Nf3 d6) 2. Nf3! Nc6 (2... Nf6 {Sharp.} 3. Nxe5)";
        let shown = of(START_FEN, line);
        assert_eq!(
            print(&shown),
            "1. e4 {Space.} 1… e5 (1… c5 2. Nf3 d6) 2. Nf3! Nc6 (2… Nf6 {Sharp.} 3. Nxe5)"
        );
        let Some(Part::Side(side)) = shown.get(3) else {
            panic!("a variation, not {shown:?}");
        };
        assert!(matches!(&side[2], Part::Move { path, .. } if *path == [0, 1, 0, 0]));
    }

    #[test]
    fn a_variation_of_white_runs_on_without_a_second_number() {
        let shown = of(START_FEN, "1. e4 (1. d4 d5 2. c4) e5");
        assert_eq!(print(&shown), "1. e4 (1. d4 d5 2. c4) 1… e5");
        let shown = of(START_FEN, "1. e4 (1. d4 {Quiet.} d5)");
        assert_eq!(print(&shown), "1. e4 (1. d4 {Quiet.} 1… d5)");
    }

    #[test]
    fn a_line_from_the_middle_of_a_game_goes_on_counting() {
        let fen = "r1bqk2r/pppp1ppp/2n2n2/2b1p3/2B1P3/2NP1N2/PPP2PPP/R1BQK2R b KQkq - 0 5";
        assert_eq!(print(&of(fen, "5... d6 6. O-O O-O")), "5… d6 6. O-O O-O");
    }
}
