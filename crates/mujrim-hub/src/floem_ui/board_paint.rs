//! What a board looks like: squares, coordinates, pieces, arrows and marks.

use std::cell::RefCell;
use std::collections::HashMap;

use floem::context::PaintCx;
use floem::kurbo::{BezPath, Circle, Point, Rect, RoundedRect, Size, Stroke, Vec2};
use floem::prelude::*;
use floem::text::{Attrs, AttrsList, FamilyOwned, FontWeight, TextLayout};
use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::board_marks::{ArrowRole, BoardArrow, MarkColor};
use mujrim_study::seal::{self, seal, victory};
use mujrim_study::threats::ThreatMark;
use types::{Board, Piece, Square};

use crate::app_core::acclaim::{self, Honour};
use crate::app_core::arrows::{
    self, ArrowAppearance, ArrowColor, ArrowShape, ArrowSize, BADGE_RADIUS,
};
use crate::app_core::audio::SfxKind;
use crate::app_core::board_art;
use crate::app_core::board_look::{
    self, BoardLook, CheckMark, Ground, MoveHints, MoveMark, PiecesShown,
};
use crate::app_core::game::{self, GameState};
use crate::app_core::layout::{self, BoardGeom};
use crate::app_core::logic;
use crate::app_core::motion::{self, Arrange, Manner, Motion, MoveSlide, Pose, Running, Taken};
use crate::app_core::palette::{BoardTheme, Rgba, Theme, ThemeColors};
use crate::app_core::pieces::PieceSet;
use crate::app_core::player_lists::NamedArrow;
use crate::app_core::remains::{self, Cut, Light, LightShape};
use crate::app_core::settings::{AppSettings, CaptureAnimStyle, CoordPosition};

use super::music;
use super::state::{AppHandles, AppState};
use super::svg_cache::{self, Posed};
use super::{engine, theme};

/// The pieces a pawn can become, the likeliest first.
/// The rounding of a board's corners.
const CORNER: f64 = 6.0;

pub fn square_display(square: Square, flipped: bool) -> (usize, usize) {
    let (file, rank) = (usize::from(square.file()), usize::from(square.rank()));
    if flipped {
        (rank, 7 - file)
    } else {
        (7 - rank, file)
    }
}

/// The square of the promotion choice in which `piece` stands: a column that begins where the
/// pawn arrives.
pub fn promotion_cell(target: Square, flipped: bool, index: usize) -> (usize, usize) {
    let (row, col) = square_display(target, flipped);
    (if row == 0 { index } else { row - index }, col)
}

/// The place of the board in its view.
pub fn geometry(size: Size, settings: &AppSettings) -> BoardGeom {
    let outside = settings.show_coords && settings.coord_position == CoordPosition::Outside;
    let gutter = if outside {
        layout::COORD_GUTTER_PX
    } else {
        0.0
    };
    layout::framed_geom(
        (size.width, size.height),
        settings.board.frame.px(),
        gutter,
        settings.board.board_share(),
    )
}

fn color(value: Rgba) -> Color {
    theme::rgba(value)
}

struct Painter<'a, 'cx> {
    cx: &'a mut PaintCx<'cx>,
    geom: BoardGeom,
    flipped: bool,
    colors: ThemeColors,
    look: BoardLook,
    handles: &'a AppHandles,
    set: PieceSet,
}

impl Painter<'_, '_> {
    fn cell(&self, row: f64, col: f64) -> Rect {
        let square = self.geom.square();
        let corner = Point::new(
            self.geom.origin_x + col * square,
            self.geom.origin_y + row * square,
        );
        Rect::from_origin_size(corner, Size::new(square, square))
    }

    fn rect(&self, square: Square) -> Rect {
        let (row, col) = square_display(square, self.flipped);
        self.cell(row as f64, col as f64)
    }

    fn whole(&self) -> Rect {
        let corner = Point::new(self.geom.origin_x, self.geom.origin_y);
        Rect::from_origin_size(corner, Size::new(self.geom.side, self.geom.side))
    }

    fn is_light(square: Square) -> bool {
        (square.file() + square.rank()) % 2 == 1
    }

    /// The bare squares. `tint` gives some of them another colour.
    fn squares(&mut self, tint: impl Fn(Square, bool) -> Option<Rgba>) {
        let whole = self.whole();
        let density = self.look.square_density();
        let solid = density >= 1.0;
        if solid {
            // The dark colour lies under everything, so no gap shows between squares.
            self.cx.fill(&whole, color(self.colors.dark), 0.0);
        } else if self.look.ground == Ground::Own
            && let Some(picture) = board_art::ground()
        {
            svg_cache::draw_texture(self.cx, &picture, whole);
        }
        for square in Square::ALL {
            let light = Self::is_light(square);
            let fill = tint(square, light)
                .or(light.then_some(self.colors.light))
                .or((!solid).then_some(self.colors.dark));
            if let Some(fill) = fill {
                let rect = self.rect(square);
                let fill = color(fill).multiply_alpha(density);
                self.cx.fill(&rect, fill, 0.0);
            }
            if let Some(grain) = board_look::grain(self.look.material, light) {
                svg_cache::draw(self.cx, grain, self.rect(square));
            }
        }
        if let Some(picture) = board_art::made(self.look.material, whole.width()) {
            svg_cache::draw_texture(self.cx, &picture, whole);
        }
    }

    /// The corners of the board. A frame leaves them almost square.
    fn outline(&self) -> RoundedRect {
        let round = if !self.look.round_corners {
            0.0
        } else if self.look.frame.px() > 0.0 {
            2.0
        } else {
            CORNER
        };
        RoundedRect::from_rect(self.whole(), round)
    }

    fn frame(&mut self, theme: BoardTheme) {
        let wide = self.look.frame.px();
        if wide <= 0.0 {
            return;
        }
        let (fill, light) = self.look.frame_colors(theme);
        let round = if self.look.round_corners {
            wide.mul_add(0.3, 3.0)
        } else {
            0.0
        };
        let outer = RoundedRect::from_rect(self.whole().inflate(wide, wide), round);
        let under = RoundedRect::from_rect(
            self.whole().inflate(wide, wide) + Vec2::new(0.0, 2.0),
            round,
        );
        self.cx.fill(&under, Color::from_rgba8(0, 0, 0, 90), 4.0);
        self.cx.fill(&outer, color(fill), 0.0);
        let shine = RoundedRect::from_rect(
            self.whole().inflate(wide - 0.5, wide - 0.5),
            (round - 0.5).max(0.0),
        );
        let line = Stroke::new(1.0);
        self.cx
            .stroke(&shine, color(light).multiply_alpha(0.28), &line);
        let inner = self.whole().inflate(0.5, 0.5);
        self.cx
            .stroke(&inner, Color::from_rgba8(0, 0, 0, 120), &line);
    }

    /// Marks squares of a move whose colour does not fill them.
    /// How thick the lines around a square are.
    fn line_of(rect: Rect) -> f64 {
        (rect.width() * 0.055).round().max(2.0)
    }

    /// A line around a square, inside its edges.
    fn ring(&mut self, square: Square, tint: Rgba) {
        let rect = self.rect(square);
        let wide = Self::line_of(rect);
        let inner = rect.inset(-wide * 0.5);
        self.cx.stroke(&inner, color(tint), &Stroke::new(wide));
    }

    fn mark(&mut self, square: Square, fill: Rgba) {
        let rect = self.rect(square);
        let wide = Self::line_of(rect);
        match self.look.last_move {
            MoveMark::Filled => self.cx.fill(&rect, color(fill), 0.0),
            MoveMark::Outline => self.ring(square, fill),
            MoveMark::Corners => {
                let long = (rect.width() * 0.26).round();
                for (x, to_right) in [(rect.x0, 1.0), (rect.x1, -1.0)] {
                    for (y, down) in [(rect.y0, 1.0), (rect.y1, -1.0)] {
                        let corner = Point::new(x, y);
                        for (w, h) in [(long, wide), (wide, long)] {
                            let arm = Rect::from_points(
                                corner,
                                corner + Vec2::new(w * to_right, h * down),
                            );
                            self.cx.fill(&arm, color(fill), 0.0);
                        }
                    }
                }
            }
        }
    }

    /// The colour that marks a square of the last move in its present style.
    fn mark_color(&self, light: bool) -> Rgba {
        let (plain, filled) = if light {
            (self.colors.light, self.colors.last_light)
        } else {
            (self.colors.dark, self.colors.last_dark)
        };
        match self.look.last_move {
            MoveMark::Filled => filled,
            // A thin line has to say it louder than a whole square.
            _ => {
                let more = |from: f32, to: f32| (to + (to - from) * 0.7).clamp(0.0, 1.0);
                Rgba::rgb(
                    more(plain.r, filled.r),
                    more(plain.g, filled.g),
                    more(plain.b, filled.b),
                )
            }
        }
    }

    fn premoved(&mut self, square: Square) {
        let rect = self.rect(square);
        let fill = self.look.premove_color();
        self.cx.fill(&rect, color(Rgba { a: 0.62, ..fill }), 0.0);
    }

    fn check(&mut self, square: Square) {
        let rect = self.rect(square);
        let square = rect.width();
        match self.look.check {
            CheckMark::Glow => {}
            CheckMark::Filled => {
                self.cx
                    .fill(&rect, Color::from_rgba8(214, 40, 40, 170), 0.0);
                return;
            }
            CheckMark::Ring => {
                let line = Stroke::new((square * 0.07).round().max(2.0));
                let ring = Circle::new(rect.center(), square * 0.45);
                self.cx
                    .stroke(&ring, Color::from_rgba8(214, 40, 40, 235), &line);
                return;
            }
        }
        for (part, alpha) in [(0.50, 44), (0.42, 60), (0.34, 80)] {
            let glow = Rect::from_center_size(
                rect.center(),
                Size::new(square * part * 1.6, square * part * 1.6),
            );
            let glow = glow.intersect(rect);
            self.cx.fill(
                &RoundedRect::from_rect(glow, square * 0.3),
                Color::from_rgba8(214, 40, 40, alpha),
                square * 0.12,
            );
        }
        self.cx.fill(&rect, Color::from_rgba8(214, 40, 40, 70), 0.0);
    }

