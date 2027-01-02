//! Pictures of positions and games.

use std::fmt::Write;
use std::path::PathBuf;

use resvg::{tiny_skia, usvg};
use serde_json::{Value, json};
use types::{Board, Square};

use super::input::{app_choice, choice, input, tool};
use super::library::named_game;
use super::position::Line;
use super::{Tool, may_write, progress, text_of, write_file};
use crate::app_core::logic;
use crate::app_core::music::Tune;
use crate::app_core::palette::{BoardTheme, Rgba, Theme};
use crate::app_core::pieces::{PieceAssets, PieceSet};
use crate::app_core::settings::AppSettings;
use crate::app_core::share::studio::Look;
use crate::app_core::share::{self, Film, Format, Order, Played, Sound, Tempo};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.board.picture",
        Picture,
        picture,
        "Draw a position in the colours and pieces of the app. SVG is returned as text when no \
         path is given; PNG needs a path.",
    ),
    tool!(
        "app.games.share",
        Share,
        share_game,
        "Write a game as an animated GIF, as a video with sound, or as a picture of its last \
         position, with the names of the players. Videos need ffmpeg.",
    ),
];

app_choice!(BoardTheme, PieceSet, Tune, Tempo);

choice!(PictureFormat {
    Svg = "svg",
    Png = "png",
});

choice!(Bottom {
    White = "white",
    Black = "black",
});

input!(Picture {
    /// Where the game began, as FEN. Default: the first position of a game.
    fen: Option<String>,
    /// The moves played since, in UCI or SAN. The last one is marked.
    moves: Option<Vec<String>>,
    /// The file to write.
    path: Option<PathBuf>,
    /// Format of the picture. Default: by the ending of the path, else svg.
    format: Option<PictureFormat>,
    /// Width and height in pixels, 64 to 4096. Default: 640.
    size: Option<u32>,
    /// The side at the bottom of the board. Default: white.
    bottom: Option<Bottom>,
    /// Colours of the board. Default: the setting of the app.
    theme: Option<BoardTheme>,
    /// Look of the pieces. Default: the setting of the app.
    pieces: Option<PieceSet>,
    /// Replace the file if it exists.
    confirm: Option<bool>,
});

choice!(ShareFormat {
    Gif = "gif",
    Video = "mp4",
    Picture = "png",
});

input!(Share {
    /// Id of a saved game.
    game: Option<String>,
    /// A PGN text with one game.
    pgn: Option<String>,
    /// Where the game began, as FEN. Only with `moves`.
    fen: Option<String>,
    /// The moves of the game, in UCI or SAN.
    moves: Option<Vec<String>>,
    /// The file to write.
    path: PathBuf,
    /// What is made. Default: by the ending of the path, else gif.
    format: Option<ShareFormat>,
    /// How long each move is shown. Default: Normal.
    pace: Option<Tempo>,
    /// Whether the pieces are heard in a video. Default: true.
    sounds: Option<bool>,
    /// The music of a video. Default: none.
    music: Option<Tune>,
    /// The side at the bottom of the board. Default: white.
    bottom: Option<Bottom>,
    /// Colours of the board. Default: the setting of the app.
    theme: Option<BoardTheme>,
    /// Look of the pieces. Default: the setting of the app.
    pieces: Option<PieceSet>,
    /// Replace the file if it exists.
    confirm: Option<bool>,
});

/// Side of a square in the units of the drawing.
const SQUARE: usize = 100;

