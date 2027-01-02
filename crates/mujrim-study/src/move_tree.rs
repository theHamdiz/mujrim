//! Branching study trees with comments, NAGs, and PGN variation I/O.

use crate::annotation::MoveAnnotation;
use crate::opening::START_FEN;
use types::{Board, Move};

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MoveNode {
    pub uci: String,
    pub san: String,
    pub comment: String,
    pub nag: Option<u8>,
    pub glyphs: String,
    pub children: Vec<MoveNode>,
    pub shapes: Vec<String>,
}

impl MoveNode {
    /// What its sign says about the move.
    pub fn verdict(&self) -> Option<MoveAnnotation> {
        MoveAnnotation::from_sign(&self.glyphs)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MoveTree {
    pub start_fen: String,
    pub children: Vec<MoveNode>,
}

impl Default for MoveTree {
    fn default() -> Self {
        Self {
            start_fen: START_FEN.to_owned(),
            children: Vec::new(),
        }
    }
}

impl MoveTree {
    pub fn from_mainline(start_fen: impl Into<String>, moves: &[String]) -> Result<Self, String> {
        types::init();
        if moves.len() > DEEPEST {
            return Err(TOO_DEEP.to_owned());
        }
        let start_fen = start_fen.into();
        let mut board = Board::from_fen(&start_fen)?;
        let mut children = Vec::new();
        let mut cursor = &mut children;
        for uci in moves {
            let mv = find_uci(&mut board, uci)?;
            let node = MoveNode {
                uci: mv.to_uci(),
                san: move_san(&board, mv),
                ..MoveNode::default()
            };
            cursor.push(node);
            board.make_move(mv);
            cursor = &mut cursor.last_mut().expect("just pushed").children;
        }
        Ok(Self {
            start_fen,
            children,
        })
    }

    pub fn mainline(&self) -> Vec<String> {
        self.main_nodes().map(|node| node.uci.clone()).collect()
    }

    fn main_nodes(&self) -> impl Iterator<Item = &MoveNode> {
        std::iter::successors(self.children.first(), |node| node.children.first())
    }

    /// The verdicts on the moves of `mainline`.
    pub fn mainline_signs(&self) -> Vec<Option<MoveAnnotation>> {
        self.main_nodes().map(MoveNode::verdict).collect()
    }

    pub fn node_at(&self, path: &[usize]) -> Option<&MoveNode> {
        let mut children = &self.children;
        let mut current = None;
        for &index in path {
            current = children.get(index);
            children = &current?.children;
        }
        current
    }

    pub fn node_at_mut(&mut self, path: &[usize]) -> Option<&mut MoveNode> {
        fn walk<'a>(nodes: &'a mut [MoveNode], path: &[usize]) -> Option<&'a mut MoveNode> {
            let (first, rest) = path.split_first()?;
            let node = nodes.get_mut(*first)?;
            if rest.is_empty() {
                Some(node)
            } else {
                walk(&mut node.children, rest)
            }
        }
        walk(&mut self.children, path)
    }

    /// Play `uci` from `path`. Reuses an existing child or forks a sideline.
    pub fn play_uci(&mut self, path: &[usize], uci: &str) -> Result<Vec<usize>, String> {
        types::init();
        let mut board = Board::from_fen(&self.start_fen)?;
        let mut children = &self.children;
        for &index in path {
            let node = children
                .get(index)
                .ok_or_else(|| "study path is stale".to_owned())?;
            let mv = find_uci(&mut board, &node.uci)?;
            board.make_move(mv);
            children = &node.children;
        }
        let mv = find_uci(&mut board, uci)?;
        let san = move_san(&board, mv);
        let uci = mv.to_uci();
        if let Some(existing) = children.iter().position(|node| node.uci == uci) {
            let mut next = path.to_vec();
            next.push(existing);
            return Ok(next);
        }
        if path.len() >= DEEPEST {
            return Err(TOO_DEEP.to_owned());
        }
        let parent = self.node_at_mut(path);
        let siblings = match parent {
            Some(node) => &mut node.children,
            None if path.is_empty() => &mut self.children,
            None => return Err("study path is stale".to_owned()),
        };
        siblings.push(MoveNode {
            uci,
            san,
            ..MoveNode::default()
        });
        let mut next = path.to_vec();
        next.push(siblings.len() - 1);
        Ok(next)
    }