    fn coordinates(&mut self, settings: &AppSettings, theme: Theme) {
        if !settings.show_coords {
            return;
        }
        if settings.coord_position == CoordPosition::EverySquare {
            return self.names();
        }
        let outside = settings.coord_position == CoordPosition::Outside;
        let size = if outside {
            11.0
        } else {
            layout::coord_size(self.geom.square())
        };
        // A wide frame has room for them.
        let faint = if settings.board.frame.px() >= layout::COORD_GUTTER_PX {
            settings.board.frame_colors(settings.theme_now()).1
        } else {
            theme::palette(theme).text_secondary
        };
        for label in layout::coord_labels(self.geom, self.flipped, outside) {
            let fill = if outside {
                faint
            } else {
                self.colors.coord_color(label.on_light)
            };
            let center = Point::new(label.x, label.y);
            text(self.cx, label.text, center, size, fill);
        }
    }

    /// The name of every square in its lower left corner.
    fn names(&mut self) {
        let size = (self.geom.square() * 0.15).clamp(8.0, 16.0);
        for square in Square::ALL {
            let rect = self.rect(square);
            let fill = self.colors.coord_color(Self::is_light(square));
            let center = Point::new(rect.x0 + size * 0.95, rect.y1 - size * 0.75);
            text(self.cx, square, center, size, fill);
        }
    }

    fn piece(&mut self, piece: Piece, side: types::Color, rect: Rect, strength: f64) {
        match self.look.pieces {
            PiecesShown::All => {
                let svg = self.handles.assets.get_str(self.set, piece, side);
                let rect = piece_rect(rect, self.look.piece_share());
                svg_cache::draw_faded(self.cx, svg, rect, strength);
            }
            PiecesShown::Discs => self.disc(side, rect.center(), 1.0, strength),
            PiecesShown::Hidden => {}
        }
    }

    /// Says that a piece is here and whose it is, and not which one.
    fn disc(&mut self, side: types::Color, center: Point, size: f64, strength: f64) {
        let (face, edge) = match side {
            types::Color::White => (Rgba::rgb(0.96, 0.95, 0.92), Rgba::rgb(0.45, 0.44, 0.42)),
            types::Color::Black => (Rgba::rgb(0.17, 0.17, 0.18), Rgba::rgb(0.62, 0.62, 0.64)),
        };
        let strength = strength.clamp(0.0, 1.0) as f32;
        let square = self.geom.square();
        let disc = Circle::new(center, square * 0.24 * size * self.look.piece_share());
        self.cx
            .fill(&disc, color(face).multiply_alpha(strength), 0.0);
        let line = Stroke::new((square * 0.03).max(1.0));
        self.cx
            .stroke(&disc, color(edge).multiply_alpha(strength), &line);
    }

    /// A piece in motion. `cell` is the square that it belongs to.
    fn posed(
        &mut self,
        (piece, side): (Piece, types::Color),
        cell: Rect,
        pose: Pose,
        ink: Option<Color>,
    ) {
        if pose == Pose::REST && ink.is_none() {
            return self.piece(piece, side, cell, 1.0);
        }
        let center = cell.center() + Vec2::from(pose.at) * self.geom.square();
        match self.look.pieces {
            PiecesShown::All => {}
            PiecesShown::Hidden => return,
            PiecesShown::Discs => {
                if ink.is_none() {
                    self.disc(side, center, pose.scale.0.min(pose.scale.1), pose.alpha);
                }
                return;
            }
        }
        let svg = self.handles.assets.get_str(self.set, piece, side);
        let drawn = self.drawn();
        let posed = Posed {
            center,
            size: Size::new(drawn.width * pose.scale.0, drawn.height * pose.scale.1),
            drawn,
            turn: pose.turn,
            alpha: pose.alpha,
            ink,
        };
        svg_cache::draw_posed(self.cx, svg, &posed);
    }

    /// The size of a piece that stands on its square.
    fn drawn(&self) -> Size {
        piece_rect(self.cell(0.0, 0.0), self.look.piece_share()).size()
    }

    fn shadow(&mut self, cell: Rect, lift: f64) {
        if lift > 0.02 {
            let width = cell.width() * 0.56;
            let under = cell.center() + (0.0, cell.width() * (0.30 + 0.12 * lift));
            let shadow = Rect::from_center_size(under, Size::new(width, width * 0.34));
            self.cx.fill(
                &RoundedRect::from_rect(shadow, width * 0.17),
                Color::from_rgba8(0, 0, 0, (90.0 * lift) as u8),
                cell.width() * 0.07,
            );
        }
    }

    fn place_of(&self, square: Square, flipped: bool) -> (f64, f64) {
        let (row, col) = square_display(square, flipped);
        (row as f64, col as f64)
    }

    fn slide(
        &mut self,
        slide: &MoveSlide,
        millis: f64,
        manner: Manner,
        settings: &AppSettings,
        honoured: bool,
    ) {
        let moment = slide.moment(manner, millis);
        let (from, to) = (
            self.place_of(slide.from, self.flipped),
            self.place_of(slide.to, self.flipped),
        );
        if let Some((rook_from, rook_to)) = slide.rook_from.zip(slide.rook_to) {
            let way = (
                self.place_of(rook_from, self.flipped),
                self.place_of(rook_to, self.flipped),
            );
            self.fly(
                (Piece::Rook, slide.color),
                manner,
                false,
                moment.travel,
                way,
            );
        }
        if let Some(king) = slide.checked {
            self.king(king, slide, &moment);
        }
        if moment.travel < 1.0 && slide.leaps.is_none() {
            self.trail(from, to, &moment, manner, slide.strikes());
        }
        self.remains(slide, &moment, settings);
        // What sets off an explosion breaks when it touches, and not when it has come to rest.
        if slide.explodes() && moment.gone > 0.0 {
            return;
        }
        let mover = (slide.piece, slide.color);
        let Some(landed) = moment.landed else {
            let way = (from, to);
            if slide.leaps.is_some() {
                return self.leap(mover, moment.travel, way);
            }
            return self.fly(mover, manner, slide.strikes(), moment.travel, way);
        };
        if honoured {
            return;
        }
        let cell = self.cell(to.0, to.1);
        let pose = motion::landing(slide, manner.piece, landed);
        match slide.promoted {
            Some(new) if moment.promoted < 1.0 => self.promote(slide, new, cell, moment.promoted),
            Some(new) => self.posed((new, slide.color), cell, pose, None),
            None => self.posed(mover, cell, pose, None),
        }
    }

    fn fly(
        &mut self,
        who: (Piece, types::Color),
        manner: Manner,
        strikes: bool,
        travel: f64,
        (from, to): ((f64, f64), (f64, f64)),
    ) {
        let flight = motion::piece_flight(manner.piece, strikes, travel, from, to);
        if flight.scale < 0.03 {
            return;
        }
        let cell = self.cell(flight.row, flight.col);
        self.shadow(cell, flight.lift);
        let pose = Pose {
            at: (0.0, -0.12 * flight.lift),
            scale: (flight.scale, flight.scale),
            turn: flight.turn,
            alpha: 1.0,
        };
        self.posed(who, cell, pose, None);
    }

    fn leap(
        &mut self,
        who: (Piece, types::Color),
        travel: f64,
        (from, to): ((f64, f64), (f64, f64)),
    ) {
        let leap = acclaim::leap(travel);
        let between = |from: f64, to: f64| from + (to - from) * leap.along;
        let cell = self.cell(between(from.0, to.0), between(from.1, to.1));
        self.shadow(cell, leap.lift);
        let pose = Pose {
            at: (0.0, -leap.lift),
            scale: (leap.scale, leap.scale),
            ..Pose::REST
        };
        self.posed(who, cell, pose, None);
    }

    /// What a fast piece leaves in the air for a moment.
    fn trail(
        &mut self,
        from: (f64, f64),
        to: (f64, f64),
        moment: &motion::Moment,
        manner: Manner,
        strikes: bool,
    ) {
        use crate::app_core::settings::PieceAnimStyle;
        if matches!(manner.piece, PieceAnimStyle::Warp | PieceAnimStyle::Instant) {
            return;
        }
        let at = |t: f64| {
            let flight = motion::piece_flight(manner.piece, strikes, t, from, to);
            self.cell(flight.row, flight.col).center()
        };
        let (head, tail) = (at(moment.travel), at((moment.travel - 0.34).max(0.0)));
        let way = head - tail;
        let square = self.geom.square();
        if way.hypot() < square * 0.4 {
            return;
        }
        let aside = Vec2::new(-way.y, way.x) / way.hypot() * square * 0.24;
        let mut path = BezPath::new();
        path.move_to(tail);
        path.line_to(head + aside);
        path.line_to(head - aside);
        path.close_path();
        let strength = if strikes { 62.0 } else { 34.0 } * (1.0 - moment.travel).sqrt();
        let fill = Color::from_rgba8(255, 255, 255, strength as u8);
        self.cx.fill(&path, fill, 0.0);
    }

