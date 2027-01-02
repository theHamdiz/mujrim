//! Portable game export: PGN, EPD, UCI, JSON, Stockfish-plain, and gzip binpack.

use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use types::Board;

use crate::annotation::MoveAnnotation;
use crate::opening::START_FEN;
use crate::pgn::{self, ParsedGame, Refused};

pub const BINPACK_MAGIC: &[u8; 4] = b"MJBP";
pub const BINPACK_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameExportFormat {
    Pgn,
    Epd,
    Uci,
    Json,
    Plain,
    Binpack,
}

impl GameExportFormat {
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("pgn") => Self::Pgn,
            Some("epd") | Some("fen") => Self::Epd,
            Some("uci") | Some("txt") => Self::Uci,
            Some("json") => Self::Json,
            Some("plain") => Self::Plain,
            Some("binpack") | Some("gz") => Self::Binpack,
            _ => Self::Pgn,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Pgn => "pgn",
            Self::Epd => "epd",
            Self::Uci => "uci",
            Self::Json => "json",
            Self::Plain => "plain",
            Self::Binpack => "binpack",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pgn => "PGN",
            Self::Epd => "EPD",
            Self::Uci => "UCI",
            Self::Json => "JSON",
            Self::Plain => "Plain",
            Self::Binpack => "Binpack",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameRecord {
    pub event: String,
    pub site: String,
    pub date: String,
    pub round: String,
    pub white: String,
    pub black: String,
    pub result: String,
    pub initial_fen: String,
    pub moves: Vec<String>,
    pub comments: Vec<(usize, String)>,
    /// The verdicts on the moves, from the first one on.
    pub signs: Vec<Option<MoveAnnotation>>,
}

impl GameRecord {
    pub fn from_parsed(game: ParsedGame) -> Self {
        Self {
            event: game.metadata.event,
            site: game.metadata.site,
            date: game.metadata.date,
            round: game.metadata.round,
            white: game.metadata.white,
            black: game.metadata.black,
            result: game.result,
            initial_fen: game.initial_fen,
            moves: game.moves,
            comments: Vec::new(),
            signs: game.signs,
        }
    }

    pub fn result_wdl(&self) -> i8 {
        match self.result.as_str() {
            "1-0" => 1,
            "0-1" => -1,
            _ => 0,
        }
    }
}

pub fn result_from_white_score(score: f64) -> &'static str {
    if score >= 0.75 {
        "1-0"
    } else if score <= 0.25 {
        "0-1"
    } else {
        "1/2-1/2"
    }
}

pub fn encode_games(games: &[GameRecord], format: GameExportFormat) -> Result<Vec<u8>, String> {
    match format {
        GameExportFormat::Pgn => Ok(encode_pgn(games).into_bytes()),
        GameExportFormat::Epd => Ok(encode_epd(games)?.into_bytes()),
        GameExportFormat::Uci => Ok(encode_uci(games).into_bytes()),
        GameExportFormat::Json => encode_json(games),
        GameExportFormat::Plain => Ok(encode_plain(games)?.into_bytes()),
        GameExportFormat::Binpack => encode_binpack(games),
    }
}

pub fn encode_positions_binpack(positions: &[TrainingPosition]) -> Result<Vec<u8>, String> {
    let records = encode_training_records(positions);
    let mut compressed = Vec::new();
    {
        let mut encoder = GzEncoder::new(&mut compressed, Compression::default());
        encoder
            .write_all(&records)
            .map_err(|error| format!("failed to compress binpack: {error}"))?;
        encoder
            .finish()
            .map_err(|error| format!("failed to finish binpack: {error}"))?;
    }
    let mut out = Vec::with_capacity(14 + compressed.len());
    out.extend_from_slice(BINPACK_MAGIC);
    out.extend_from_slice(&BINPACK_VERSION.to_le_bytes());
    out.extend_from_slice(&(records.len() as u64).to_le_bytes());
    out.extend_from_slice(&compressed);
    Ok(out)
}