fn color_text(color: Rgba) -> String {
    let [red, green, blue, _] = color.to_u8();
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// A picture within a picture. Each piece stays a document of its own, as several use the same
/// names for their parts.
fn embedded(svg: &str) -> String {
    svg.bytes()
        .fold("data:image/svg+xml,".to_owned(), |mut text, byte| {
            if byte.is_ascii_alphanumeric() {
                text.push(char::from(byte));
            } else {
                let _ = write!(text, "%{byte:02X}");
            }
            text
        })
}

fn draw(
    board: &Board,
    marked: &[Square],
    white_below: bool,
    theme: BoardTheme,
    pieces: PieceSet,
    size: u32,
) -> String {
    let colors = theme.colors();
    let assets = PieceAssets::load();
    let side = 8 * SQUARE;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" \
         viewBox=\"0 0 {side} {side}\">"
    );
    for index in 0..64 {
        let square = Square::from_index(index);
        let (file, rank) = (index % 8, index / 8);
        let (column, row) = if white_below {
            (file, 7 - rank)
        } else {
            (7 - file, rank)
        };
        let color = match ((file + rank) % 2 == 1, marked.contains(&square)) {
            (true, false) => colors.light,
            (false, false) => colors.dark,
            (true, true) => colors.last_light,
            (false, true) => colors.last_dark,
        };
        let (x, y) = (column * SQUARE, row * SQUARE);
        let _ = write!(
            svg,
            "<rect x=\"{x}\" y=\"{y}\" width=\"{SQUARE}\" height=\"{SQUARE}\" fill=\"{}\"/>",
            color_text(color)
        );
        if let Some((piece, color)) = board.piece_on(square) {
            let _ = write!(
                svg,
                "<image x=\"{x}\" y=\"{y}\" width=\"{SQUARE}\" height=\"{SQUARE}\" href=\"{}\"/>",
                embedded(assets.get_str(pieces, piece, color))
            );
        }
    }
    svg.push_str("</svg>");
    svg
}

fn to_png(svg: &str, size: u32) -> Result<Vec<u8>, String> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .map_err(|error| format!("the picture could not be drawn: {error}"))?;
    let mut drawn = tiny_skia::Pixmap::new(size, size).ok_or("the picture is too large")?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut drawn.as_mut());
    // The board has no transparent places, so the colours are the plain ones.
    let pixels = image::RgbaImage::from_raw(size, size, drawn.take())
        .ok_or("the picture has the wrong size")?;
    let mut png = std::io::Cursor::new(Vec::new());
    pixels
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| format!("the picture could not be written: {error}"))?;
    Ok(png.into_inner())
}

/// The squares of the last move.
fn last_squares(line: &Line) -> Vec<Square> {
    let Some((uci, before)) = line.moves.split_last() else {
        return Vec::new();
    };
    Line::new(Some(line.fen.clone()), before)
        .ok()
        .and_then(|before| mujrim_study::pgn::resolve_uci(&before.board, uci))
        .map(crate::app_core::motion::touched)
        .unwrap_or_default()
}

fn picture(input: Picture) -> Result<Value, String> {
    let line = Line::new(input.fen, &input.moves.unwrap_or_default())?;
    let settings = AppSettings::load();
    let size = input.size.unwrap_or(640).clamp(64, 4_096);
    let by_name = |path: &PathBuf| {
        path.extension()
            .is_some_and(|ending| ending.eq_ignore_ascii_case("png"))
    };
    let format = input.format.unwrap_or(match &input.path {
        Some(path) if by_name(path) => PictureFormat::Png,
        _ => PictureFormat::Svg,
    });
    let svg = draw(
        &line.board,
        &last_squares(&line),
        input.bottom != Some(Bottom::Black),
        input.theme.unwrap_or(settings.board_theme),
        input.pieces.unwrap_or(settings.piece_set),
        size,
    );
    let confirmed = input.confirm.unwrap_or(false);
    let mut answer = match (format, input.path) {
        (PictureFormat::Svg, None) => json!({ "svg": svg }),
        (PictureFormat::Svg, Some(path)) => write_file(&path, svg.as_bytes(), confirmed)?,
        (PictureFormat::Png, Some(path)) => write_file(&path, &to_png(&svg, size)?, confirmed)?,
        (PictureFormat::Png, None) => return Err("field 'path': PNG needs a file".to_owned()),
    };
    answer["size"] = size.into();
    answer["fen"] = line.board.to_fen().into();
    Ok(answer)
}