    /// The pawn swells into light, and the new piece steps out of it.
    fn promote(&mut self, slide: &MoveSlide, new: Piece, cell: Rect, t: f64) {
        const TURN: f64 = 0.30;
        let center = cell.center();
        let square = cell.width();
        let bright = (1.0 - (t - TURN).abs() / 0.5).clamp(0.0, 1.0);
        self.glow(center, square * 0.75, (255, 222, 150), 0.62 * bright);
        if t < TURN {
            let part = t / TURN;
            let size = 1.0 + 0.16 * part;
            let pose = Pose {
                scale: (size, size),
                ..Pose::REST
            };
            let pawn = (slide.piece, slide.color);
            self.posed(pawn, cell, pose, None);
            let light = Pose {
                alpha: part,
                ..pose
            };
            self.posed(pawn, cell, light, Some(Color::WHITE));
            return;
        }
        let part = (t - TURN) / (1.0 - TURN);
        let size = 1.0 + 0.30 * (1.0 - motion::ease_out(part)) * (7.0 * part).cos();
        let pose = Pose {
            scale: (size, size),
            at: (0.0, -0.10 * (1.0 - motion::ease_out(part))),
            ..Pose::REST
        };
        let out = motion::ease_out(part);
        for index in 0..12 {
            let angle = std::f64::consts::TAU * f64::from(index) / 12.0 + 0.2;
            let (sin, cos) = angle.sin_cos();
            let light = Light {
                at: (cos * (0.35 + 0.55 * out), sin * (0.35 + 0.55 * out)),
                shape: LightShape::Streak(-cos * 0.2 * (1.0 - part), -sin * 0.2 * (1.0 - part)),
                color: Some((255, 226, 158)),
                alpha: 1.0 - part,
            };
            self.light(center, &light, (0, 0, 0));
        }
        self.posed((new, slide.color), cell, pose, None);
        let light = Pose {
            alpha: (1.0 - part * 2.2).max(0.0),
            ..pose
        };
        self.posed((new, slide.color), cell, light, Some(Color::WHITE));
    }

    /// The king that a move attacks: alarmed, or falling.
    fn king(&mut self, square: Square, slide: &MoveSlide, moment: &motion::Moment) {
        let cell = self.rect(square);
        let who = (Piece::King, slide.color.opponent());
        if moment.landed.is_none() {
            return self.posed(who, cell, Pose::REST, None);
        }
        if slide.mate {
            let pose = motion::falling(moment.fallen, self.falls_leftwards(square, slide.to));
            return self.posed(who, cell, pose, None);
        }
        for delay in [0.0, 0.28] {
            let age = (moment.checked - delay) / 0.72;
            if (0.0..1.0).contains(&age) {
                let ring = Circle::new(
                    cell.center(),
                    cell.width() * (0.38 + 0.42 * motion::ease_out(age)),
                );
                let line = Stroke::new((cell.width() * 0.07 * (1.0 - age)).max(1.0));
                let fill = Color::from_rgba8(226, 54, 54, (200.0 * (1.0 - age)) as u8);
                self.cx.stroke(&ring, fill, &line);
            }
        }
        self.posed(who, cell, motion::alarmed(moment.checked), None);
    }

