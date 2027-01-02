//! Draws a game as it looks on the board of the app, eight squares wide and ten high: the board
//! with a line for each player over and under it.

use std::fmt::Write;

use mujrim_study::seal::{seal, victory};
use resvg::tiny_skia::{
    Color, FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, PixmapRef, Rect,
    Stroke, Transform,
};
use resvg::usvg;
use types::{Board, Piece, Square};

use super::{Film, MANNER, SEAL_GROWS, Step};
use crate::app_core::acclaim;
use crate::app_core::board_art;
use crate::app_core::board_look::{self, BoardLook, CheckMark, MoveMark};
use crate::app_core::fonts::ONEST;
use crate::app_core::motion::{self, MoveSlide, Pose};
use crate::app_core::palette::{BoardTheme, GuiPalette, Rgba, ThemeColors};
use crate::app_core::pieces::{PieceAssets, PieceSet};
use crate::app_core::settings::AppSettings;

/// How the board and what stands around it look.
#[derive(Clone, Debug)]
pub struct Look {
    pub theme: BoardTheme,
    pub board: BoardLook,
    pub pieces: PieceSet,
    pub page: GuiPalette,
    pub coordinates: bool,
    /// Whether Black is at the bottom.
    pub turned: bool,
}

impl Look {
    /// The look of the app. `page` is the theme that its window has now.
    pub fn of(settings: &AppSettings, page: GuiPalette, turned: bool) -> Self {
        Self {
            theme: settings.theme_now(),
            board: settings.board,
            pieces: settings.piece_set,
            page,
            coordinates: settings.show_coords,
            turned,
        }
    }
}

/// Columns and rows of a picture, in squares.
const WIDE: u32 = 8;
const HIGH: u32 = 10;

/// All words of a picture are set in Onest.
struct Onest;

impl usvg::FontResolver for Onest {
    fn select_font(&self, _: &usvg::Font) -> Option<usvg::FontKey> {
        Some(usvg::FontKey(0))
    }

    fn select_fallback(
        &self,
        _: char,
        _: &usvg::Font,
        _: &[usvg::FontKey],
    ) -> Option<usvg::FontKey> {
        None
    }

    fn load(&self, _: usvg::FontKey) -> Option<usvg::FontData> {
        Some(usvg::FontData::new(ONEST, 0))
    }
}

fn read(svg: &str) -> Result<usvg::Tree, usvg::Error> {
    let resolvers = usvg::Resolvers {
        font: &Onest,
        ..usvg::Resolvers::default()
    };
    usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers)
}

fn skia(color: Rgba) -> Color {
    let [r, g, b, a] = color.to_u8();
    Color::from_rgba8(r, g, b, a)
}

fn plain(color: Rgba) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(skia(color));
    paint
}

fn hex(color: Rgba) -> String {
    let [r, g, b, _] = color.to_u8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn drawn(svg: &str, size: u32) -> Result<Pixmap, String> {
    let tree = read(svg).map_err(|error| format!("a picture could not be drawn: {error}"))?;
    let mut picture = Pixmap::new(size, size).ok_or("the picture is too small")?;
    let whole = tree.size();
    let scale = size as f32 / whole.width().max(whole.height());
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut picture.as_mut(),
    );
    Ok(picture)
}

fn escaped(text: &str) -> String {
    text.chars().fold(String::new(), |mut safe, letter| {
        match letter {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            letter if letter.is_control() => safe.push(' '),
            letter => safe.push(letter),
        }
        safe
    })
}

/// A text of at most `most` letters.
fn shortened(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let kept: String = text.chars().take(most - 1).collect();
    format!("{}…", kept.trim_end())
}

/// A piece, a seal or a grain, drawn once for the size in which it is used.
struct Cache {
    pieces: [[Pixmap; 6]; 2],
    /// By the verdicts of the film.
    seals: Vec<(mujrim_study::annotation::MoveAnnotation, Pixmap)>,
    victory: Pixmap,
}

const PIECES: [Piece; 6] = [
    Piece::Pawn,
    Piece::Knight,
    Piece::Bishop,
    Piece::Rook,
    Piece::Queen,
    Piece::King,
];