    pub fn set_comment(&mut self, path: &[usize], comment: String) -> Result<(), String> {
        self.node_at_mut(path)
            .ok_or_else(|| "study path is stale".to_owned())?
            .comment = comment;
        Ok(())
    }

    pub fn set_glyphs(&mut self, path: &[usize], glyphs: String) -> Result<(), String> {
        self.node_at_mut(path)
            .ok_or_else(|| "study path is stale".to_owned())?
            .glyphs = glyphs;
        Ok(())
    }

    /// Plays every move, writes its name anew and says where one cannot be played.
    pub fn check(&mut self) -> Result<(), String> {
        fn walk(board: &Board, nodes: &mut [MoveNode]) -> Result<(), String> {
            for node in nodes {
                let mut after = board.clone();
                let mv = find_uci(&mut after, &node.uci)?;
                node.san = move_san(board, mv);
                after.make_move(mv);
                walk(&after, &mut node.children)?;
            }
            Ok(())
        }
        types::init();
        let board = Board::from_fen(&self.start_fen)?;
        walk(&board, &mut self.children)
    }

    pub fn to_pgn(&self) -> String {
        let mut out = String::new();
        write_children(&self.children, &mut out, 0, true);
        out
    }

    pub fn from_pgn(start_fen: &str, movetext: &str) -> Result<Self, String> {
        types::init();
        let mut board = Board::from_fen(start_fen)?;
        let tokens = tokenize(movetext)?;
        let mut index = 0;
        let children = parse_siblings(&tokens, &mut index, &mut board, 0)?;
        Ok(Self {
            start_fen: start_fen.to_owned(),
            children,
        })
    }

    pub fn encode(&self) -> Result<String, String> {
        serde_json::to_string(&flatten_tree(self))
            .map_err(|error| format!("failed to encode study tree: {error}"))
    }

    pub fn decode(text: &str) -> Result<Self, String> {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text)
            && value.get("nodes").is_some()
        {
            let flat = serde_json::from_value::<FlatTree>(value)
                .map_err(|error| format!("failed to decode study tree: {error}"))?;
            return unflatten_tree(flat);
        }
        serde_json::from_str(text).map_err(|error| format!("failed to decode study tree: {error}"))
    }
}

/// No game is this long, and a file that says so is broken.
const DEEPEST: usize = 1200;
const TOO_DEEP: &str = "a line of the study is too long";

/// Writes a tree as a list of moves, so that long lines do not nest.
pub(crate) mod flat {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    use super::{FlatTree, MoveTree, flatten_tree, unflatten_tree};