    /// A mated king falls away from the piece that mates it.
    fn falls_leftwards(&self, king: Square, mates: Square) -> bool {
        let column = |square| square_display(square, self.flipped).1;
        match column(king).cmp(&column(mates)) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Greater => false,
            std::cmp::Ordering::Equal => column(king) == 7,
        }
    }

    /// Covers the squares to which a mated king cannot flee, from the king outwards.
    fn seal(&mut self, king: Square, closed: &[Square], part: f64) {
        if part <= 0.0 {
            return;
        }
        let from = self.rect(king);
        let size = from.width();
        for square in closed {
            let rect = self.rect(*square);
            // The point of the square that is nearest to the king.
            let near = Point::new(
                from.center().x.clamp(rect.x0, rect.x1),
                from.center().y.clamp(rect.y0, rect.y1),
            );
            self.cx.clip(&rect);
            let red = Color::from_rgba8(214, 38, 38, 218);
            self.cx
                .fill(&Circle::new(near, size * 1.45 * part), red, 0.0);
            self.cx.clear_clip();
        }
    }

    /// A pulse along the row and the column of a mated king. They overlap on its square.
    fn cross(&mut self, king: Square, (reach, alpha): (f64, f64)) {
        let cell = self.rect(king);
        let far = reach * cell.width();
        let fill = Color::from_rgba8(255, 96, 96, (alpha * 255.0) as u8);
        let (x, y) = (cell.center().x, cell.center().y);
        let along = Rect::new(x - far, cell.y0, x + far, cell.y1);
        let down = Rect::new(cell.x0, y - far, cell.x1, y + far);
        for way in [along, down] {
            self.cx.fill(&way, fill, 0.0);
        }
    }

    fn glow(&mut self, center: Point, radius: f64, (r, g, b): (u8, u8, u8), alpha: f64) {
        let core = radius * 0.5;
        let round = Rect::from_center_size(center, Size::new(core * 2.0, core * 2.0));
        self.cx.fill(
            &RoundedRect::from_rect(round, core),
            Color::from_rgba8(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0) as u8),
            radius * 0.36,
        );
    }

    fn light(&mut self, center: Point, light: &Light, own: (u8, u8, u8)) {
        let size = self.geom.square();
        let rgb = light.color.unwrap_or(own);
        let at = center + Vec2::from(light.at) * size;
        let fill = Color::from_rgba8(
            rgb.0,
            rgb.1,
            rgb.2,
            (light.alpha.clamp(0.0, 1.0) * 255.0) as u8,
        );
        match light.shape {
            LightShape::Dot(radius) => self.cx.fill(&Circle::new(at, radius * size), fill, 0.0),
            LightShape::Glow(radius) => self.glow(at, radius * size, rgb, light.alpha),
            LightShape::Ring(radius, width) => {
                let line = Stroke::new((width * size).max(1.0));
                self.cx.stroke(&Circle::new(at, radius * size), fill, &line);
            }
            LightShape::Beam((x, y), width) => {
                let way = Vec2::new(x, y) * size;
                if way.hypot() < 1.0 {
                    return;
                }
                let aside = Vec2::new(-way.y, way.x) / way.hypot() * width * size;
                // Shafts of different lengths, so that the light fades towards its end.
                for part in [1.0, 0.86, 0.72, 0.58, 0.44] {
                    let mut path = BezPath::new();
                    path.move_to(at);
                    path.line_to(at + (way + aside) * part);
                    path.line_to(at + (way - aside) * part);
                    path.close_path();
                    let fill = fill.multiply_alpha(0.27);
                    self.cx.fill(&path, fill, 0.0);
                }
            }
            LightShape::Star(reach, turn) => {
                let reach = reach * size;
                if reach < 0.8 {
                    return;
                }
                let mut path = BezPath::new();
                for corner in 0..8 {
                    let far = if corner % 2 == 0 { reach } else { reach * 0.22 };
                    let angle = turn + f64::from(corner) * std::f64::consts::FRAC_PI_4;
                    let point = at + Vec2::from_angle(angle) * far;
                    if corner == 0 {
                        path.move_to(point);
                    } else {
                        path.line_to(point);
                    }
                }
                path.close_path();
                self.cx.fill(&path, fill, 0.0);
            }
            LightShape::Streak(x, y) => {
                let way = Vec2::new(x, y) * size;
                if way.hypot() < 1.0 {
                    return;
                }
                // Thick where it is now, and thin where it comes from.
                let aside = Vec2::new(-way.y, way.x) / way.hypot() * (size * 0.02).max(0.8);
                let mut path = BezPath::new();
                path.move_to(at + aside);
                path.line_to(at + way);
                path.line_to(at - aside);
                path.line_to(at - way / way.hypot() * size * 0.03);
                path.close_path();
                self.cx.fill(&path, fill, 0.0);
            }
        }
    }

    fn lights(&mut self, square: Square, lights: &[Light]) {
        let center = self.rect(square).center();
        for light in lights {
            self.light(center, light, (255, 255, 255));
        }
    }

    /// How far a square is from another one, in squares to the right and down.
    fn offset(&self, from: Square, to: Square) -> (f64, f64) {
        let (from, to) = (
            self.place_of(from, self.flipped),
            self.place_of(to, self.flipped),
        );
        (to.1 - from.1, to.0 - from.0)
    }

    /// Darkens every square except `lit` as far as `shade` says for its distance from `middle`.
    fn darken(&mut self, middle: Square, lit: &[Square], shade: impl Fn(f64) -> f64) {
        let round = self.outline();
        self.cx.clip(&round);
        for square in Square::ALL {
            let (x, y) = self.offset(middle, square);
            let dark = (shade(x.hypot(y)) * 255.0) as u8;
            if dark > 0 && !lit.contains(&square) {
                let rect = self.rect(square);
                self.cx.fill(&rect, Color::from_rgba8(8, 10, 14, dark), 0.0);
            }
        }
        self.cx.clear_clip();
    }

    /// The piece of a strong move and the light around it, over everything else on the board.
    fn acclaim(
        &mut self,
        square: Square,
        who: Option<(Piece, types::Color)>,
        honour: Honour,
        own: (u8, u8, u8),
        millis: f64,
    ) {
        let lights = acclaim::burst(honour, own, millis);
        if !lights.is_empty() {
            let round = self.outline();
            self.cx.clip(&round);
            self.lights(square, &lights);
            self.cx.clear_clip();
        }
        if let Some(who) = who {
            let cell = self.rect(square);
            self.posed(who, cell, acclaim::blow(honour, millis), None);
        }
    }

    /// The badge of a move, and the word that slides out of it.
    fn verdict(
        &mut self,
        square: Square,
        verdict: MoveAnnotation,
        acclaimed: Option<(Honour, f64)>,
    ) {
        let own = verdict.rgb();
        let Some((honour, millis)) = acclaimed else {
            return self.verdict_badge(square, seal(verdict), 1.0);
        };
        let badge = self.badge_rect(square);
        for light in acclaim::rings(honour, own, millis) {
            self.light(badge.center(), &light, own);
        }
        let out = acclaim::unrolled(honour, millis);
        if let Some(word) = honour.word().filter(|_| out > 0.0) {
            let high = badge.height() * 0.86;
            let size = high * 0.50;
            let wide = high * 0.95 + size * 0.74 * word.len() as f64;
            let whole = self.whole();
            // Near the right edge it slides out to the other side.
            let leftwards = badge.center().x + wide > whole.x1;
            let middle = badge.center();
            let (x0, x1) = if leftwards {
                (middle.x - wide, middle.x)
            } else {
                (middle.x, middle.x + wide)
            };
            let tag = Rect::new(x0, middle.y - high * 0.5, x1, middle.y + high * 0.5);
            let seen = if leftwards {
                Rect::new(x1 - wide * out, tag.y0, x1, tag.y1)
            } else {
                Rect::new(x0, tag.y0, x0 + wide * out, tag.y1)
            };
            let (r, g, b) = own;
            let deep = |value: u8| (f64::from(value) * 0.74) as u8;
            self.cx.clip(&seen);
            self.cx.fill(
                &RoundedRect::from_rect(tag, high * 0.24),
                Color::from_rgb8(deep(r), deep(g), deep(b)),
                0.0,
            );
            let shift = if leftwards { -0.24 } else { 0.24 } * high;
            let center = Point::new(tag.center().x + shift, tag.center().y);
            text(self.cx, word, center, size, Rgba::rgb(1.0, 1.0, 1.0));
            self.cx.clear_clip();
        }
        let badge = seal(verdict);
        self.verdict_badge(square, badge, acclaim::popped(millis));
    }

    fn badge_rect(&self, square: Square) -> Rect {
        let rect = self.rect(square);
        let whole = self.whole();
        let size = (rect.width() * 0.40).round();
        let corner = Point::new(
            (rect.x1 - size * 0.7).min(whole.x1 - size),
            whole.y0.max(rect.y0 - size * 0.3),
        );
        Rect::from_origin_size(corner, Size::new(size, size))
    }

    /// A badge at the upper right corner of a square, `grown` to its size.
    fn verdict_badge(&mut self, square: Square, svg: &str, grown: f64) {
        let badge = self.badge_rect(square);
        if (grown - 1.0).abs() < 1e-3 {
            svg_cache::draw(self.cx, svg, badge);
        } else {
            let posed = Posed {
                center: badge.center(),
                size: badge.size() * grown,
                drawn: badge.size(),
                turn: 0.9 * (grown - 1.0),
                alpha: grown.min(1.0),
                ink: None,
            };
            svg_cache::draw_posed(self.cx, svg, &posed);
        }
    }

    fn remains(&mut self, slide: &MoveSlide, moment: &motion::Moment, settings: &AppSettings) {
        // What breaks apart would tell which piece it was.
        if self.look.pieces != PiecesShown::All {
            return;
        }
        let style = match settings.capture_anim_style {
            CaptureAnimStyle::Instant => CaptureAnimStyle::Instant,
            _ if slide.explodes() => CaptureAnimStyle::Explosion,
            style => style,
        };
        for taken in slide.blown.into_iter().flatten() {
            // The piece that sets it off is still under way before.
            if taken.square == slide.to {
                if moment.gone > 0.0 {
                    self.scatter(taken, (0.0, 0.0), style, moment.gone);
                }
                continue;
            }
            let push = self.offset(slide.to, taken.square);
            self.scatter(taken, push, style, moment.gone);
        }
        let Some(taken) = slide.taken else {
            return;
        };
        // Under a piece that has arrived, it would show around its edges.
        if moment.gone <= 0.0 && slide.dropped && taken.square == slide.to {
            return;
        }
        self.scatter(taken, self.push(slide), style, moment.gone);
    }

    /// What is left of one piece that got a `push`, when it is `gone` so far.
    fn scatter(&mut self, taken: Taken, push: (f64, f64), style: CaptureAnimStyle, gone: f64) {
        let left = remains::remains(style, gone, push, taken.weight());
        let (row, col) = self.place_of(taken.square, self.flipped);
        let board = -0.1..=7.1;
        let free =
            |way: (f64, f64)| board.contains(&(col + way.0)) && board.contains(&(row + way.1));
        let shoved = remains::shoved(style, gone, push, free);
        let cell = self.cell(row + shoved.1, col + shoved.0);
        let (center, square) = (cell.center(), cell.width());
        let own = match taken.color {
            types::Color::White => (236, 232, 224),
            types::Color::Black => (58, 56, 54),
        };
        for light in &left.smoke {
            self.light(center, light, own);
        }
        let svg = self
            .handles
            .assets
            .get_str(self.set, taken.piece, taken.color);
        let drawn = self.drawn();
        let whole = Rect::from_center_size(center, drawn);
        for part in &left.parts {
            let ink = part.tint.map(|((r, g, b), strength)| {
                let strength = (strength * part.pose.alpha).clamp(0.0, 1.0);
                (Color::from_rgb8(r, g, b), strength)
            });
            match part.cut {
                Cut::Whole => {
                    self.posed((taken.piece, taken.color), cell, part.pose, None);
                    if let Some((ink, alpha)) = ink {
                        let pose = Pose { alpha, ..part.pose };
                        self.posed((taken.piece, taken.color), cell, pose, Some(ink));
                    }
                }
                Cut::Window([x0, y0, x1, y1]) => {
                    let at = |x: f64, y: f64| {
                        whole.origin() + Vec2::new(x * whole.width(), y * whole.height())
                    };
                    self.cx.clip(&Rect::from_points(at(x0, y0), at(x1, y1)));
                    match ink {
                        // The same picture in another colour, over the part that is there.
                        Some((ink, alpha)) => {
                            let pose = Pose { alpha, ..part.pose };
                            self.posed((taken.piece, taken.color), cell, pose, Some(ink));
                        }
                        None => self.piece(taken.piece, taken.color, cell, 1.0),
                    }
                    self.cx.clear_clip();
                }
                Cut::Splinter(number) => {
                    let (picture, share) = svg_cache::splinter(svg, number);
                    let drawn = Size::new(
                        share.width() * whole.width(),
                        share.height() * whole.height(),
                    );
                    let middle = share.center().to_vec2();
                    let home = whole.origin()
                        + Vec2::new(middle.x * whole.width(), middle.y * whole.height());
                    let posed = Posed {
                        center: home + Vec2::from(part.pose.at) * square,
                        size: Size::new(
                            drawn.width * part.pose.scale.0,
                            drawn.height * part.pose.scale.1,
                        ),
                        drawn,
                        turn: part.pose.turn,
                        alpha: part.pose.alpha,
                        ink: None,
                    };
                    svg_cache::draw_posed(self.cx, &picture, &posed);
                    if let Some((ink, alpha)) = ink {
                        let flash = Posed {
                            alpha,
                            ink: Some(ink),
                            ..posed
                        };
                        svg_cache::draw_posed(self.cx, &picture, &flash);
                    }
                }
            }
        }
        if left.dust {
            let size = whole.width() / f64::from(svg_cache::GRAINS) * 0.62;
            for (index, (at, [r, g, b, a])) in svg_cache::grains(svg).iter().enumerate() {
                let Some((offset, part, alpha)) = remains::grain(index as u32, *at, push, gone)
                else {
                    continue;
                };
                let home = whole.origin() + Vec2::new(at.0 * whole.width(), at.1 * whole.height());
                let center = home + Vec2::from(offset) * square;
                let fill = Color::from_rgba8(*r, *g, *b, (f64::from(*a) * alpha) as u8);
                self.cx.fill(&Circle::new(center, size * part), fill, 0.0);
            }
        }
        for light in &left.lights {
            self.light(center, light, own);
        }
    }

    /// The direction of a blow, as it is seen.
    fn push(&self, slide: &MoveSlide) -> (f64, f64) {
        let (from, to) = (
            self.place_of(slide.from, self.flipped),
            self.place_of(slide.to, self.flipped),
        );
        (to.1 - from.1, to.0 - from.0)
    }

    fn arrange(&mut self, arrange: &Arrange, millis: f64, manner: Manner) {
        let before = self.flipped != arrange.turned;
        for walk in &arrange.walks {
            let from = walk.from.map(|square| self.place_of(square, before));
            let to = walk.to.map(|square| self.place_of(square, self.flipped));
            let Some((from, to)) = from.or(to).zip(to.or(from)) else {
                continue;
            };
            let (part, pose) = Arrange::step(walk, to.1, manner, millis);
            let (row, col) = Arrange::between_squares(from, to, arrange.turned, part);
            let cell = self.cell(row, col);
            let resting = part == 0.0 || part == 1.0 || from == to;
            if resting {
                self.posed((walk.piece, walk.color), cell, pose, None);
            } else {
                // Between its squares a piece is not held to whole pixels.
                let moving = Pose { turn: 1e-9, ..pose };
                self.posed((walk.piece, walk.color), cell, moving, None);
            }
        }
    }

    fn arrow(&mut self, arrow: &BoardArrow, appearance: ArrowAppearance) {
        if arrow.from == arrow.to {
            // A piece that is dropped comes from nowhere.
            let square = self.geom.square();
            let ring = Circle::new(self.rect(arrow.to).center(), square * 0.40);
            let fill = arrows::mark_color(arrow.color, arrow.resolved_opacity());
            let line = Stroke::new((square * 0.07).max(2.0));
            self.cx.stroke(&ring, color(fill), &line);
            return;
        }
        let square = self.geom.square() as f32;
        let Some(shape) = arrows::arrow_geometry(arrow, square, self.flipped, appearance) else {
            return;
        };
        let mut points = shape
            .outline
            .iter()
            .map(|point| self.place(*point))
            .collect::<Vec<_>>()
            .into_iter();
        let mut path = BezPath::new();
        if let Some(first) = points.next() {
            path.move_to(first);
        }
        points.for_each(|point| path.line_to(point));
        path.close_path();
        self.cx.fill(&path, color(shape.fill), 0.0);
    }

    fn place(&self, point: arrows::Point) -> Point {
        Point::new(
            self.geom.origin_x + f64::from(point.x),
            self.geom.origin_y + f64::from(point.y),
        )
    }

    /// A disc with a number, readable on any square.
    fn badge(&mut self, center: Point, number: usize, fill: Rgba) {
        let radius = self.geom.square() * f64::from(BADGE_RADIUS);
        let ink = Rgba::rgb(0.05, 0.06, 0.05);
        let paper = Rgba::rgb(1.0, 1.0, 1.0);
        let ink = if fill.contrast(ink) > fill.contrast(paper) {
            ink
        } else {
            paper
        };
        self.cx.fill(
            &Circle::new(center, radius + 1.0),
            Color::from_rgba8(0, 0, 0, 90),
            0.0,
        );
        self.cx.fill(&Circle::new(center, radius), color(fill), 0.0);
        text(self.cx, number, center, radius * 1.45, ink);
    }

    fn numbers(&mut self, arrows: &[BoardArrow], shape: ArrowShape) {
        let square = self.geom.square() as f32;
        for badge in arrows::step_badges(arrows, square, self.flipped, shape) {
            let fill = arrows::mark_color(badge.color, 1.0);
            self.badge(self.place(badge.center), usize::from(badge.step), fill);
        }
    }

    /// Soft arrows, and over them the names of those who play the moves.
    fn played(&mut self, played: &[NamedArrow], shape: ArrowShape) {
        let soft = ArrowAppearance {
            shape,
            size: ArrowSize::Normal,
        };
        for arrow in played {
            let arrow = BoardArrow::new(arrow.from, arrow.to, MarkColor::Blue, ArrowRole::Opening)
                .with_opacity(0.5);
            self.arrow(&arrow, soft);
        }
        let square = self.geom.square() as f32;
        let size = f64::from(arrows::tag_letters(square));
        let board = self.whole();
        let paper = Rgba::rgba(0.07, 0.08, 0.10, 0.86);
        let ink = Rgba::rgb(0.96, 0.96, 0.96);
        for tag in arrows::name_tags(played, square, self.flipped) {
            let line = f64::from(tag.line);
            let rows = tag.names.len() as f64;
            let widths = tag
                .names
                .iter()
                .map(|name| text_size(name, size, ink).width);
            let wide = widths.fold(0.0, f64::max) + line * 0.7;
            let middle = self.place(tag.center);
            // A long name stays on the board.
            let half = (wide * 0.5).min(board.width() * 0.5);
            let x = middle.x.clamp(board.x0 + half, board.x1 - half);
            let card = Size::new(wide, line * (rows + 0.3));
            let card = Rect::from_center_size(Point::new(x, middle.y), card);
            let round = RoundedRect::from_rect(card, line * 0.35);
            self.cx.fill(&round, color(paper), 0.0);
            let top = middle.y - line * (rows - 1.0) * 0.5;
            for (row, name) in tag.names.iter().enumerate() {
                text(
                    self.cx,
                    name,
                    Point::new(x, top + line * row as f64),
                    size,
                    ink,
                );
            }
        }
    }

    fn premoves(&mut self, game: &GameState) {
        let several = game.premove_queue.len() > 1;
        if !several {
            return;
        }
        let mut seen: Vec<Square> = Vec::new();
        for (index, premove) in game.premove_queue.iter().enumerate() {
            let rect = self.rect(premove.to);
            let radius = rect.width() * f64::from(BADGE_RADIUS);
            let before = seen.iter().filter(|square| **square == premove.to).count();
            seen.push(premove.to);
            let inset = radius + rect.width() * 0.03;
            let aside = before as f64 * radius * 2.1;
            let center = Point::new(rect.x1 - inset - aside, rect.y0 + inset);
            let fill = self
                .look
                .premove_color()
                .mix(Rgba::rgb(0.0, 0.0, 0.0), 0.24);
            self.badge(center, index + 1, fill);
        }
    }

    fn promotion(
        &mut self,
        pieces: &[Piece],
        target: Square,
        side: types::Color,
        pointer: Option<(f64, f64)>,
    ) {
        // Nobody can choose between pieces that are not shown.
        self.look.pieces = PiecesShown::All;
        let whole = self.outline();
        self.cx.fill(&whole, Color::from_rgba8(0, 0, 0, 96), 0.0);
        let cells = (0..pieces.len()).map(|index| {
            let (row, col) = promotion_cell(target, self.flipped, index);
            self.cell(row as f64, col as f64)
        });
        let cells: Vec<Rect> = cells.collect();
        let Some(card) = cells.iter().copied().reduce(|all, cell| all.union(cell)) else {
            return;
        };
        self.cx.fill(
            &RoundedRect::from_rect(card + Vec2::new(0.0, 6.0), 8.0),
            Color::from_rgba8(0, 0, 0, 120),
            16.0,
        );
        self.cx.fill(
            &RoundedRect::from_rect(card, 8.0),
            Color::from_rgba8(238, 236, 231, 255),
            0.0,
        );
        for (piece, rect) in pieces.iter().zip(cells) {
            let over = pointer.is_some_and(|(x, y)| rect.contains(Point::new(x, y)));
            if over {
                let inner = rect.inset(-3.0);
                self.cx.fill(
                    &RoundedRect::from_rect(inner, 6.0),
                    Color::from_rgba8(251, 191, 36, 255),
                    0.0,
                );
            }
            let rect = if over { rect } else { rect.inset(-3.0) };
            self.piece(*piece, side, rect, 1.0);
        }
    }
}