fn side_index(side: types::Color) -> usize {
    usize::from(side == types::Color::Black)
}

impl Cache {
    fn new(film: &Film, look: &Look, square: u32) -> Result<Self, String> {
        let assets = PieceAssets::load();
        let size = Self::piece_size(look, square);
        let of = |side| -> Result<[Pixmap; 6], String> {
            let all = PIECES
                .iter()
                .map(|piece| drawn(assets.get_str(look.pieces, *piece, side), size))
                .collect::<Result<Vec<_>, _>>()?;
            all.try_into().map_err(|_| "a piece is missing".to_owned())
        };
        let pieces = [of(types::Color::White)?, of(types::Color::Black)?];
        let badge = Self::seal_size(square);
        let mut seals = Vec::new();
        for verdict in film.steps.iter().filter_map(|step| step.verdict) {
            if seals.iter().all(|(known, _)| *known != verdict) {
                let svg = seal(verdict);
                seals.push((verdict, drawn(svg, badge)?));
            }
        }
        Ok(Self {
            pieces,
            seals,
            victory: drawn(victory(), badge)?,
        })
    }

    fn piece_size(look: &Look, square: u32) -> u32 {
        (f64::from(square) * 0.9 * look.board.piece_share()).round() as u32
    }

    fn seal_size(square: u32) -> u32 {
        (f64::from(square) * 0.42).round() as u32
    }
}

/// Draws the moments of one film.
pub struct Studio<'a> {
    film: &'a Film,
    look: Look,
    colors: ThemeColors,
    square: u32,
    cache: Cache,
    /// The bare board with the lines of the players, while the game goes on and when it is over.
    during: Pixmap,
    after: Pixmap,
    /// The same board with every square in the colour that marks the last move.
    lit: Pixmap,
    picture: Pixmap,
}