    pub fn serialize<S: Serializer>(tree: &MoveTree, to: S) -> Result<S::Ok, S::Error> {
        flatten_tree(tree).serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<MoveTree, D::Error> {
        unflatten_tree(FlatTree::deserialize(from)?).map_err(D::Error::custom)
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FlatTree {
    start_fen: String,
    nodes: Vec<FlatNode>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FlatNode {
    parent: Option<u32>,
    uci: String,
    san: String,
    #[serde(default)]
    comment: String,
    #[serde(default)]
    nag: Option<u8>,
    #[serde(default)]
    glyphs: String,
    #[serde(default)]
    shapes: Vec<String>,
}

fn flatten_tree(tree: &MoveTree) -> FlatTree {
    let mut nodes = Vec::new();
    fn walk(children: &[MoveNode], parent: Option<u32>, nodes: &mut Vec<FlatNode>) {
        for child in children {
            let index = nodes.len() as u32;
            nodes.push(FlatNode {
                parent,
                uci: child.uci.clone(),
                san: child.san.clone(),
                comment: child.comment.clone(),
                nag: child.nag,
                glyphs: child.glyphs.clone(),
                shapes: child.shapes.clone(),
            });
            walk(&child.children, Some(index), nodes);
        }
    }
    walk(&tree.children, None, &mut nodes);
    FlatTree {
        start_fen: tree.start_fen.clone(),
        nodes,
    }
}

fn unflatten_tree(flat: FlatTree) -> Result<MoveTree, String> {
    let mut children_of: Vec<Vec<usize>> = vec![Vec::new(); flat.nodes.len()];
    let mut depths: Vec<usize> = Vec::with_capacity(flat.nodes.len());
    let mut roots = Vec::new();
    for (index, node) in flat.nodes.iter().enumerate() {
        let depth = match node.parent {
            Some(parent) => {
                let parent = parent as usize;
                // A move follows one that was written before it, so nothing leads in a circle.
                let before = depths
                    .get(parent)
                    .ok_or("a move of the study follows one that is not there")?;
                children_of[parent].push(index);
                before + 1
            }
            None => {
                roots.push(index);
                1
            }
        };
        if depth > DEEPEST {
            return Err(TOO_DEEP.to_owned());
        }
        depths.push(depth);
    }
    fn build(index: usize, flat: &FlatTree, children_of: &[Vec<usize>]) -> MoveNode {
        let node = &flat.nodes[index];
        MoveNode {
            uci: node.uci.clone(),
            san: node.san.clone(),
            comment: node.comment.clone(),
            nag: node.nag,
            glyphs: node.glyphs.clone(),
            shapes: node.shapes.clone(),
            children: children_of[index]
                .iter()
                .map(|&child| build(child, flat, children_of))
                .collect(),
        }
    }
    let children = roots
        .into_iter()
        .map(|index| build(index, &flat, &children_of))
        .collect();
    Ok(MoveTree {
        start_fen: flat.start_fen,
        children,
    })
}

fn write_children(children: &[MoveNode], out: &mut String, ply: usize, first: bool) {
    if children.is_empty() {
        return;
    }
    let main = &children[0];
    if ply.is_multiple_of(2) {
        if !first && !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&format!("{}. {}", ply / 2 + 1, main.san));
    } else {
        if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&main.san);
    }
    append_annots(main, out);
    for side in &children[1..] {
        out.push_str(" (");
        if ply % 2 == 1 {
            out.push_str(&format!("{}... ", ply / 2 + 1));
        }
        out.push_str(&side.san);
        append_annots(side, out);
        write_children(&side.children, out, ply + 1, false);
        out.push(')');
    }
    write_children(&main.children, out, ply + 1, false);
}

fn append_annots(node: &MoveNode, out: &mut String) {
    if let Some(nag) = node.nag {
        out.push_str(&format!(" ${nag}"));
    }
    if node.nag.is_none() {
        // Other programs read this sign only as a number.
        if node.glyphs == ONLY_MOVE {
            out.push_str(&format!(" ${FORCED}"));
        } else {
            out.push_str(&node.glyphs);
        }
    }
    let mut comment = node.comment.clone();
    if !node.shapes.is_empty() {
        let shapes = format_shape_comment(&node.shapes);
        if !shapes.is_empty() {
            if !comment.is_empty() {
                comment.push(' ');
            }
            comment.push_str(&shapes);
        }
    }
    if !comment.is_empty() {
        out.push_str(&format!(" {{{}}}", crate::pgn::as_comment(&comment)));
    }
}

pub fn extract_comment_shapes(comment: &str) -> (String, Vec<String>) {
    let mut prose = String::new();
    let mut shapes = Vec::new();
    let chars: Vec<char> = comment.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' && i + 1 < chars.len() && chars[i + 1] == '%' {
            let start = i;
            i += 2;
            while i < chars.len() && chars[i] != ']' {
                i += 1;
            }
            if i >= chars.len() {
                prose.push_str(&chars[start..].iter().collect::<String>());
                break;
            }
            let body: String = chars[start + 2..i].iter().collect();
            i += 1;
            if let Some(rest) = body.strip_prefix("cal ") {
                for token in rest.split(',') {
                    let token = token.trim();
                    if token.len() >= 5 {
                        shapes.push(format!("cal:{token}"));
                    }
                }
            } else if let Some(rest) = body.strip_prefix("csl ") {
                for token in rest.split(',') {
                    let token = token.trim();
                    if token.len() >= 3 {
                        shapes.push(format!("csl:{token}"));
                    }
                }
            } else {
                if !prose.is_empty() {
                    prose.push(' ');
                }
                prose.push('[');
                prose.push('%');
                prose.push_str(&body);
                prose.push(']');
            }
        } else {
            prose.push(chars[i]);
            i += 1;
        }
    }
    (
        prose.split_whitespace().collect::<Vec<_>>().join(" "),
        shapes,
    )
}