/// Whole pixels in steps of two, so that a growing piece does not need a new picture each time.
fn piece_rect(rect: Rect, share: f64) -> Rect {
    let size = (rect.width() * 0.45 * share).round() * 2.0;
    let corner = rect.center() - (size / 2.0, size / 2.0);
    Rect::from_origin_size(
        Point::new(corner.x.round(), corner.y.round()),
        Size::new(size, size),
    )
}

/// A short text around `center`.
fn text(cx: &mut PaintCx<'_>, words: impl ToString, center: Point, size: f64, fill: Rgba) {
    laid_out(words, size, fill, |layout| {
        let area = layout.size();
        let corner = Point::new(
            (center.x - area.width * 0.5).round(),
            (center.y - area.height * 0.5).round(),
        );
        layout.draw(cx, corner);
    });
}

fn text_size(words: &str, size: f64, fill: Rgba) -> Size {
    laid_out(words, size, fill, TextLayout::size)
}

/// Keeps what was laid out, as the same words are drawn in every picture.
fn laid_out<T>(
    words: impl ToString,
    size: f64,
    fill: Rgba,
    then: impl FnOnce(&TextLayout) -> T,
) -> T {
    type Key = (String, u32, [u8; 4]);
    thread_local! {
        static LAID_OUT: RefCell<HashMap<Key, TextLayout>> = RefCell::new(HashMap::new());
    }
    let words = words.to_string();
    let size = (size * 2.0).round() / 2.0;
    LAID_OUT.with(|cache| {
        let mut cache = cache.borrow_mut();
        // Resizing the window asks for many sizes.
        if cache.len() > 512 {
            cache.clear();
        }
        let key = (
            words.clone(),
            size.to_bits() as u32 ^ (size * 2.0) as u32,
            fill.to_u8(),
        );
        let layout = cache.entry(key).or_insert_with(|| {
            let family: Vec<FamilyOwned> = FamilyOwned::parse_list(theme::UI_FAMILY).collect();
            let attrs = Attrs::new()
                .color(color(fill))
                .family(&family)
                .font_size(size as f32)
                .weight(FontWeight::SEMI_BOLD);
            TextLayout::new_with_text(&words, AttrsList::new(attrs), None)
        });
        then(layout)
    })
}

/// One piece alone, as large as the picture, faded to a `strength` below 1.
pub fn paint_piece(
    cx: &mut PaintCx<'_>,
    size: Size,
    handles: &AppHandles,
    set: PieceSet,
    (piece, side): (Piece, types::Color),
    strength: f64,
) {
    let svg = handles.assets.get_str(set, piece, side);
    svg_cache::draw_faded(cx, svg, size.to_rect(), strength);
}

/// A position without anything to play on it, as in the boards of an event, seen by White.
pub fn paint_position(
    cx: &mut PaintCx<'_>,
    size: Size,
    settings: &AppSettings,
    handles: &AppHandles,
    position: Option<(&Board, &[Square])>,
) {
    paint_position_from(cx, size, settings, handles, position, true);
}