pub fn write_games(
    games: &[GameRecord],
    path: impl AsRef<Path>,
) -> Result<GameExportFormat, String> {
    let path = path.as_ref();
    let format = GameExportFormat::from_path(path);
    let bytes = encode_games(games, format)?;
    crate::durable::atomic_write(path, &bytes)?;
    Ok(format)
}

pub fn decode_binpack(bytes: &[u8]) -> Result<Vec<TrainingPosition>, String> {
    if bytes.len() < 14 || &bytes[..4] != BINPACK_MAGIC {
        return Err("not a Mujrim binpack".to_owned());
    }
    let version = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
    if version != BINPACK_VERSION {
        return Err(format!("unsupported binpack version {version}"));
    }
    let uncompressed_len = u64::from_le_bytes(bytes[6..14].try_into().unwrap()) as usize;
    let mut decoder = GzDecoder::new(&bytes[14..]);
    let mut plain = Vec::new();
    decoder
        .read_to_end(&mut plain)
        .map_err(|error| format!("failed to inflate binpack: {error}"))?;
    if uncompressed_len != 0 && plain.len() != uncompressed_len {
        return Err("binpack length mismatch".to_owned());
    }
    decode_training_records(&plain)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrainingPosition {
    pub fen: String,
    pub mv: String,
    pub score_cp: i16,
    pub ply: u16,
    pub wdl: i8,
}

fn encode_pgn(games: &[GameRecord]) -> String {
    let mut out = String::new();
    for (index, game) in games.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&pgn_text(game));
        out.push('\n');
    }
    out
}

fn pgn_text(game: &GameRecord) -> String {
    types::init();
    let fen = if game.initial_fen.is_empty() {
        START_FEN
    } else {
        game.initial_fen.as_str()
    };
    let mut tags = format!(
        "[Event \"{}\"]\n[Site \"{}\"]\n[Date \"{}\"]\n[Round \"{}\"]\n[White \"{}\"]\n[Black \"{}\"]\n[Result \"{}\"]\n",
        escape_tag(&game.event),
        escape_tag(&game.site),
        escape_tag(if game.date.is_empty() {
            "????.??.??"
        } else {
            game.date.as_str()
        }),
        escape_tag(if game.round.is_empty() {
            "-"
        } else {
            game.round.as_str()
        }),
        escape_tag(&game.white),
        escape_tag(&game.black),
        escape_tag(&game.result),
    );
    if let Some(named) = crate::names::of_game(fen, &game.moves) {
        let name = escape_tag(named.name);
        tags.push_str(&format!("[ECO \"{}\"]\n[Opening \"{name}\"]\n", named.eco));
    }
    tags.push_str(&start_tags(fen));
    tags.push('\n');
    let Ok(mut board) = Board::from_fen(fen) else {
        return format!("{tags}*");
    };
    for (index, uci) in game.moves.iter().enumerate() {
        let number = board.fullmove_number;
        if board.side_to_move == types::Color::White {
            tags.push_str(&format!("{number}. "));
        } else if index == 0 {
            tags.push_str(&format!("{number}... "));
        }
        tags.push_str(&pgn::uci_to_san(&board, uci));
        let sign = game.signs.get(index).copied().flatten();
        if let Some(nag) = sign.and_then(MoveAnnotation::nag) {
            tags.push_str(&format!(" ${nag}"));
        }
        if let Some((_, comment)) = game.comments.iter().find(|(ply, _)| *ply == index + 1) {
            tags.push_str(&format!(" {{ {} }}", escape_comment(comment)));
        }
        tags.push(' ');
        if let Some(mv) = pgn::resolve_uci(&board, uci) {
            board.make_move(mv);
        }
    }
    tags.push_str(&game.result);
    tags
}