impl<'a> Studio<'a> {
    /// `square` is the side of a square in pixels.
    pub fn new(film: &'a Film, look: Look, square: u32) -> Result<Self, String> {
        let square = square.clamp(16, 512);
        let (wide, high) = (square * WIDE, square * HIGH);
        let blank = || Pixmap::new(wide, high).ok_or_else(|| "the picture is too large".to_owned());
        let mut studio = Self {
            colors: look.board.colors(look.theme),
            cache: Cache::new(film, &look, square)?,
            film,
            look,
            square,
            during: blank()?,
            after: blank()?,
            lit: blank()?,
            picture: blank()?,
        };
        let (light, dark) = (studio.colors.light, studio.colors.dark);
        studio.during = studio.ground(false, light, dark)?;
        studio.after = studio.ground(true, light, dark)?;
        let (light, dark) = (studio.colors.last_light, studio.colors.last_dark);
        studio.lit = studio.ground(false, light, dark)?;
        Ok(studio)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.picture.width(), self.picture.height())
    }

    /// Everything that stands still: the page, the lines of the players and the squares.
    fn ground(&self, over: bool, light: Rgba, dark: Rgba) -> Result<Pixmap, String> {
        let (wide, high) = (WIDE * 100, HIGH * 100);
        let page = self.look.page;
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {wide} {high}\" \
             width=\"{wide}\" height=\"{high}\" font-family=\"Onest\">\
             <rect width=\"{wide}\" height=\"{high}\" fill=\"{}\"/>",
            hex(page.bg)
        );
        self.players(&mut svg, over);
        for square in Square::ALL {
            let (x, y) = self.corner(square);
            let fill = if is_light(square) { light } else { dark };
            let _ = write!(
                svg,
                "<rect x=\"{}\" y=\"{}\" width=\"100\" height=\"100\" fill=\"{}\"/>",
                x * 100.0,
                y * 100.0,
                hex(fill)
            );
        }
        if self.look.coordinates {
            self.coordinates(&mut svg);
        }
        svg.push_str("</svg>");
        let tree = read(&svg).map_err(|error| format!("the board could not be drawn: {error}"))?;
        let mut ground = Pixmap::new(self.square * WIDE, self.square * HIGH)
            .ok_or("the picture is too large")?;
        let scale = self.square as f32 / 100.0;
        resvg::render(
            &tree,
            Transform::from_scale(scale, scale),
            &mut ground.as_mut(),
        );
        for square in Square::ALL {
            self.grain(&mut ground, square);
        }
        self.material(&mut ground);
        Ok(ground)
    }

    /// The name of each player with the point, the opening and how the game ended.
    fn players(&self, svg: &mut String, over: bool) {
        let page = self.look.page;
        let (first, second) = (hex(page.text_primary), hex(page.text_secondary));
        let film = self.film;
        let ending = if over { &film.ending[..] } else { "" };
        let lines = [
            (self.look.turned, 0.0, &film.opening[..]),
            (!self.look.turned, 900.0, ending),
        ];
        for (white, top, under) in lines {
            let (name, stone, rim) = if white {
                (&film.white, "#f4f4f2", "#8a8a86")
            } else {
                (&film.black, "#1b1b1b", "#8a8a86")
            };
            let middle = top + 50.0;
            let baseline = if under.is_empty() {
                middle + 11.0
            } else {
                middle - 6.0
            };
            let _ = write!(
                svg,
                "<circle cx=\"44\" cy=\"{middle}\" r=\"17\" fill=\"{stone}\" stroke=\"{rim}\" \
                 stroke-width=\"2\"/>\
                 <text x=\"80\" y=\"{baseline}\" font-size=\"31\" font-weight=\"600\" \
                 fill=\"{first}\">{}</text>",
                escaped(&shortened(name, 28))
            );
            if !under.is_empty() {
                let _ = write!(
                    svg,
                    "<text x=\"80\" y=\"{}\" font-size=\"20\" fill=\"{second}\">{}</text>",
                    middle + 25.0,
                    escaped(&shortened(under, 52))
                );
            }
            if let Some(points) = film.points.filter(|_| over) {
                let point = points[usize::from(!white)];
                let _ = write!(
                    svg,
                    "<text x=\"764\" y=\"{}\" font-size=\"42\" font-weight=\"600\" \
                     text-anchor=\"end\" fill=\"{first}\">{point}</text>",
                    middle + 15.0
                );
            }
        }
    }

    fn coordinates(&self, svg: &mut String) {
        for square in Square::ALL {
            let (x, y) = self.corner(square);
            let fill = hex(self.colors.coord_color(is_light(square)));
            let mut letter = |x: f64, y: f64, text: char| {
                let _ = write!(
                    svg,
                    "<text x=\"{x}\" y=\"{y}\" font-size=\"17\" font-weight=\"600\" \
                     text-anchor=\"middle\" fill=\"{fill}\">{text}</text>"
                );
            };
            if x == 0.0 {
                let rank = char::from(b'1' + square.rank());
                letter(10.0, y * 100.0 + 20.0, rank);
            }
            if y == 8.0 {
                let file = char::from(b'a' + square.file());
                letter(x * 100.0 + 90.0, y * 100.0 + 94.0, file);
            }
        }
    }

    /// The upper left corner of a square in the picture, in squares.
    fn corner(&self, square: Square) -> (f64, f64) {
        let (row, col) = self.place(square);
        (col, row + 1.0)
    }

    /// Row and column on the board as it is shown.
    fn place(&self, square: Square) -> (f64, f64) {
        let (file, rank) = (f64::from(square.file()), f64::from(square.rank()));
        if self.look.turned {
            (rank, 7.0 - file)
        } else {
            (7.0 - rank, file)
        }
    }

    fn rect(&self, square: Square) -> Option<Rect> {
        let (x, y) = self.corner(square);
        let side = self.square as f32;
        Rect::from_xywh(x as f32 * side, y as f32 * side, side, side)
    }

    /// The material of the whole board, which begins one square below the upper edge.
    fn material(&self, picture: &mut Pixmap) {
        let side = self.square * 8;
        let art = board_art::use_material(self.look.board.material);
        let Some(art) = art.as_ref().map(|art| art.for_side(f64::from(side))) else {
            return;
        };
        let Some(pixels) = PixmapRef::from_bytes(&art.pixels, art.wide, art.high) else {
            return;
        };
        let scale = side as f32 / art.wide as f32;
        let soft = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        let place = Transform::from_scale(scale, scale).post_translate(0.0, self.square as f32);
        picture.draw_pixmap(0, 0, pixels, &soft, place, None);
    }

    fn grain(&self, picture: &mut Pixmap, square: Square) {
        let light = is_light(square);
        let grain = board_look::grain(self.look.board.material, light);
        let Some(grain) = grain.and_then(|svg| drawn(svg, self.square).ok()) else {
            return;
        };
        let (x, y) = self.corner(square);
        let at = |squares: f64| (squares * f64::from(self.square)) as i32;
        picture.draw_pixmap(
            at(x),
            at(y),
            grain.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }

    /// A picture that stands on a square of the board, `side` squares wide, at a place in rows
    /// and columns.
    fn stand(&mut self, what: impl Fn(&Cache) -> Option<&Pixmap>, at: (f64, f64), pose: Pose) {
        let Some(image) = what(&self.cache) else {
            return;
        };
        if pose.alpha <= 0.004 || pose.scale.0 <= 0.01 {
            return;
        }
        let side = f64::from(self.square);
        let center = (
            (at.1 + 0.5 + pose.at.0) * side,
            (at.0 + 1.5 + pose.at.1) * side,
        );
        let half = f64::from(image.width()) / 2.0;
        let still = pose.turn == 0.0 && pose.scale == (1.0, 1.0);
        let corner = |middle: f64| {
            let corner = middle - half;
            if still { corner.round() } else { corner }
        };
        let place = if still {
            Transform::from_translate(corner(center.0) as f32, corner(center.1) as f32)
        } else {
            Transform::from_translate(center.0 as f32, center.1 as f32)
                .pre_concat(Transform::from_rotate(pose.turn.to_degrees() as f32))
                .pre_scale(pose.scale.0 as f32, pose.scale.1 as f32)
                .pre_translate(-half as f32, -half as f32)
        };
        let paint = PixmapPaint {
            opacity: pose.alpha.clamp(0.0, 1.0) as f32,
            quality: if still {
                FilterQuality::Nearest
            } else {
                FilterQuality::Bilinear
            },
            ..PixmapPaint::default()
        };
        self.picture
            .draw_pixmap(0, 0, image.as_ref(), &paint, place, None);
    }

    fn piece(&mut self, (piece, side): (Piece, types::Color), at: (f64, f64), pose: Pose) {
        let kind = PIECES.iter().position(|other| *other == piece);
        self.stand(|cache| cache.pieces[side_index(side)].get(kind?), at, pose);
    }

    /// Marks a square of the last move in the way of the board.
    fn mark(&mut self, square: Square) {
        let Some(rect) = self.rect(square) else {
            return;
        };
        if self.look.board.last_move == MoveMark::Filled {
            self.light_up(square);
            return;
        }
        let fill = if is_light(square) {
            self.colors.last_light
        } else {
            self.colors.last_dark
        };
        let wide = (self.square as f32 * 0.055).round().max(2.0);
        if let Some(inner) = rect.inset(wide * 0.5, wide * 0.5) {
            let stroke = Stroke {
                width: wide,
                ..Stroke::default()
            };
            let path = PathBuilder::from_rect(inner);
            self.picture
                .stroke_path(&path, &plain(fill), &stroke, Transform::identity(), None);
        }
    }

    /// Takes a square from the board on which all are marked.
    fn light_up(&mut self, square: Square) {
        let (x, y) = self.corner(square);
        let side = self.square as usize;
        let line = self.picture.width() as usize * 4;
        let begins = (y as usize * side) * line + x as usize * side * 4;
        for row in 0..side {
            let from = begins + row * line;
            let part = from..from + side * 4;
            self.picture.data_mut()[part.clone()].copy_from_slice(&self.lit.data()[part]);
        }
    }

    fn check(&mut self, square: Square, strength: f64) {
        let Some(rect) = self.rect(square) else {
            return;
        };
        let side = self.square as f32;
        let red = |alpha: f64| {
            let mut paint = Paint::default();
            paint.set_color_rgba8(214, 40, 40, (alpha * strength) as u8);
            paint
        };
        let center = (rect.left() + side / 2.0, rect.top() + side / 2.0);
        match self.look.board.check {
            CheckMark::Filled => {
                self.picture
                    .fill_rect(rect, &red(170.0), Transform::identity(), None);
            }
            CheckMark::Ring => {
                let ring = PathBuilder::from_circle(center.0, center.1, side * 0.45);
                if let Some(ring) = ring {
                    let stroke = Stroke {
                        width: (side * 0.07).max(2.0),
                        ..Stroke::default()
                    };
                    self.picture.stroke_path(
                        &ring,
                        &red(235.0),
                        &stroke,
                        Transform::identity(),
                        None,
                    );
                }
            }
            CheckMark::Glow => {
                self.picture
                    .fill_rect(rect, &red(90.0), Transform::identity(), None);
                for (radius, alpha) in [(0.48, 50.0), (0.40, 60.0), (0.30, 80.0)] {
                    let round = PathBuilder::from_circle(center.0, center.1, side * radius);
                    if let Some(round) = round {
                        self.picture.fill_path(
                            &round,
                            &red(alpha),
                            FillRule::Winding,
                            Transform::identity(),
                            None,
                        );
                    }
                }
            }
        }
    }

    /// Writes the move into the line of the lower player.
    fn write_move(&mut self, label: &str) -> Result<(), String> {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 300 100\" width=\"300\" \
             height=\"100\" font-family=\"Onest\"><text x=\"264\" y=\"60\" font-size=\"27\" \
             font-weight=\"600\" text-anchor=\"end\" fill=\"{}\">{}</text></svg>",
            hex(self.look.page.text_secondary),
            escaped(label)
        );
        let tree = read(&svg).map_err(|error| format!("a move could not be written: {error}"))?;
        let scale = self.square as f32 / 100.0;
        let place = Transform::from_translate(5.0 * self.square as f32, 9.0 * self.square as f32)
            .pre_scale(scale, scale);
        resvg::render(&tree, place, &mut self.picture.as_mut());
        Ok(())
    }

    /// The film after `ply` moves, `millis` after the last of them began.
    pub fn show(&mut self, ply: usize, millis: f64) -> Result<&Pixmap, String> {
        let film = self.film;
        let step = ply.checked_sub(1).and_then(|index| film.steps.get(index));
        let last = ply >= film.steps.len();
        let over = last && step.is_none_or(|step| millis >= step.lasts());
        let ground = if over { &self.after } else { &self.during };
        self.picture.data_mut().copy_from_slice(ground.data());
        let Some(step) = step else {
            self.pieces(&film.start, |_| false);
            return Ok(&self.picture);
        };
        self.step(step, millis);
        if !(over && film.points.is_some()) {
            self.write_move(&step.label)?;
        }
        Ok(&self.picture)
    }

    fn pieces(&mut self, board: &Board, elsewhere: impl Fn(Square) -> bool) {
        for square in Square::ALL {
            if let Some(who) = board.piece_on(square).filter(|_| !elsewhere(square)) {
                self.piece(who, self.place(square), Pose::REST);
            }
        }
    }

    fn step(&mut self, step: &Step, millis: f64) {
        let slide = step.slide;
        let moment = slide.moment(MANNER, millis);
        let arrives = step.arrives();
        for square in [slide.from, slide.to] {
            self.mark(square);
        }
        if let Some(king) = slide.checked.filter(|_| moment.landed.is_some()) {
            self.check(king, ((millis - arrives) / 120.0).clamp(0.0, 1.0));
        }
        let fallen = slide.checked.filter(|_| slide.mate);
        self.pieces(&step.board, |square| {
            square == slide.to || slide.rook_to == Some(square) || fallen == Some(square)
        });
        if let Some(taken) = slide.taken.filter(|_| moment.gone < 1.0) {
            let at = self.place(taken.square);
            self.piece((taken.piece, taken.color), at, Pose::REST);
        }
        // What an explosion takes along is there until the piece arrives.
        for gone in slide.blown.into_iter().flatten().skip(1) {
            if moment.landed.is_none() {
                self.piece(
                    (gone.piece, gone.color),
                    self.place(gone.square),
                    Pose::REST,
                );
            }
        }
        if let Some((from, to)) = slide.rook_from.zip(slide.rook_to) {
            let way = (self.place(from), self.place(to));
            self.fly((Piece::Rook, slide.color), false, moment.travel, way);
        }
        if let Some(king) = fallen {
            let pose = motion::falling(moment.fallen, self.falls_leftwards(king, slide.to));
            let who = (Piece::King, slide.color.opponent());
            self.piece(who, self.place(king), pose);
        }
        self.mover(&slide, &moment);
        if let Some(verdict) = step.verdict {
            let grown = acclaim::popped(millis - arrives);
            let find = |cache: &Cache| -> Option<usize> {
                cache.seals.iter().position(|(known, _)| *known == verdict)
            };
            if let Some(index) = find(&self.cache) {
                self.badge(|cache| Some(&cache.seals[index].1), slide.to, grown);
            }
        }
        if fallen.is_some() {
            let since = millis - arrives - acclaim::KING_HITS - 600.0;
            if let Some(winner) = step.board.find_king(slide.color) {
                self.badge(|cache| Some(&cache.victory), winner, acclaim::popped(since));
            }
        }
    }

    fn mover(&mut self, slide: &MoveSlide, moment: &motion::Moment) {
        let (from, to) = (self.place(slide.from), self.place(slide.to));
        let Some(landed) = moment.landed else {
            let who = (slide.piece, slide.color);
            return self.fly(who, slide.strikes(), moment.travel, (from, to));
        };
        if slide.explodes() {
            return;
        }
        let piece = slide.promoted.unwrap_or(slide.piece);
        let pose = motion::landing(slide, MANNER.piece, landed);
        self.piece((piece, slide.color), to, pose);
    }

    fn fly(
        &mut self,
        who: (Piece, types::Color),
        strikes: bool,
        travel: f64,
        (from, to): ((f64, f64), (f64, f64)),
    ) {
        let flight = motion::piece_flight(MANNER.piece, strikes, travel, from, to);
        let pose = Pose {
            at: (0.0, -0.12 * flight.lift),
            scale: (flight.scale, flight.scale),
            turn: flight.turn,
            alpha: 1.0,
        };
        self.piece(who, (flight.row, flight.col), pose);
    }

    /// A mated king falls away from the piece that mates it, and not off the board.
    fn falls_leftwards(&self, king: Square, mates: Square) -> bool {
        let (king, mates) = (self.place(king).1, self.place(mates).1);
        king < mates && king > 0.0 || king >= 7.0
    }

    /// A seal at the upper right corner of a square, inside the picture.
    fn badge(&mut self, what: impl Fn(&Cache) -> Option<&Pixmap>, square: Square, grown: f64) {
        if grown <= 0.0 {
            return;
        }
        let (row, col) = self.place(square);
        let pose = Pose {
            at: (if col >= 7.0 { 0.28 } else { 0.40 }, -0.36),
            scale: (grown, grown),
            turn: 0.0,
            alpha: grown.min(1.0),
        };
        self.stand(what, (row, col), pose);
    }

    /// The end of the film as a PNG picture.
    pub fn portrait(&mut self) -> Result<Vec<u8>, String> {
        let ply = self.film.steps.len();
        let stands = self.film.steps.last().map_or(0.0, Step::lasts) + SEAL_GROWS;
        let pixels = self.show(ply, stands)?;
        pixels
            .encode_png()
            .map_err(|error| format!("the picture could not be written: {error}"))
    }
}