/// The same, with the side at the bottom that looks at it.
pub fn paint_position_from(
    cx: &mut PaintCx<'_>,
    size: Size,
    settings: &AppSettings,
    handles: &AppHandles,
    position: Option<(&Board, &[Square])>,
    white_below: bool,
) {
    let mut painter = Painter {
        cx,
        geom: layout::board_geom(size.width, size.height),
        flipped: !white_below,
        colors: settings.board.seen_colors(settings.theme_now()),
        look: BoardLook {
            pieces: PiecesShown::All,
            ..settings.board
        },
        handles,
        set: settings.piece_set,
    };
    painter.squares(|_, _| None);
    for square in position.map_or(&[][..], |(_, last)| last) {
        let fill = painter.mark_color(Painter::is_light(*square));
        painter.mark(*square, fill);
    }
    let Some((board, _)) = position else {
        return;
    };
    if let Some(king) = logic::checked_king(board) {
        painter.check(king);
    }
    for square in Square::ALL {
        if let Some((piece, side)) = board.piece_on(square) {
            painter.piece(piece, side, painter.rect(square), 1.0);
        }
    }
}

/// A position that shows at once what the settings of a board change.
pub fn paint_sample(
    cx: &mut PaintCx<'_>,
    size: Size,
    settings: &AppSettings,
    theme: Theme,
    handles: &AppHandles,
) {
    // White has just given check. The knight on b6 can step between and can take.
    const SAMPLE: &str = "rnbqkb1r/ppp1pppp/1n6/8/Q2PP3/8/PP3PPP/RNB1KBNR b KQkq - 1 5";
    let Ok(board) = Board::from_fen(SAMPLE) else {
        return;
    };
    let at = |file: u8, rank: u8| Square::from_file_rank(file, rank);
    let knight = at(1, 5);
    let mut painter = Painter {
        cx,
        geom: geometry(size, settings),
        flipped: false,
        colors: settings.board.seen_colors(settings.theme_now()),
        look: settings.board,
        handles,
        set: settings.piece_set,
    };
    painter.frame(settings.theme_now());
    let selected = painter.colors.selected;
    let round = painter.outline();
    painter.cx.clip(&round);
    painter.squares(|square, _| (square == knight).then_some(selected));
    if settings.show_last_move {
        for square in [at(3, 0), at(0, 3)] {
            let fill = painter.mark_color(Painter::is_light(square));
            painter.mark(square, fill);
        }
    }
    if settings.premoves_enabled {
        for square in [at(6, 0), at(5, 2)] {
            painter.premoved(square);
        }
    }
    painter.check(board.king_square(board.side_to_move));
    painter.cx.clear_clip();
    painter.coordinates(settings, theme);
    for square in Square::ALL {
        if let Some((piece, side)) = board.piece_on(square) {
            painter.piece(piece, side, painter.rect(square), 1.0);
        }
    }
    if settings.show_legal_moves {
        let moves = [at(0, 3), at(3, 6)];
        hints(&mut painter, &moves, 1.0, |square| {
            board.piece_on(square).is_some()
        });
    }
}

/// What is known about the position on the board, worked out when it changes and not for each
/// picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    pub threats: Vec<ThreatMark>,
    pub verdict: Option<(Square, MoveAnnotation)>,
    /// Whether arrows and scores may help the person.
    pub helped: bool,
    /// The king that has lost.
    pub mated: Option<Square>,
    /// What the players of a list play here.
    pub played: Vec<NamedArrow>,
    /// The squares that show which principle the last move broke.
    pub shown: Vec<Square>,
}

/// Whether an arrow is drawn over the pieces. The arrow of the last move lies under them.
fn is_shown(role: ArrowRole, settings: &AppSettings, helped: bool) -> bool {
    match role {
        ArrowRole::LastMove => false,
        ArrowRole::User => true,
        ArrowRole::EngineBest | ArrowRole::EngineAlternate => helped && settings.draw_arrows,
        // The answer that an engine expects is advice to whoever has to find it.
        ArrowRole::Ponder => helped && settings.ponder_arrow,
        // The rest shows what is good here, which a puzzle asks for.
        _ => helped,
    }
}

fn tint_of((r, g, b): (u8, u8, u8)) -> Rgba {
    let part = |value: u8| f32::from(value) / 255.0;
    Rgba::rgb(part(r), part(g), part(b))
}

/// Milliseconds after which the wave of a sigma move has left the board.
const SCENE_LASTS: f64 = 1_000.0;

/// Every signal that is read here with its changes followed has the board painted again. What it
/// only keeps for the next time is read and written past that.
pub fn paint_board(
    cx: &mut PaintCx<'_>,
    size: Size,
    state: AppState,
    handles: &AppHandles,
    notes: &Notes,
) {
    state.settings.with(|settings| {
        state.board.game.with(|game| match game {
            Some(game) => paint_game(cx, size, state, handles, notes, settings, game),
            None => {
                place_board(state, geometry(size, settings));
                paint_position(cx, size, settings, handles, None);
            }
        });
    });
}

/// Remembers where the board is, for the pointer.
fn place_board(state: AppState, geom: BoardGeom) {
    if state.board.geom.get_untracked() != geom {
        state.board.geom.set(geom);
    }
}