fn share_game(input: Share) -> Result<Value, String> {
    may_write(&input.path, input.confirm.unwrap_or(false))?;
    let ending = input.path.extension().unwrap_or_default();
    let format = match input.format {
        Some(ShareFormat::Gif) => Format::Gif,
        Some(ShareFormat::Video) => Format::Video,
        Some(ShareFormat::Picture) => Format::Picture,
        None => Format::ALL
            .into_iter()
            .find(|format| ending.eq_ignore_ascii_case(format.extension()))
            .unwrap_or_default(),
    };
    let (line, about) = named_game(input.game, input.pgn, input.fen, input.moves)?;
    let about = about.unwrap_or_default();
    let name = |name: &str, side: &str| match name {
        "" | "?" => side.to_owned(),
        name => logic::saved_player_name(name),
    };
    let film = Film::new(Played {
        white: name(&about.white, "White"),
        black: name(&about.black, "Black"),
        result: about.result,
        verdicts: logic::forced_marks(&line.fen, &line.moves),
        start: line.fen,
        moves: line.moves,
    })?;
    let settings = AppSettings::load();
    let board = input.theme.unwrap_or(settings.board_theme);
    let page = Theme {
        colors: board,
        light: settings.appearance.is_light(settings.last.system_light),
        over_picture: false,
    };
    let order = Order {
        format,
        tempo: input.pace.unwrap_or_default(),
        sound: Sound {
            moves: input.sounds.unwrap_or(true).then_some(settings.sound_theme),
            music: input.music,
        },
        look: Look {
            theme: board,
            pieces: input.pieces.unwrap_or(settings.piece_set),
            ..Look::of(
                &settings,
                page.gui_palette(),
                input.bottom == Some(Bottom::Black),
            )
        },
    };
    let mut told = 0;
    share::make(&film, &order, &input.path, &mut |part| {
        let tenths = (part * 10.0) as u32;
        if tenths > told {
            told = tenths;
            progress(&json!({ "percent": tenths * 10 }));
        }
        true
    })?;
    let bytes = std::fs::metadata(&input.path).map_or(0, |file| file.len());
    Ok(json!({
        "path": text_of(&input.path),
        "bytes": bytes,
        "moves": film.steps.len(),
        "opening": film.opening,
        "ending": film.ending,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::storage;

    fn place(name: &str) -> PathBuf {
        let folder = storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        folder.join(name)
    }

    #[test]
    fn a_picture_has_the_colours_of_the_theme_and_the_pieces() {
        let path = place("board.png");
        let input = json!({ "path": path, "size": 400, "theme": "Classic", "moves": ["e4"] });
        call("app.board.picture", input);
        let drawn = image::open(&path).expect("a picture").to_rgba8();
        assert_eq!(drawn.dimensions(), (400, 400));
        let colors = BoardTheme::Classic.colors();
        // Corners of a8, e2 and e4, and the middle of e8 with the black king.
        let at = |file: u32, row: u32| *drawn.get_pixel(file * 50 + 1, row * 50 + 1);
        assert_eq!(at(0, 0).0, colors.light.to_u8());
        assert_eq!(at(4, 6).0, colors.last_light.to_u8());
        assert_eq!(at(4, 4).0, colors.last_light.to_u8());
        let king = (205..245).any(|x| drawn.get_pixel(x, 25).0[..3].iter().all(|part| *part < 60));
        assert!(king, "no black piece on e8");
    }

    #[test]
    fn the_board_can_be_turned_and_comes_as_text() {
        let fen = "4k3/8/8/8/8/8/8/4K3 w - - 0 1";
        let below = |side: &str| {
            let found = call("app.board.picture", json!({ "fen": fen, "bottom": side }));
            found["svg"].as_str().expect("a picture").to_owned()
        };
        assert_ne!(below("white"), below("black"));
        assert!(refused("app.board.picture", json!({ "format": "png" })).contains("'path'"));
    }

    #[test]
    fn a_game_becomes_a_gif_and_replaces_nothing_unasked() {
        let path = place("game.gif");
        let input = json!({ "path": path, "moves": ["f3", "e5", "g4", "Qh4#"], "pace": "Fast" });
        let made = call("app.games.share", input.clone());
        assert_eq!(made["moves"], 4);
        assert_eq!(made["ending"], "Black wins by checkmate");
        let bytes = std::fs::read(&path).expect("the file");
        assert!(bytes.starts_with(b"GIF89a"));
        assert!(refused("app.games.share", input).contains("exists already"));
    }

    #[test]
    fn a_picture_shows_the_end_of_a_pgn() {
        let path = place("end.png");
        let pgn = "[White \"Ada\"]\n[Black \"Bo\"]\n[Result \"1-0\"]\n\n1. e4 e5 1-0\n";
        let made = call("app.games.share", json!({ "path": path, "pgn": pgn }));
        assert_eq!(made["ending"], "White wins");
        let drawn = image::open(&path).expect("a picture");
        assert_eq!((drawn.width(), drawn.height()), (1_080, 1_350));
    }
}