/// The tags that say where a game begins and which rules it has, as Lichess writes them.
pub(crate) fn start_tags(fen: &str) -> String {
    let (variant, plain) = types::split_fen(fen);
    let mut tags = String::new();
    if variant != types::Variant::Standard {
        tags.push_str(&format!("[Variant \"{}\"]\n", variant.label()));
    } else if Board::from_fen(plain).is_ok_and(|board| board.is_chess960()) {
        tags.push_str("[Variant \"Chess960\"]\n");
    }
    if plain != START_FEN {
        tags.push_str(&format!("[FEN \"{}\"]\n[SetUp \"1\"]\n", escape_tag(plain)));
    }
    tags
}

fn encode_epd(games: &[GameRecord]) -> Result<String, String> {
    types::init();
    let mut out = String::new();
    for game in games {
        let fen = if game.initial_fen.is_empty() {
            START_FEN
        } else {
            game.initial_fen.as_str()
        };
        let mut board = Board::from_fen(fen).map_err(|error| error.to_string())?;
        for (index, uci) in game.moves.iter().enumerate() {
            let ops = format!(
                "c0 \"{} vs {}\"; result \"{}\"; ply {};",
                escape_tag(&game.white),
                escape_tag(&game.black),
                game.result,
                index
            );
            out.push_str(&epd_from_fen(&board.to_fen(), &ops));
            out.push('\n');
            if let Some(mv) = pgn::resolve_uci(&board, uci) {
                board.make_move(mv);
            }
        }
        if game.moves.is_empty() {
            out.push_str(&epd_from_fen(
                fen,
                &format!(
                    "c0 \"{} vs {}\"; result \"{}\";",
                    escape_tag(&game.white),
                    escape_tag(&game.black),
                    game.result
                ),
            ));
            out.push('\n');
        }
    }
    Ok(out)
}

fn epd_from_fen(fen: &str, ops: &str) -> String {
    let (variant, plain) = types::split_fen(fen);
    let fields: Vec<&str> = plain.split_whitespace().take(4).collect();
    if fields.len() == 4 {
        format!("{} {ops}", types::name_fen(variant, &fields.join(" ")))
    } else {
        format!("{fen} {ops}")
    }
}

fn encode_uci(games: &[GameRecord]) -> String {
    let mut out = String::new();
    for game in games {
        out.push_str(&format!(
            "id {} vs {}\nfen {}\nmoves {}\nresult {}\n\n",
            game.white,
            game.black,
            if game.initial_fen.is_empty() {
                START_FEN
            } else {
                game.initial_fen.as_str()
            },
            game.moves.join(" "),
            game.result
        ));
    }
    out
}