fn paint_game(
    cx: &mut PaintCx<'_>,
    size: Size,
    state: AppState,
    handles: &AppHandles,
    notes: &Notes,
    settings: &AppSettings,
    game: &GameState,
) {
    let geom = geometry(size, settings);
    place_board(state, geom);
    let mut painter = Painter {
        cx,
        geom,
        flipped: game.flipped,
        colors: settings.board.seen_colors(settings.theme_now()),
        look: settings.board,
        handles,
        set: settings.piece_set,
    };
    painter.frame(settings.theme_now());
    follow(state, game);
    let manner = state.manner();
    honour(state, handles, game, notes);
    let motions = state.board.motions.get();
    let current = motions
        .iter()
        .rev()
        .find(|running| !running.past && !running.motion.is_beside());
    let pace = f64::from(manner.pace.scale());
    let acclaimed = motions.iter().find_map(|running| match running.motion {
        Motion::Acclaim { square, honour } => Some((square, honour, running.millis / pace)),
        _ => None,
    });
    let moving = match current {
        Some(Running {
            motion: Motion::Move(slide),
            millis,
            ..
        }) => Some((*slide, *millis)),
        _ => None,
    };
    if settings.board_shake {
        for running in &motions {
            if let Motion::Move(slide) = &running.motion
                && let Some(taken) = slide.taken
                && let Some(struck) = slide.moment(manner, running.millis).struck
            {
                let push = painter.push(slide);
                let (x, y) = motion::shake(struck, taken.weight(), push);
                painter.geom.origin_x += x * geom.square();
                painter.geom.origin_y += y * geom.square();
            }
        }
    }
    if settings.board_shake
        && let Some((_, honour, millis)) = acclaimed
    {
        painter.geom.origin_y += acclaim::quake(honour, millis) * geom.square();
    }
    // What a move threatens is not pointed out before the piece is there.
    let arrived = match current.map(|running| &running.motion) {
        Some(Motion::Arrange(_)) => false,
        _ => moving.is_none_or(|(slide, millis)| slide.moment(manner, millis).landed.is_some()),
    };
    let busy =
        acclaimed.is_some_and(|(_, honour, millis)| honour.is_scene() && millis < SCENE_LASTS);
    // After mate nothing is threatened any more.
    let threats = if arrived && !busy && notes.mated.is_none() {
        &notes.threats[..]
    } else {
        &[][..]
    };
    let pointer = state.board.pointer.get();
    let helped = notes.helped;
    let explained = state.board.explain_marks.get();
    let reviewing = state.board.review_ply.get().is_some();
    let queue = if reviewing {
        &[][..]
    } else {
        &game.premove_queue[..]
    };

    let refused = state.board.refused.get().filter(|_| arrived);
    // The squares of a move that has its verdict take the colour of it.
    let judged = notes
        .verdict
        .filter(|_| arrived)
        .map(|(_, verdict)| verdict.rgb())
        .or_else(|| refused.map(|_| seal::REFUSED))
        .map(tint_of);
    // The wave after a sigma move makes the squares shine in the colour of its verdict.
    let verdict = notes.verdict.map(|(_, verdict)| verdict.rgb());
    let own = verdict.unwrap_or((255, 255, 255));
    let shines: Vec<f64> = match acclaimed {
        Some((middle, honour, millis)) if honour.is_scene() => Square::ALL
            .into_iter()
            .map(|square| {
                let (x, y) = painter.offset(middle, square);
                acclaim::shine(honour, x.hypot(y), millis)
            })
            .collect(),
        _ => Vec::new(),
    };
    let colors = painter.colors;
    let whole = painter.outline();
    painter.cx.clip(&whole);
    let filled = settings.board.last_move == MoveMark::Filled;
    let marked = |square: Square| {
        settings.show_last_move
            && game.last_move_squares.contains(&square)
            && game.selected_square != Some(square)
            && !explained.contains(&square)
    };
    painter.squares(|square, light| {
        if game.selected_square == Some(square) || explained.contains(&square) {
            Some(colors.selected)
        } else if filled && marked(square) {
            let plain = if light { colors.light } else { colors.dark };
            Some(match judged {
                Some(verdict) => plain.mix(verdict, 0.58),
                None if light => colors.last_light,
                None => colors.last_dark,
            })
        } else {
            let shine = shines.get(square.index()).copied().unwrap_or(0.0);
            let plain = if light { colors.light } else { colors.dark };
            (shine > 0.0).then(|| plain.mix(tint_of(own), shine as f32))
        }
    });
    if !filled {
        for square in &game.last_move_squares {
            if marked(*square) {
                let usual = painter.mark_color(Painter::is_light(*square));
                painter.mark(*square, judged.unwrap_or(usual));
            }
        }
    }
    if let Some(tint) = judged {
        for square in &notes.shown {
            painter.ring(*square, tint);
        }
    }
    for premove in queue {
        for square in [premove.from, premove.to] {
            painter.premoved(square);
        }
    }
    for threat in threats {
        let fill = if threat.hanging {
            Color::from_rgba8(220, 48, 48, 92)
        } else {
            Color::from_rgba8(255, 140, 40, 72)
        };
        let rect = painter.rect(threat.square);
        painter.cx.fill(&rect, fill, 0.0);
    }
    let board = &game.board;
    if let Some(king) = logic::checked_king(board).filter(|_| arrived) {
        painter.check(king);
    }
    painter.cx.clear_clip();
    painter.coordinates(settings, state.theme());

    let appearance = ArrowAppearance {
        shape: settings.arrow_shape,
        size: settings.arrow_size,
    };
    // Where the last piece came from is said under the pieces, and quietly.
    if settings.last_move_arrow && moving.is_none() {
        let last = game.overlay_arrows.iter();
        for arrow in last.filter(|arrow| arrow.role == ArrowRole::LastMove) {
            let slim = ArrowAppearance {
                size: ArrowSize::Slim,
                ..appearance
            };
            painter.arrow(arrow, slim);
        }
    }

    let held = game.drag_from;
    // One out of the hand of a variant is carried without a button, so it may take long.
    let in_hand = motion::held(state.board.held_for.get().unwrap_or(HAND_STILL));
    let under_pointer = pointer.filter(|_| held.is_some() || game.dropping.is_some());
    let shown = |square: Square| {
        if queue.is_empty() {
            board.piece_on(square)
        } else {
            game.shown_piece(square)
        }
    };
    let arranging = match current.map(|running| (&running.motion, running.millis)) {
        Some((Motion::Arrange(arrange), millis)) if queue.is_empty() => Some((arrange, millis)),
        _ => None,
    };
    let returning = match current.map(|running| (&running.motion, running.millis)) {
        Some((Motion::Back { square, from }, millis)) => Some((*square, *from, millis)),
        _ => None,
    };
    // A piece that is on its way is drawn there and not on its square.
    let elsewhere = |square: Square, side: types::Color| {
        let moves = moving.is_some_and(|(slide, _)| {
            (side == slide.color && (slide.to == square || slide.rook_to == Some(square)))
                || slide.checked == Some(square)
        });
        moves || returning.is_some_and(|(home, ..)| home == square)
    };
    // The wave that a mate sends through the pieces, and how far the celebration has gone.
    let mate = moving.filter(|(slide, _)| slide.mate && settings.celebrate);
    let won = mate.map(|(slide, millis)| slide.moment(manner, millis).won);
    let fallen = notes.mated.filter(|_| arrived);
    let winner = fallen.and_then(|_| board.find_king(board.side_to_move.opponent()));
    if let Some(((won, fallen), winner)) = won.zip(fallen).zip(winner) {
        let round = painter.outline();
        painter.cx.clip(&round);
        let closed = closed_to(board, fallen, last_to(game));
        painter.seal(fallen, &closed, acclaim::sealed(won));
        if let Some(pulse) = acclaim::crossed(won) {
            painter.cross(fallen, pulse);
        }
        painter.lights(fallen, &acclaim::tremor(won));
        painter.lights(winner, &acclaim::crowning(won));
        painter.cx.clear_clip();
    }
    let honoured = acclaimed
        .filter(|(_, honour, _)| honour.is_scene())
        .map(|(square, ..)| square);
    if let Some((arrange, millis)) = arranging {
        painter.arrange(arrange, millis, manner);
    } else {
        for square in Square::ALL {
            let Some((piece, side)) = shown(square).filter(|(_, side)| !elsewhere(square, *side))
            else {
                continue;
            };
            let lifted = held == Some(square);
            let held = under_pointer.is_some() && lifted;
            if notes.mated == Some(square) && !held {
                let pose = motion::falling(1.0, painter.falls_leftwards(square, last_to(game)));
                painter.posed((piece, side), painter.rect(square), pose, None);
            } else if honoured == Some(square) && !held {
                // It is drawn with its honours.
            } else if let Some((middle, honour, millis)) =
                acclaimed.filter(|(_, honour, _)| honour.is_scene())
            {
                let pose = acclaim::hop(honour, painter.offset(middle, square), millis);
                painter.posed((piece, side), painter.rect(square), pose, None);
            } else if let Some((won, fallen)) = won.zip(fallen) {
                let pose = acclaim::jolted(painter.offset(fallen, square), won);
                painter.posed((piece, side), painter.rect(square), pose, None);
            } else if lifted && !held {
                painter.posed((piece, side), painter.rect(square), in_hand, None);
            } else {
                let strength = if held { 0.3 } else { 1.0 };
                painter.piece(piece, side, painter.rect(square), strength);
            }
        }
    }
    if settings.show_legal_moves {
        let picked = motions.iter().find_map(|running| match running.motion {
            Motion::Pick { .. } => Some(running.millis / running.motion.lasts(manner).max(1.0)),
            _ => None,
        });
        let grown = motion::ease_out(picked.unwrap_or(1.0));
        targets(&mut painter, game, grown, |square| shown(square).is_some());
    }
    // What earlier captures left behind goes on under the present move.
    for running in motions.iter().filter(|running| running.past) {
        if let Motion::Move(slide) = &running.motion {
            painter.remains(slide, &slide.moment(manner, running.millis), settings);
        }
    }
    let lit = &game.last_move_squares[..];
    if let Some((slide, millis)) = moving.filter(|_| !arrived)
        && let Some(honour) = slide.leaps
    {
        let hush = acclaim::hush(honour, slide.moment(manner, millis).travel);
        painter.darken(slide.to, lit, |_| hush);
    }
    if let Some((middle, honour, millis)) = acclaimed.filter(|(_, honour, _)| honour.is_scene()) {
        painter.darken(middle, lit, |away| acclaim::shade(honour, away, millis));
    }
    if let Some((slide, millis)) = &moving {
        painter.slide(slide, *millis, manner, settings, honoured == Some(slide.to));
    }
    if let Some((home, from, millis)) = returning
        && let Some((piece, side)) = shown(home)
    {
        let t = millis / Motion::Back { square: home, from }.lasts(manner).max(1.0);
        let at = Motion::back(from, painter.place_of(home, painter.flipped), t);
        let cell = painter.cell(at.0, at.1);
        let size = 1.0 + 0.12 * (1.0 - motion::ease_out(t));
        painter.shadow(cell, 1.0 - t);
        let pose = Pose {
            scale: (size, size),
            ..Pose::REST
        };
        painter.posed((piece, side), cell, pose, None);
    }

    if let Some((square, honour, millis)) = acclaimed
        && honour.is_scene()
    {
        painter.acclaim(square, shown(square), honour, own, millis);
    }

    let mut arrows = Vec::new();
    marks(&mut painter, game);
    arrows.extend(game.arrows.iter().cloned());
    if let (Some(from), Some(to)) = (game.arrow_start, game.drag_over)
        && from != to
    {
        arrows.push(arrows::user_arrow(from, to, settings.arrow_color));
    }
    let overlays = game.overlay_arrows.iter();
    arrows.extend(
        overlays
            .filter(|arrow| arrived && is_shown(arrow.role, settings, helped))
            .cloned(),
    );
    for threat in threats {
        let hue = if threat.hanging {
            ArrowColor::Red
        } else {
            ArrowColor::Orange
        };
        let arrow = BoardArrow::new(
            threat.attacker,
            threat.square,
            hue.to_mark(),
            ArrowRole::Coach,
        );
        let slim = ArrowAppearance {
            shape: ArrowShape::Straight,
            size: ArrowSize::Slim,
        };
        painter.arrow(&arrow, slim);
    }
    if arrived {
        painter.played(&notes.played, appearance.shape);
    }
    for arrow in &arrows {
        painter.arrow(arrow, appearance);
    }
    painter.numbers(&arrows, appearance.shape);
    let verdict = notes.verdict.filter(|_| arrived);
    if let Some((square, verdict)) = verdict {
        // It waits until the honours have begun.
        if state.board.honoured.get_untracked().is_some() {
            let begun = acclaimed.map(|(_, honour, millis)| (honour, millis));
            painter.verdict(square, verdict, begun);
        }
    }
    if let Some(square) = refused {
        painter.verdict_badge(square, seal::refused(), 1.0);
    }
    if let Some(winner) = winner.filter(|winner| verdict.is_none_or(|(at, _)| at != *winner)) {
        painter.verdict_badge(winner, victory(), won.map_or(1.0, acclaim::crown));
    }
    if !reviewing {
        painter.premoves(game);
    }

    let carried = match game.dropping {
        Some(piece) => Some((piece, board.side_to_move)),
        None => held.and_then(shown),
    };
    if let (Some((x, y)), Some((piece, side))) = (under_pointer, carried) {
        let square = painter.geom.square();
        if let Some(over) = game.drag_over.filter(|over| Some(*over) != held) {
            let rect = painter.rect(over).inset(-square * 0.03);
            let line = Stroke::new((square * 0.06).round().max(2.0));
            painter
                .cx
                .stroke(&rect, Color::from_rgba8(255, 255, 255, 190), &line);
        }
        let cell = Rect::from_center_size(Point::new(x, y), Size::new(square, square));
        painter.shadow(cell, 1.0);
        painter.posed((piece, side), cell, in_hand, None);
    }
    if let Some((from, target)) = game.promoting {
        painter.promotion(
            &game.promotions(from, target),
            target,
            board.side_to_move,
            pointer,
        );
    }
}

/// The position whose last move got its verdict on the board.
pub type Honoured = (motion::Placement, Square, MoveAnnotation);