fn format_shape_comment(shapes: &[String]) -> String {
    let mut cals = Vec::new();
    let mut csls = Vec::new();
    for shape in shapes {
        if let Some(token) = shape.strip_prefix("cal:") {
            cals.push(token.to_owned());
        } else if let Some(token) = shape.strip_prefix("csl:") {
            csls.push(token.to_owned());
        }
    }
    let mut out = String::new();
    if !csls.is_empty() {
        out.push_str(&format!("[%csl {}]", csls.join(",")));
    }
    if !cals.is_empty() {
        out.push_str(&format!("[%cal {}]", cals.join(",")));
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Move(String),
    Comment(String),
    Nag(u8),
    LParen,
    RParen,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut rest = input.trim_start();
    while let Some(first) = rest.chars().next() {
        let inside = &rest[first.len_utf8()..];
        rest = match first {
            ';' => inside.find('\n').map_or("", |end| &inside[end..]),
            '{' => {
                let end = crate::pgn::comment_end(inside).ok_or("unterminated PGN comment")?;
                tokens.push(Token::Comment(crate::pgn::comment_text(&inside[..end])));
                &inside[end + 1..]
            }
            '(' => {
                tokens.push(Token::LParen);
                inside
            }
            ')' => {
                tokens.push(Token::RParen);
                inside
            }
            '$' => {
                let other = |character: char| !character.is_ascii_digit();
                let (digits, rest) = inside.split_at(inside.find(other).unwrap_or(inside.len()));
                let nag = digits
                    .parse::<u8>()
                    .map_err(|_| format!("invalid NAG '${digits}'"))?;
                tokens.push(Token::Nag(nag));
                rest
            }
            _ => {
                let ends = |character: char| {
                    character.is_whitespace() || matches!(character, '{' | '(' | ')' | ';')
                };
                let (word, rest) = rest.split_at(rest.find(ends).unwrap_or(rest.len()));
                let token = crate::pgn::strip_move_number(word);
                if !token.is_empty() && !is_result(token) {
                    tokens.push(Token::Move(token.to_owned()));
                }
                rest
            }
        }
        .trim_start();
    }
    Ok(tokens)
}

fn parse_siblings(
    tokens: &[Token],
    index: &mut usize,
    board: &mut Board,
    depth: usize,
) -> Result<Vec<MoveNode>, String> {
    if depth > DEEPEST {
        return Err(TOO_DEEP.to_owned());
    }
    let mut siblings = Vec::new();
    let origin = board.clone();
    while *index < tokens.len() {
        match &tokens[*index] {
            Token::RParen => break,
            Token::LParen => {
                *index += 1;
                let mut fork = origin.clone();
                siblings.extend(parse_siblings(tokens, index, &mut fork, depth + 1)?);
                if *index >= tokens.len() || tokens[*index] != Token::RParen {
                    return Err("unterminated PGN variation".to_owned());
                }
                *index += 1;
            }
            Token::Comment(comment) => {
                attach_comment(siblings.last_mut(), comment);
                *index += 1;
            }
            Token::Nag(nag) => {
                if let Some(last) = siblings.last_mut() {
                    last.nag = Some(*nag);
                    if last.glyphs.is_empty() {
                        last.glyphs = nag_glyphs(*nag).to_owned();
                    }
                }
                *index += 1;
            }
            Token::Move(notation) => {
                let (notation, glyphs) = split_san_glyphs(notation);
                let mut next = origin.clone();
                let mv = resolve_notation(&mut next, notation)
                    .ok_or_else(|| format!("cannot resolve move '{notation}'"))?;
                let mut node = MoveNode {
                    uci: mv.to_uci(),
                    san: move_san(&next, mv),
                    glyphs: glyphs.to_owned(),
                    ..MoveNode::default()
                };
                next.make_move(mv);
                *index += 1;
                while *index < tokens.len() {
                    match &tokens[*index] {
                        Token::Comment(comment) => {
                            attach_comment(Some(&mut node), comment);
                            *index += 1;
                        }
                        Token::Nag(nag) => {
                            node.nag = Some(*nag);
                            if node.glyphs.is_empty() {
                                node.glyphs = nag_glyphs(*nag).to_owned();
                            }
                            *index += 1;
                        }
                        Token::LParen => {
                            *index += 1;
                            let mut fork = origin.clone();
                            siblings.extend(parse_siblings(tokens, index, &mut fork, depth + 1)?);
                            if *index >= tokens.len() || tokens[*index] != Token::RParen {
                                return Err("unterminated PGN variation".to_owned());
                            }
                            *index += 1;
                        }
                        _ => break,
                    }
                }
                node.children = parse_siblings(tokens, index, &mut next, depth + 1)?;
                siblings.insert(0, node);
                *board = next;
                break;
            }
        }
    }
    Ok(siblings)
}

fn attach_comment(node: Option<&mut MoveNode>, comment: &str) {
    let (prose, shapes) = extract_comment_shapes(comment);
    if let Some(node) = node {
        if !prose.is_empty() {
            if node.comment.is_empty() {
                node.comment = prose;
            } else {
                node.comment.push(' ');
                node.comment.push_str(&prose);
            }
        }
        for shape in shapes {
            if !node.shapes.contains(&shape) {
                node.shapes.push(shape);
            }
        }
    }
}

fn find_uci(board: &mut Board, uci: &str) -> Result<Move, String> {
    board
        .generate_legal_moves()
        .iter()
        .copied()
        .find(|mv| mv.to_uci() == uci)
        .ok_or_else(|| format!("illegal study move '{uci}'"))
}

fn resolve_notation(board: &mut Board, notation: &str) -> Option<Move> {
    crate::pgn::resolve_uci(board, notation)
}

fn move_san(board: &Board, mv: Move) -> String {
    crate::pgn::uci_to_san(board, &mv.to_uci())
}

fn is_result(token: &str) -> bool {
    matches!(token, "1-0" | "0-1" | "1/2-1/2" | "*")
}

fn split_san_glyphs(token: &str) -> (&str, &str) {
    let end = token.trim_end_matches(['!', '?']).len();
    (&token[..end], &token[end..])
}

/// The sign of an only move, and its number in PGN files.
const ONLY_MOVE: &str = "□";
const FORCED: u8 = 7;

fn nag_glyphs(nag: u8) -> &'static str {
    match nag {
        1 => "!",
        2 => "?",
        3 => "!!",
        4 => "??",
        5 => "!?",
        6 => "?!",
        FORCED => ONLY_MOVE,
        250 => "!!!",
        10 => "=",
        13 => "∞",
        14 => "⩲",
        15 => "⩱",
        16 | 18 => "+−",
        17 | 19 => "−+",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_only_move_is_written_as_its_number() {
        let mut tree = MoveTree::from_pgn(START_FEN, "1. e4 $7 e5 *").expect("a game");
        assert_eq!(tree.children[0].glyphs, "□");
        tree.children[0].nag = None;
        assert!(tree.to_pgn().contains("e4 $7"), "{}", tree.to_pgn());
    }

    #[test]
    fn mainline_round_trips_and_forks_a_sideline() {
        let mut tree = MoveTree::from_mainline(START_FEN, &["e2e4".into(), "e7e5".into()]).unwrap();
        assert_eq!(tree.mainline(), vec!["e2e4", "e7e5"]);
        let path = tree.play_uci(&[0], "c7c5").unwrap();
        assert_eq!(path, vec![0, 1]);
        assert_eq!(tree.children[0].children[1].uci, "c7c5");
        assert_eq!(tree.mainline(), vec!["e2e4", "e7e5"]);
    }

    #[test]
    fn pgn_keeps_variations_and_comments() {
        let tree =
            MoveTree::from_pgn(START_FEN, "1. e4 e5 (1... c5) {Sicilian decline} 2. Nf3").unwrap();
        assert_eq!(tree.children[0].uci, "e2e4");
        assert_eq!(tree.children[0].children[0].uci, "e7e5");
        assert_eq!(tree.children[0].children[1].uci, "c7c5");
        let encoded = tree.to_pgn();
        assert!(encoded.contains("c5"));
        assert!(encoded.contains('('));
    }

    #[test]
    fn json_codec_round_trips_deep_variation_trees() {
        fn deep(depth: usize) -> MoveNode {
            MoveNode {
                uci: "e2e4".into(),
                san: "e4".into(),
                children: if depth == 0 {
                    Vec::new()
                } else {
                    vec![deep(depth - 1)]
                },
                ..MoveNode::default()
            }
        }
        let tree = MoveTree {
            start_fen: START_FEN.to_owned(),
            children: vec![deep(160)],
        };
        let encoded = tree.encode().unwrap();
        let decoded = MoveTree::decode(&encoded).unwrap();
        assert_eq!(decoded.node_at(&vec![0; 161]).unwrap().san, "e4");
    }

    #[test]
    fn json_codec_preserves_glyphs() {
        let mut tree = MoveTree::from_mainline(START_FEN, &["e2e4".into()]).unwrap();
        tree.set_glyphs(&[0], "!!".into()).unwrap();
        tree.set_comment(&[0], "Best by test".into()).unwrap();
        let decoded = MoveTree::decode(&tree.encode().unwrap()).unwrap();
        assert_eq!(decoded.children[0].glyphs, "!!");
        assert_eq!(decoded.mainline_signs()[0], Some(MoveAnnotation::Sigma));
        assert_eq!(decoded.children[0].comment, "Best by test");
    }

    #[test]
    fn pgn_keeps_lichess_shapes_and_san_glyphs() {
        let tree = MoveTree::from_pgn(
            START_FEN,
            "1. e4 e5 2. Nf3 Nc6 3. Bb5? { Natural } { [%csl Ge4][%cal Ge4e5] } a6",
        )
        .unwrap();
        let bb5 = &tree.children[0].children[0].children[0].children[0].children[0];
        assert_eq!(bb5.san, "Bb5");
        assert_eq!(bb5.glyphs, "?");
        assert!(bb5.comment.contains("Natural"));
        assert!(bb5.shapes.iter().any(|shape| shape == "csl:Ge4"));
        assert!(bb5.shapes.iter().any(|shape| shape == "cal:Ge4e5"));
        let encoded = tree.to_pgn();
        assert!(encoded.contains("[%csl Ge4]"));
        assert!(encoded.contains("[%cal Ge4e5]"));
    }

    #[test]
    fn pgn_accepts_over_disambiguated_knight_san() {
        let tree = MoveTree::from_pgn(
            START_FEN,
            "1. e4 e5 2. Nc3 Nc6 3. Bc4 Bc5 4. Qg4 g6 5. Qf3 Nf6 6. Nge2",
        )
        .unwrap();
        let last = tree
            .node_at(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
            .expect("Nge2");
        assert_eq!(last.uci, "g1e2");
        assert!(last.san == "Nge2" || last.san == "Ne2");
    }

    #[test]
    fn a_line_without_end_is_refused() {
        let back_and_forth = ["Nf3", "Nf6", "Ng1", "Ng8"];
        let moves = |count| {
            let moves = back_and_forth.iter().cycle().take(count).copied();
            moves.collect::<Vec<_>>().join(" ")
        };
        let read = |text: String| {
            // As much room as the threads of the app have.
            let thread = std::thread::Builder::new().stack_size(8 * 1024 * 1024);
            let reader = thread.spawn(move || {
                MoveTree::from_pgn(START_FEN, &text).map(|tree| tree.encode().expect("text"))
            });
            reader.expect("a thread").join().expect("no crash")
        };
        let longest = read(moves(DEEPEST)).expect("as long as a game can be");
        assert!(MoveTree::decode(&longest).is_ok());
        assert_eq!(read(moves(DEEPEST + 1)), Err(TOO_DEEP.to_owned()));
        assert_eq!(read(moves(50_000)), Err(TOO_DEEP.to_owned()));
        assert_eq!(read("( ".repeat(50_000)), Err(TOO_DEEP.to_owned()));
        assert_eq!(
            read(format!("e4 {}", "( ".repeat(50_000))),
            Err(TOO_DEEP.to_owned())
        );
    }

    #[test]
    fn a_line_that_could_not_be_read_again_is_not_made() {
        let moves = ["g1f3", "g8f6", "f3g1", "f6g8"].map(str::to_owned);
        let moves = moves.iter().cycle().take(DEEPEST + 1).cloned();
        let moves = moves.collect::<Vec<_>>();
        let work = move || {
            let too_long = MoveTree::from_mainline(START_FEN, &moves);
            assert_eq!(too_long, Err(TOO_DEEP.to_owned()));
            let mut longest = MoveTree::from_mainline(START_FEN, &moves[..DEEPEST]).expect("fits");
            let end = vec![0; DEEPEST];
            let refused = longest.play_uci(&end, &moves[DEEPEST]);
            assert_eq!(refused, Err(TOO_DEEP.to_owned()));
            assert!(longest.play_uci(&end[1..], "e7e5").is_ok());
            assert!(MoveTree::decode(&longest.encode().expect("text")).is_ok());
        };
        let thread = std::thread::Builder::new().stack_size(8 * 1024 * 1024);
        thread.spawn(work).expect("a thread").join().expect("fine");
    }
}