/// The file with games as other programs read and write it.
#[derive(Serialize, Deserialize)]
struct JsonFile {
    games: Vec<JsonGame>,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct JsonGame {
    event: String,
    site: String,
    date: String,
    round: String,
    white: String,
    black: String,
    result: String,
    fen: String,
    moves: Vec<String>,
    comments: Vec<JsonComment>,
}

#[derive(Serialize, Deserialize)]
struct JsonComment {
    ply: usize,
    text: String,
}

impl Default for JsonGame {
    fn default() -> Self {
        Self {
            event: "Imported".to_owned(),
            site: "Local".to_owned(),
            date: String::new(),
            round: String::new(),
            white: "White".to_owned(),
            black: "Black".to_owned(),
            result: "*".to_owned(),
            fen: String::new(),
            moves: Vec::new(),
            comments: Vec::new(),
        }
    }
}

fn encode_json(games: &[GameRecord]) -> Result<Vec<u8>, String> {
    let games = games.iter().cloned().map(|game| {
        let comments = game.comments.into_iter();
        JsonGame {
            event: game.event,
            site: game.site,
            date: game.date,
            round: game.round,
            white: game.white,
            black: game.black,
            result: game.result,
            fen: game.initial_fen,
            moves: game.moves,
            comments: comments
                .map(|(ply, text)| JsonComment { ply, text })
                .collect(),
        }
    });
    let file = JsonFile {
        games: games.collect(),
    };
    serde_json::to_vec(&file).map_err(|error| format!("the games cannot be written: {error}"))
}

fn encode_plain(games: &[GameRecord]) -> Result<String, String> {
    let positions = training_positions(games)?;
    let mut out = String::new();
    for position in positions {
        out.push_str(&format!(
            "fen {}\nmove {}\nscore {}\nply {}\nresult {}\ne\n",
            position.fen, position.mv, position.score_cp, position.ply, position.wdl as f32
        ));
    }
    Ok(out)
}

fn encode_binpack(games: &[GameRecord]) -> Result<Vec<u8>, String> {
    encode_positions_binpack(&training_positions(games)?)
}

fn training_positions(games: &[GameRecord]) -> Result<Vec<TrainingPosition>, String> {
    types::init();
    let mut positions = Vec::new();
    for game in games {
        let fen = if game.initial_fen.is_empty() {
            START_FEN
        } else {
            game.initial_fen.as_str()
        };
        let mut board = Board::from_fen(fen).map_err(|error| error.to_string())?;
        // Networks learn chess only.
        if board.game().is_some() {
            continue;
        }
        let wdl = game.result_wdl();
        for (index, uci) in game.moves.iter().enumerate() {
            positions.push(TrainingPosition {
                fen: board.to_fen(),
                mv: pgn::resolve_uci(&board, uci)
                    .map(|mv| mv.to_uci())
                    .unwrap_or_else(|| uci.trim_end_matches(['+', '#']).to_owned()),
                score_cp: 0,
                ply: (index + 1) as u16,
                wdl,
            });
            if let Some(mv) = pgn::resolve_uci(&board, uci) {
                board.make_move(mv);
            }
        }
    }
    Ok(positions)
}

fn encode_training_records(positions: &[TrainingPosition]) -> Vec<u8> {
    let mut out = Vec::new();
    for position in positions {
        let fen = position.fen.as_bytes();
        let mv = position.mv.as_bytes();
        out.extend_from_slice(&(fen.len() as u16).to_le_bytes());
        out.extend_from_slice(fen);
        out.push(mv.len() as u8);
        out.extend_from_slice(mv);
        out.extend_from_slice(&position.score_cp.to_le_bytes());
        out.extend_from_slice(&position.ply.to_le_bytes());
        out.push(position.wdl as u8);
    }
    out
}

fn decode_training_records(bytes: &[u8]) -> Result<Vec<TrainingPosition>, String> {
    let mut positions = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if cursor + 2 > bytes.len() {
            return Err("truncated fen length".to_owned());
        }
        let fen_len = u16::from_le_bytes(bytes[cursor..cursor + 2].try_into().unwrap()) as usize;
        cursor += 2;
        if cursor + fen_len + 1 > bytes.len() {
            return Err("truncated fen".to_owned());
        }
        let fen = String::from_utf8(bytes[cursor..cursor + fen_len].to_vec())
            .map_err(|error| format!("invalid fen: {error}"))?;
        cursor += fen_len;
        let move_len = bytes[cursor] as usize;
        cursor += 1;
        if cursor + move_len + 5 > bytes.len() {
            return Err("truncated move record".to_owned());
        }
        let mv = String::from_utf8(bytes[cursor..cursor + move_len].to_vec())
            .map_err(|error| format!("invalid move: {error}"))?;
        cursor += move_len;
        let score_cp = i16::from_le_bytes(bytes[cursor..cursor + 2].try_into().unwrap());
        cursor += 2;
        let ply = u16::from_le_bytes(bytes[cursor..cursor + 2].try_into().unwrap());
        cursor += 2;
        let wdl = bytes[cursor] as i8;
        cursor += 1;
        positions.push(TrainingPosition {
            fen,
            mv,
            score_cp,
            ply,
            wdl,
        });
    }
    Ok(positions)
}