/// Begins the honours for the last move as soon as its piece is there and its verdict is known.
fn honour(state: AppState, handles: &AppHandles, game: &GameState, notes: &Notes) {
    let board = state.board;
    let manner = state.manner();
    let (mut settled, mut undone) = (true, false);
    board.motions.with_untracked(|motions| {
        for running in motions.iter().filter(|running| !running.past) {
            match &running.motion {
                Motion::Move(slide) => {
                    let moment = slide.moment(manner, running.millis);
                    settled &= moment.landed.is_some()
                        && (slide.promoted.is_none() || moment.promoted >= 1.0);
                    undone = slide.undone;
                }
                motion => settled &= motion.is_beside(),
            }
        }
    });
    let now = notes
        .verdict
        .filter(|_| settled)
        .map(|(square, verdict)| (motion::placement(&game.board), square, verdict));
    if board.honoured.with_untracked(|before| *before == now) {
        return;
    }
    board.honoured.set(now);
    if let Some((_, square, verdict)) = now {
        // Going back through a game does not play its scenes again.
        let honour = if undone {
            Honour::Badge
        } else {
            state.honour_of(verdict)
        };
        if let Some(sound) = SfxKind::of_honour(honour) {
            music::play_sound(state, handles, sound);
        }
        engine::begin_motion(state, Motion::Acclaim { square, honour });
    }
}

/// Where the last move went.
fn last_to(game: &GameState) -> Square {
    *game.last_move_squares.last().unwrap_or(&Square::A1)
}

/// A piece that does not breathe is drawn as at this time.
const HAND_STILL: f64 = 820.0;

/// The squares beside a mated king to which it cannot go, without those of its own pieces.
fn closed_to(board: &types::Board, king: Square, mates: Square) -> Vec<Square> {
    let near = |a: u8, b: u8| a.abs_diff(b) <= 1;
    let own = board.piece_on(king).map(|(_, side)| side);
    Square::ALL
        .into_iter()
        .filter(|square| near(square.file(), king.file()) && near(square.rank(), king.rank()))
        .filter(|square| *square != mates)
        .filter(|square| *square == king || board.piece_on(*square).map(|(_, side)| side) != own)
        .collect()
}

/// Notices when the position, the side it is seen from or the chosen piece became another one
/// without a move, and has the pieces walk there.
fn follow(state: AppState, game: &GameState) {
    let board = state.board;
    let now = Shown {
        pieces: motion::placement(&game.board),
        flipped: game.flipped,
        picked: game.selected_square,
        number: board.motion_number.get_untracked(),
    };
    let before = board.shown.get_untracked();
    if before.as_ref() == Some(&now) {
        return;
    }
    let editing = board.editing.get_untracked();
    let (pieces, flipped, picked, number) = match &before {
        Some(before) => (before.pieces, before.flipped, before.picked, before.number),
        None => ([None; 64], now.flipped, None, now.number),
    };
    if !editing && number == now.number && (pieces != now.pieces || flipped != now.flipped) {
        let arrange = Arrange::between(&pieces, &now.pieces, flipped != now.flipped);
        engine::begin_motion(state, Motion::Arrange(arrange.into()));
    }
    if let Some(square) = now.picked.filter(|_| picked != now.picked) {
        engine::begin_motion(state, Motion::Pick { square });
    }
    let number = board.motion_number.get_untracked();
    board.shown.set(Some(Shown { number, ..now }));
}

/// What a board showed the last time it was drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pieces: motion::Placement,
    flipped: bool,
    picked: Option<Square>,
    /// The number of the last motion that had begun.
    number: u64,
}

/// Dots on the squares a chosen piece can go to, and rings around what it can take. They have
/// `grown` to their size, from 0 to 1.
fn targets(
    painter: &mut Painter<'_, '_>,
    game: &GameState,
    grown: f64,
    taken: impl Fn(Square) -> bool,
) {
    hints(painter, &game.legal_highlights, grown, taken);
}

fn hints(
    painter: &mut Painter<'_, '_>,
    squares: &[Square],
    grown: f64,
    taken: impl Fn(Square) -> bool,
) {
    let ink = Color::from_rgba8(20, 20, 20, (56.0 * grown) as u8);
    let style = painter.look.hints;
    for square in squares {
        let rect = painter.rect(*square);
        let size = rect.width();
        if style == MoveHints::Squares {
            let inner = rect.inset(-size * (0.5 - 0.44 * grown));
            let strength = if taken(*square) { 78.0 } else { 44.0 };
            let ink = Color::from_rgba8(20, 20, 20, (strength * grown) as u8);
            let round = RoundedRect::from_rect(inner, size * 0.10);
            painter.cx.fill(&round, ink, 0.0);
        } else if style == MoveHints::Rings && !taken(*square) {
            let line = Stroke::new((size * 0.05).round().max(2.0));
            let ring = Circle::new(rect.center(), size * 0.15 * grown);
            painter.cx.stroke(&ring, ink, &line);
        } else if taken(*square) {
            let line = Stroke::new((size * 0.08).round());
            painter.cx.stroke(
                &Circle::new(rect.center(), size * (0.50 - 0.06 * grown)),
                ink,
                &line,
            );
        } else {
            painter
                .cx
                .fill(&Circle::new(rect.center(), size * 0.155 * grown), ink, 0.0);
        }
    }
}

/// Circles a person has drawn around squares.
fn marks(painter: &mut Painter<'_, '_>, game: &GameState) {
    for (square, hue) in &game.marks {
        let rect = painter.rect(*square);
        let line = Stroke::new((rect.width() * 0.07).round().max(2.0));
        let ring = Circle::new(rect.center(), rect.width() * 0.45);
        let fill = color(arrows::mark_color(*hue, 0.85));
        painter.cx.stroke(&ring, fill, &line);
    }
}

/// The square under a point of the board's view.
pub fn square_at(geom: BoardGeom, flipped: bool, (x, y): (f64, f64)) -> Option<Square> {
    let local = ((x - geom.origin_x) as f32, (y - geom.origin_y) as f32);
    let (row, col) = game::point_to_display(local.0, local.1, geom.square() as f32)?;
    Some(game::display_to_square(row, col, flipped))
}

/// The piece of the promotion choice under a point.
pub fn promotion_at(
    geom: BoardGeom,
    flipped: bool,
    pieces: &[Piece],
    target: Square,
    point: (f64, f64),
) -> Option<Piece> {
    let square = square_at(geom, flipped, point)?;
    let cell = square_display(square, flipped);
    let mut offered = pieces.iter().enumerate();
    offered
        .find(|(index, _)| promotion_cell(target, flipped, *index) == cell)
        .map(|(_, piece)| *piece)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mated_king_is_closed_in_by_the_squares_it_cannot_reach() {
        types::init();
        let board = types::Board::from_fen("1n1Rkb1r/p4ppp/4q3/4p1B1/4P3/8/PPP2PPP/2K5 b k - 1 17")
            .expect("a position");
        let mut closed = closed_to(&board, Square::E8, Square::D8);
        closed.sort();
        assert_eq!(closed, [Square::D7, Square::E7, Square::E8]);
    }

    #[test]
    fn a_person_is_not_shown_the_move_that_the_engine_expects() {
        let settings = AppSettings {
            ponder_arrow: true,
            draw_arrows: true,
            ..AppSettings::default()
        };
        let without = AppSettings {
            draw_arrows: false,
            ..settings.clone()
        };
        assert!(is_shown(ArrowRole::EngineBest, &settings, true));
        assert!(!is_shown(ArrowRole::EngineBest, &without, true));
        assert!(is_shown(ArrowRole::User, &without, false));
        assert!(!is_shown(ArrowRole::Ponder, &settings, false));
        assert!(!is_shown(ArrowRole::Coach, &settings, false));
        assert!(is_shown(ArrowRole::Ponder, &settings, true));
        assert!(is_shown(ArrowRole::User, &settings, false));
    }

    #[test]
    fn display_mapping_roundtrips() {
        for flipped in [false, true] {
            for square in Square::ALL {
                let (row, col) = square_display(square, flipped);
                assert_eq!(game::display_to_square(row, col, flipped), square);
            }
        }
    }

    #[test]
    fn a_promotion_is_chosen_beside_the_pawn_and_inside_the_board() {
        let geom = layout::board_geom(800.0, 800.0);
        for (target, flipped) in [
            (Square::A8, false),
            (Square::H8, true),
            (Square::C1, false),
            (Square::D1, true),
        ] {
            // In Antichess a pawn can become a king too.
            let pieces = [
                Piece::Queen,
                Piece::Knight,
                Piece::Rook,
                Piece::Bishop,
                Piece::King,
            ];
            for (index, piece) in pieces.into_iter().enumerate() {
                let (row, col) = promotion_cell(target, flipped, index);
                assert!(row < 8 && col < 8);
                let point = (
                    geom.origin_x + (col as f64 + 0.5) * geom.square(),
                    geom.origin_y + (row as f64 + 0.5) * geom.square(),
                );
                assert_eq!(
                    promotion_at(geom, flipped, &pieces, target, point),
                    Some(piece)
                );
            }
            let first = promotion_cell(target, flipped, 0);
            assert_eq!(first, square_display(target, flipped));
        }
        assert_eq!(
            promotion_at(geom, false, &[Piece::Queen], Square::A8, (790.0, 790.0)),
            None
        );
    }

    #[test]
    fn a_piece_is_drawn_on_whole_pixels_in_steps_of_two() {
        for size in [41.0, 62.0, 63.3, 70.1] {
            let rect = piece_rect(Rect::new(10.0, 20.0, 10.0 + size, 20.0 + size), 1.0);
            assert_eq!(rect.width() % 2.0, 0.0);
            assert_eq!((rect.x0.fract(), rect.y0.fract()), (0.0, 0.0));
            assert!(rect.width() < size);
        }
    }
}