fn is_light(square: Square) -> bool {
    (square.file() + square.rank()) % 2 == 1
}

#[cfg(test)]
pub mod tests {
    use super::super::tests::fools_mate;
    use super::*;
    use crate::app_core::board_look::Material;
    use crate::app_core::palette::Theme;

    pub fn look() -> Look {
        Look::of(
            &AppSettings::default(),
            Theme {
                colors: BoardTheme::Classic,
                light: false,
                over_picture: false,
            }
            .gui_palette(),
            false,
        )
    }

    fn film() -> Film {
        Film::new(fools_mate()).expect("a game")
    }

    fn at(picture: &Pixmap, x: f64, y: f64, square: u32) -> [u8; 3] {
        let place = |squares: f64| (squares * f64::from(square)) as u32;
        let pixel = picture.pixel(place(x), place(y)).expect("inside");
        [pixel.red(), pixel.green(), pixel.blue()]
    }

    const SQUARE: u32 = 40;

    #[test]
    fn pieces_stand_where_the_game_has_them() {
        let film = film();
        let mut studio = Studio::new(&film, look(), SQUARE).expect("a studio");
        assert_eq!(studio.size(), (320, 400));
        let colors = studio.colors;
        let plain = |color: Rgba| {
            let [r, g, b, _] = color.to_u8();
            [r, g, b]
        };
        let start = studio.show(0, 0.0).expect("a picture").clone();
        // e5 is empty and dark at first, then marked with a pawn on it.
        assert_eq!(at(&start, 4.5, 4.5, SQUARE), plain(colors.dark));
        let later = studio.show(2, 5_000.0).expect("a picture").clone();
        assert!(at(&later, 4.5, 4.5, SQUARE).iter().all(|part| *part < 90));
        assert_eq!(at(&later, 4.05, 4.05, SQUARE), plain(colors.last_dark));
        assert_eq!(at(&later, 4.05, 2.05, SQUARE), plain(colors.last_dark));
    }