/// The games of a text that can be read, and what is wrong with the others.
pub fn import_text(text: &str) -> Result<(Vec<GameRecord>, Refused), String> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        return parse_json_games(trimmed);
    }
    if trimmed.contains("[Event") || trimmed.contains("[White") {
        return read_pgn(trimmed);
    }
    if let Ok(board) = {
        types::init();
        Board::from_fen(trimmed.split('\n').next().unwrap_or_default())
    } {
        let position = GameRecord {
            event: "Imported position".to_owned(),
            site: "Local".to_owned(),
            date: String::new(),
            round: String::new(),
            white: "White".to_owned(),
            black: "Black".to_owned(),
            result: "*".to_owned(),
            initial_fen: board.to_fen(),
            moves: Vec::new(),
            comments: Vec::new(),
            signs: Vec::new(),
        };
        return Ok((vec![position], Refused::default()));
    }
    read_pgn(trimmed)
}

fn read_pgn(text: &str) -> Result<(Vec<GameRecord>, Refused), String> {
    let (games, refused) = pgn::read_games(text)?;
    Ok((
        games.into_iter().map(GameRecord::from_parsed).collect(),
        refused,
    ))
}

/// Reads a file of games, or one game alone.
fn parse_json_games(text: &str) -> Result<(Vec<GameRecord>, Refused), String> {
    let unreadable = |error| format!("this JSON has no games: {error}");
    let value: serde_json::Value = serde_json::from_str(text).map_err(unreadable)?;
    let games = if value.get("games").is_some() {
        let file: JsonFile = serde_json::from_value(value).map_err(unreadable)?;
        file.games
    } else if value.get("moves").is_some() {
        vec![serde_json::from_value(value).map_err(unreadable)?]
    } else {
        Vec::new()
    };
    if games.is_empty() {
        return Err("this JSON has no games".to_owned());
    }
    let records = games.into_iter().map(|game| {
        let comments = game.comments.into_iter();
        GameRecord {
            event: game.event,
            site: game.site,
            date: game.date,
            round: game.round,
            white: game.white,
            black: game.black,
            result: game.result,
            initial_fen: game.fen,
            moves: game.moves,
            comments: comments.map(|one| (one.ply, one.text)).collect(),
            signs: Vec::new(),
        }
    });
    // The same rules as for a PGN: every move has to be possible.
    let (mut good, mut refused) = (Vec::new(), Refused::default());
    for (index, record) in records.enumerate() {
        let read = pgn::parse_games(&encode_pgn(std::slice::from_ref(&record)));
        match read.map(|mut games| games.pop()) {
            Ok(Some(game)) => good.push(GameRecord {
                comments: record.comments,
                ..GameRecord::from_parsed(game)
            }),
            Ok(None) => {}
            Err(error) => refused.add(format!("game {} of the file: {error}", index + 1)),
        }
    }
    if good.is_empty() {
        return Err(refused.why);
    }
    Ok((good, refused))
}

fn escape_tag(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn escape_comment(value: &str) -> String {
    pgn::as_comment(value).replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn italian() -> GameRecord {
        GameRecord {
            event: "Training".into(),
            site: "Local".into(),
            date: "2026.08.13".into(),
            round: "1".into(),
            white: "Alpha".into(),
            black: "Beta".into(),
            result: "1-0".into(),
            initial_fen: START_FEN.into(),
            moves: vec!["e2e4".into(), "e7e5".into(), "g1f3".into()],
            comments: vec![(1, "King's pawn".into())],
            signs: Vec::new(),
        }
    }

    #[test]
    fn a_game_of_a_variant_is_written_so_that_it_can_be_read_again() {
        types::init();
        let record = |fen: &str, moves: &[&str]| GameRecord {
            initial_fen: fen.to_owned(),
            moves: moves.iter().map(|mv| (*mv).to_owned()).collect(),
            comments: Vec::new(),
            ..italian()
        };
        let start = |variant| Board::start(variant).to_fen();
        let crazyhouse = record(
            &start(types::Variant::Crazyhouse),
            &["e2e4", "d7d5", "e4d5", "d8d5", "P@e4"],
        );
        let horde = record(&start(types::Variant::Horde), &["b5b6", "a7b6"]);
        let shuffled = record(&types::chess960_start(0), &["e1f3"]);
        for (game, tag) in [
            (&crazyhouse, "[Variant \"Crazyhouse\"]"),
            (&horde, "[Variant \"Horde\"]"),
            (&shuffled, "[Variant \"Chess960\"]"),
        ] {
            let pgn = encode_pgn(std::slice::from_ref(game));
            assert!(pgn.contains(tag), "{pgn}");
            let read = crate::pgn::parse_games(&pgn).expect("it can be read");
            assert_eq!(read[0].moves, game.moves, "{pgn}");
            let begins = |fen: &str| Board::from_fen(fen).expect("a position").to_fen();
            assert_eq!(begins(&read[0].initial_fen), begins(&game.initial_fen));
        }
        assert!(!encode_pgn(&[italian()]).contains("Variant"));
        let positions = training_positions(&[crazyhouse, horde]).expect("no positions");
        assert!(positions.is_empty());
    }

    #[test]
    fn the_signs_of_moves_survive_a_file() {
        let signs: Vec<_> = MoveAnnotation::ALL.iter().map(|sign| Some(*sign)).collect();
        for three in signs.chunks(3) {
            let game = GameRecord {
                signs: three.to_vec(),
                ..italian()
            };
            let pgn = encode_pgn(std::slice::from_ref(&game));
            let read = crate::pgn::parse_games(&pgn).expect("it can be read");
            assert_eq!(read[0].moves, game.moves, "{pgn}");
            for (read, written) in read[0].signs.iter().zip(three) {
                // The everyday ones are not written down.
                let kept = written.filter(|sign| sign.nag().is_some());
                assert_eq!(*read, kept, "{pgn}");
            }
        }
        let typed = "1. e4! e5?! 2. Nf3!!! Nc6 $3 3. Bb5+?? $7 a6 *";
        let read = crate::pgn::parse_games(typed).map(|games| games[0].signs.clone());
        // "Bb5+" gives no check, which readers of PGN forgive.
        assert_eq!(
            read.expect("it can be read"),
            [
                Some(MoveAnnotation::Alpha),
                Some(MoveAnnotation::Inaccuracy),
                Some(MoveAnnotation::Omega),
                Some(MoveAnnotation::Sigma),
                Some(MoveAnnotation::Forced),
                None,
            ]
        );
    }

    #[test]
    fn pgn_includes_san_and_comments() {
        let pgn = encode_pgn(&[italian()]);
        assert!(pgn.contains("[White \"Alpha\"]"));
        assert!(pgn.contains("1. e4 { King's pawn } e5 2. Nf3 1-0"));
    }

    #[test]
    fn binpack_round_trips_training_positions() {
        let bytes = encode_binpack(&[italian()]).unwrap();
        assert!(bytes.starts_with(BINPACK_MAGIC));
        let positions = decode_binpack(&bytes).unwrap();
        assert_eq!(positions.len(), 3);
        assert_eq!(positions[0].mv, "e2e4");
        assert_eq!(positions[0].wdl, 1);
        assert_eq!(positions[2].mv, "g1f3");
        assert!(
            positions[0]
                .fen
                .contains("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR")
        );
        let scored = encode_positions_binpack(&positions).unwrap();
        assert_eq!(decode_binpack(&scored).unwrap(), positions);
    }

    #[test]
    fn json_and_uci_export_the_move_list() {
        let json = String::from_utf8(encode_json(&[italian()]).expect("text")).expect("UTF-8");
        assert!(json.contains("\"e2e4\""));
        assert!(json.contains("\"Alpha\""));
        let uci = encode_uci(&[italian()]);
        assert!(uci.contains("moves e2e4 e7e5 g1f3"));
    }

    #[test]
    fn games_come_back_from_json_as_they_were() {
        let odd = GameRecord {
            white: "Ada \"the\tfirst\" \u{1}".into(),
            ..italian()
        };
        let other = GameRecord {
            black: "Somebody else".into(),
            ..italian()
        };
        let json = encode_json(&[italian(), other.clone()]).expect("text");
        let json = String::from_utf8(json).expect("UTF-8");
        let unsigned = |game| GameRecord {
            signs: vec![None; 3],
            ..game
        };
        let wanted = [italian(), other].map(unsigned);
        assert_eq!(import_text(&json).expect("games").0, wanted);
        let written = encode_json(&[odd]).expect("text");
        serde_json::from_slice::<serde_json::Value>(&written).expect("valid JSON");

        // Whatever comes first in the file, and what is missing belongs to nobody else.
        let text = r#"{"games":[{"moves":["e2e4"],"white":"A"},{"moves":["d2d4"],"black":"B"}]}"#;
        let (games, _) = import_text(text).expect("games");
        let names = games.iter().map(|game| (&*game.white, &*game.black));
        assert_eq!(names.collect::<Vec<_>>(), [("A", "Black"), ("White", "B")]);
        let text = r#"{"white":"A","moves":["e2e4","e7e5"]}"#;
        let (alone, _) = import_text(text).expect("a game");
        assert_eq!(alone[0].moves.len(), 2);
        for broken in [
            "{",
            "{}",
            r#"{"games":[]}"#,
            r#"{"moves":["a1a8"]}"#,
            r#"{"moves":3}"#,
        ] {
            assert!(import_text(broken).is_err(), "{broken}");
        }
    }

    #[test]
    fn the_good_games_of_a_json_are_taken() {
        let text = r#"{"games":[{"moves":["e2e5"]},{"moves":["d2d4"],"white":"B",
            "comments":[{"ply":1,"text":"a } b"}]}]}"#;
        let (games, refused) = import_text(text).expect("one game");
        assert_eq!((games.len(), refused.count), (1, 1));
        assert_eq!(games[0].comments, [(1, "a } b".to_owned())]);
        assert!(refused.why.contains("game 1"), "{}", refused.why);
    }

    #[test]
    fn an_export_with_a_brace_in_a_comment_is_read_again() {
        let game = GameRecord {
            comments: vec![(1, ":-} and\n[%clk 0:10:00] {".to_owned())],
            ..italian()
        };
        let path = std::env::temp_dir().join(format!("mujrim-brace-{}.pgn", std::process::id()));
        write_games(&[game.clone(), game], &path).expect("written");
        let text = std::fs::read_to_string(&path).expect("read");
        crate::durable::remove_file(&path);
        assert!(text.contains(":-) and [%clk"), "{text}");
        let (games, refused) = import_text(&text).expect("games");
        assert_eq!((games.len(), refused.count), (2, 0));
        assert_eq!(games[0].moves, italian().moves);
    }

    #[test]
    fn import_pgn_and_fen_text() {
        let (games, _) =
            import_text("[Event \"X\"]\n[White \"A\"]\n[Black \"B\"]\n\n1. e4 e5 1-0\n").unwrap();
        assert_eq!(games[0].moves.len(), 2);
        let (fen, _) = import_text(START_FEN).unwrap();
        assert_eq!(fen[0].moves.len(), 0);
        assert!(fen[0].initial_fen.contains("rnbqkbnr"));
    }

    #[test]
    fn format_is_inferred_from_extension() {
        assert_eq!(
            GameExportFormat::from_path(Path::new("games.binpack")),
            GameExportFormat::Binpack
        );
        assert_eq!(
            GameExportFormat::from_path(Path::new("games.pgn")),
            GameExportFormat::Pgn
        );
    }
}