    #[test]
    fn a_piece_is_under_way_before_it_stands() {
        let film = film();
        let mut studio = Studio::new(&film, look(), SQUARE).expect("a studio");
        let mut seen = std::collections::HashSet::new();
        for millis in [0.0, 60.0, 120.0, 5_000.0] {
            seen.insert(studio.show(4, millis).expect("a picture").data().to_vec());
        }
        assert_eq!(seen.len(), 4);
    }

    #[test]
    fn a_turned_board_has_black_below() {
        let film = film();
        let turned = Look {
            turned: true,
            coordinates: false,
            ..look()
        };
        let mut studio = Studio::new(&film, turned, SQUARE).expect("a studio");
        let picture = studio.show(0, 0.0).expect("a picture");
        // The back rows are the second and the ninth of the picture.
        let dark = |row: u32| {
            let pixels =
                (0..320).flat_map(|x| (row * SQUARE..(row + 1) * SQUARE).map(move |y| (x, y)));
            pixels
                .filter_map(|(x, y)| picture.pixel(x, y))
                .filter(|pixel| pixel.red() < 60 && pixel.blue() < 60)
                .count()
        };
        assert!(dark(8) > 2 * dark(1), "{} and {}", dark(8), dark(1));
    }

    #[test]
    fn the_result_is_told_only_at_the_end() {
        let film = film();
        let mut studio = Studio::new(&film, look(), SQUARE).expect("a studio");
        let point = |studio: &mut Studio<'_>, ply, millis| {
            let picture = studio.show(ply, millis).expect("a picture");
            let side = SQUARE as usize;
            let top = &picture.data()[..side * side * WIDE as usize * 4];
            top.to_vec()
        };
        let before = point(&mut studio, 3, 5_000.0);
        let during = point(&mut studio, 4, 100.0);
        let after = point(&mut studio, 4, 9_000.0);
        assert_eq!(before, during);
        assert_ne!(before, after);
    }

    #[test]
    fn every_material_and_mark_can_be_drawn() {
        let film = film();
        for material in Material::ALL {
            for last_move in [MoveMark::Filled, MoveMark::Outline, MoveMark::Corners] {
                for check in [CheckMark::Glow, CheckMark::Filled, CheckMark::Ring] {
                    let mut look = look();
                    look.board.material = *material;
                    look.board.last_move = last_move;
                    look.board.check = check;
                    let mut studio = Studio::new(&film, look, 16).expect("a studio");
                    let png = studio.portrait().expect("a picture");
                    assert!(png.starts_with(b"\x89PNG"));
                }
            }
        }
    }

    #[test]
    fn names_of_any_kind_are_written() {
        assert_eq!(escaped("A & <B>\n"), "A &amp; &lt;B&gt; ");
        assert_eq!(shortened("short", 5), "short");
        assert_eq!(shortened("a long name", 7), "a long…");
    }
}
