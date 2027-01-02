//! Annotation arrow types and geometry (framework-free).

use mujrim_study::board_marks::{ArrowRole, BoardArrow, MarkColor};

use super::palette::Rgba;
use super::player_lists::NamedArrow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrowShape {
    Smart,
    Straight,
}

impl ArrowShape {
    pub const ALL: [Self; 2] = [Self::Smart, Self::Straight];
}

impl std::fmt::Display for ArrowShape {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Smart => "Bent for knights",
            Self::Straight => "Straight",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrowColor {
    Orange,
    Green,
    Blue,
    Red,
}

impl ArrowColor {
    pub const ALL: [Self; 4] = [Self::Orange, Self::Green, Self::Blue, Self::Red];

    pub const fn to_mark(self) -> MarkColor {
        match self {
            Self::Orange => MarkColor::Orange,
            Self::Green => MarkColor::Green,
            Self::Blue => MarkColor::Blue,
            Self::Red => MarkColor::Red,
        }
    }
}

impl std::fmt::Display for ArrowColor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Orange => "Orange",
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::Red => "Red",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrowSize {
    Slim,
    Normal,
    Bold,
}

impl ArrowSize {
    pub const ALL: [Self; 3] = [Self::Slim, Self::Normal, Self::Bold];

    pub const fn scale(self) -> f32 {
        match self {
            Self::Slim => 0.68,
            Self::Normal => 1.0,
            Self::Bold => 1.35,
        }
    }
}

impl std::fmt::Display for ArrowSize {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Slim => "Slim",
            Self::Normal => "Normal",
            Self::Bold => "Bold",
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ArrowAppearance {
    pub shape: ArrowShape,
    pub size: ArrowSize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Strong enough to be seen on every board, and never pure.
pub fn mark_color(color: MarkColor, opacity: f32) -> Rgba {
    let (r, g, b) = match color {
        MarkColor::Orange => (0.89, 0.53, 0.15),
        MarkColor::Green => (0.40, 0.65, 0.10),
        MarkColor::Blue => (0.18, 0.46, 0.72),
        MarkColor::Red => (0.76, 0.24, 0.22),
        MarkColor::Purple => (0.52, 0.36, 0.68),
        MarkColor::Cyan => (0.16, 0.56, 0.60),
        MarkColor::Gold => (0.80, 0.62, 0.17),
        MarkColor::Gray => (0.42, 0.44, 0.48),
    };
    Rgba::rgba(r, g, b, opacity)
}

pub fn sq_center(file: u8, rank: u8, sq_size: f32, flipped: bool) -> Point {
    let display_col = if flipped { 7 - file } else { file } as f32;
    let display_row = if flipped { rank } else { 7 - rank } as f32;
    Point::new(
        display_col * sq_size + sq_size * 0.5,
        display_row * sq_size + sq_size * 0.5,
    )
}

/// The number of a move, in the middle of its arrow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepBadge {
    pub center: Point,
    pub step: u8,
    pub color: MarkColor,
}

/// Half the width of a badge, in squares.
pub const BADGE_RADIUS: f32 = 0.15;

/// The numbers of the arrows. One that would cover another moves along its arrow.
pub fn step_badges(
    arrows: &[BoardArrow],
    sq_size: f32,
    flipped: bool,
    shape: ArrowShape,
) -> Vec<StepBadge> {
    let mut badges: Vec<StepBadge> = Vec::new();
    for arrow in arrows {
        let Some(step) = arrow.step.filter(|_| arrow.role.shows_step()) else {
            continue;
        };
        let (from, corner, to) = arrow_path(arrow, sq_size, flipped, shape);
        let along = |part: f32| add(from, scale_pt(sub(to, from), part));
        let places = [0.5, 0.34, 0.68].map(|part| match corner {
            Some(corner) if part == 0.5 => corner,
            Some(corner) => add(corner, scale_pt(sub(from, corner), part)),
            None => along(part),
        });
        let free = |place: &Point| {
            let apart = 1.8 * BADGE_RADIUS * sq_size;
            badges
                .iter()
                .all(|badge| length(sub(badge.center, *place)) >= apart)
        };
        badges.push(StepBadge {
            center: places.into_iter().find(free).unwrap_or(places[0]),
            step,
            color: arrow.color,
        });
    }
    badges
}

/// The start, the bend of a knight's move and the end.
fn arrow_path(
    arrow: &BoardArrow,
    sq_size: f32,
    flipped: bool,
    shape: ArrowShape,
) -> (Point, Option<Point>, Point) {
    let from = sq_center(arrow.from.file(), arrow.from.rank(), sq_size, flipped);
    let to = sq_center(arrow.to.file(), arrow.to.rank(), sq_size, flipped);
    let files = arrow.to.file().abs_diff(arrow.from.file());
    let ranks = arrow.to.rank().abs_diff(arrow.from.rank());
    let bends = shape == ArrowShape::Smart && files + ranks == 3 && files * ranks == 2;
    // A knight goes the long way first.
    let corner = bends.then(|| {
        if files > ranks {
            Point::new(to.x, from.y)
        } else {
            Point::new(from.x, to.y)
        }
    });
    (from, corner, to)
}

/// The names beside an arrow, each on a line of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct NameTag {
    pub center: Point,
    /// The height of a line.
    pub line: f32,
    pub names: Vec<String>,
}

/// The size of the letters of a tag.
pub fn tag_letters(sq_size: f32) -> f32 {
    (sq_size * 0.13).clamp(9.0, 15.0)
}

/// The last name alone, short enough for a board with such squares.
fn short_name(name: &str, sq_size: f32) -> String {
    // A letter is about 0.6 times as wide as it is high.
    let room = ((sq_size * 1.15) / (tag_letters(sq_size) * 0.6)) as usize;
    let last = name.split_whitespace().next_back().unwrap_or(name);
    if last.chars().count() <= room {
        return last.to_owned();
    }
    let mut short: String = last.chars().take(room.saturating_sub(1).max(1)).collect();
    short.push('…');
    short
}

/// The names stand on the last square of an arrow, or in its middle where others stand there.
pub fn name_tags(played: &[NamedArrow], sq_size: f32, flipped: bool) -> Vec<NameTag> {
    let line = tag_letters(sq_size) * 1.25;
    let lines = ((sq_size * 0.7 / line) as usize).clamp(2, 4);
    let center = |square: types::Square| sq_center(square.file(), square.rank(), sq_size, flipped);
    let mut taken: Vec<types::Square> = Vec::new();
    let mut tags = Vec::with_capacity(played.len());
    for arrow in played {
        let shown = if arrow.names.len() > lines {
            lines - 1
        } else {
            arrow.names.len()
        };
        let mut names = arrow.names[..shown]
            .iter()
            .map(|name| short_name(name, sq_size))
            .collect::<Vec<_>>();
        if arrow.names.len() > shown {
            names.push(format!("+{}", arrow.names.len() - shown));
        }
        let (from, to) = (center(arrow.from), center(arrow.to));
        let center = if taken.contains(&arrow.to) {
            add(from, scale_pt(sub(to, from), 0.5))
        } else {
            // Under the head of the arrow, and never below the board.
            let half = line * (names.len() as f32 + 0.3) * 0.5;
            let below = to.y + sq_size * 0.16 + half;
            Point::new(to.x, below.min(sq_size * 8.0 - half))
        };
        taken.push(arrow.to);
        tags.push(NameTag {
            center,
            line,
            names,
        });
    }
    tags
}

pub fn hit_step_badge(
    arrows: &[BoardArrow],
    local_x: f32,
    local_y: f32,
    sq_size: f32,
    flipped: bool,
    shape: ArrowShape,
) -> Option<u8> {
    // A little more than what is drawn, as it is small.
    let radius = sq_size * BADGE_RADIUS * 1.2;
    let near =
        |badge: &StepBadge| length(sub(Point::new(local_x, local_y), badge.center)) <= radius;
    step_badges(arrows, sq_size, flipped, shape)
        .into_iter()
        .rev()
        .find(near)
        .map(|badge| badge.step)
}

pub fn user_arrow(from: types::Square, to: types::Square, color: ArrowColor) -> BoardArrow {
    BoardArrow::new(from, to, color.to_mark(), ArrowRole::User)
}

/// An arrow as a single outline, so that it has the same colour everywhere.
#[derive(Debug, Clone)]
pub struct ArrowGeometry {
    pub outline: Vec<Point>,
    pub fill: Rgba,
}

pub fn arrow_geometry(
    arrow: &BoardArrow,
    sq_size: f32,
    flipped: bool,
    appearance: ArrowAppearance,
) -> Option<ArrowGeometry> {
    let (from, corner, to) = arrow_path(arrow, sq_size, flipped, appearance.shape);
    let outline = arrow_outline(from, corner, to, sq_size, appearance.size.scale())?;
    Some(ArrowGeometry {
        outline,
        fill: mark_color(arrow.color, arrow.resolved_opacity()),
    })
}

/// The outline of an arrow that leaves the piece on its first square free and ends in the
/// middle of the last.
fn arrow_outline(
    from: Point,
    corner: Option<Point>,
    to: Point,
    square: f32,
    scale: f32,
) -> Option<Vec<Point>> {
    let start_gap = square * 0.36;
    let half = square * 0.075 * scale;
    let head_half = square * (0.085 + 0.095 * scale);
    let head_length = head_half * 1.75;
    let bend = square * 0.26;
    let turn = corner.unwrap_or(to);
    let first = normalize(sub(turn, from))?;
    let last = normalize(sub(to, corner.unwrap_or(from)))?;
    // The middle of the shaft, with the direction at each point.
    let start = add(from, scale_pt(first, start_gap));
    let neck = sub(to, scale_pt(last, head_length));
    let mut middle = vec![(start, first)];
    if let Some(corner) = corner {
        const STEPS: usize = 12;
        let enter = sub(corner, scale_pt(first, bend));
        let center = add(enter, scale_pt(last, bend));
        for step in 0..=STEPS {
            let angle = std::f32::consts::FRAC_PI_2 * step as f32 / STEPS as f32;
            let (sin, cos) = angle.sin_cos();
            let from_center = sub(scale_pt(first, sin * bend), scale_pt(last, cos * bend));
            let along = add(scale_pt(first, cos), scale_pt(last, sin));
            middle.push((add(center, from_center), along));
        }
    }
    middle.push((neck, last));
    let side = |(point, along): &(Point, Point), distance: f32| {
        add(*point, scale_pt(Point::new(-along.y, along.x), distance))
    };
    let mut outline: Vec<Point> = middle.iter().map(|at| side(at, half)).collect();
    let corners = [
        side(&(neck, last), head_half),
        to,
        side(&(neck, last), -head_half),
    ];
    let shoulders = (side(&(neck, last), half), side(&(neck, last), -half));
    let soft = square * 0.035;
    outline.extend(rounded(shoulders.0, corners[0], corners[1], soft));
    outline.extend(rounded(corners[0], corners[1], corners[2], soft));
    outline.extend(rounded(corners[1], corners[2], shoulders.1, soft));
    outline.extend(middle.iter().rev().map(|at| side(at, -half)));
    // The round end behind the piece.
    let back = half * 0.9;
    let end = (start, first);
    outline.extend((1..8).map(|step| {
        let (sin, cos) = (std::f32::consts::PI * step as f32 / 8.0).sin_cos();
        add(side(&end, -half * cos), scale_pt(first, -back * sin))
    }));
    Some(outline)
}

/// A corner between two others, `radius` off its tip on both sides.
fn rounded(before: Point, corner: Point, after: Point, radius: f32) -> Vec<Point> {
    let toward = |other: Point| {
        let way = sub(other, corner);
        let whole = length(way).max(1e-3);
        add(corner, scale_pt(way, (radius / whole).min(0.5)))
    };
    let (start, end) = (toward(before), toward(after));
    (0..=5)
        .map(|step| {
            let t = step as f32 / 5.0;
            let one = add(scale_pt(start, 1.0 - t), scale_pt(corner, t));
            let two = add(scale_pt(corner, 1.0 - t), scale_pt(end, t));
            add(scale_pt(one, 1.0 - t), scale_pt(two, t))
        })
        .collect()
}

fn add(a: Point, b: Point) -> Point {
    Point::new(a.x + b.x, a.y + b.y)
}

fn sub(a: Point, b: Point) -> Point {
    Point::new(a.x - b.x, a.y - b.y)
}

fn scale_pt(a: Point, s: f32) -> Point {
    Point::new(a.x * s, a.y * s)
}

fn length(a: Point) -> f32 {
    (a.x * a.x + a.y * a.y).sqrt()
}

fn normalize(a: Point) -> Option<Point> {
    let len = length(a);
    (len > 1.0).then(|| scale_pt(a, 1.0 / len))
}

/// Eval-graph polyline in unit space (x in 0..width, y in 0..height).
pub fn eval_graph_points(scores: &[Option<i32>], width: f32, height: f32) -> Vec<Point> {
    scores
        .iter()
        .enumerate()
        .filter_map(|(index, score)| {
            let score = (*score)?;
            let x = if scores.len() <= 1 {
                width * 0.5
            } else {
                index as f32 * width / (scores.len() - 1) as f32
            };
            let normalized = (score as f32 / 450.0).tanh();
            let y = height * (0.5 - normalized * 0.44);
            Some(Point::new(x, y))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sq_center_not_flipped() {
        let sq_size = 80.0;
        let p = sq_center(0, 0, sq_size, false);
        assert!((p.x - 40.0).abs() < 0.01);
        assert!((p.y - (7.0 * 80.0 + 40.0)).abs() < 0.01);
        let p = sq_center(7, 7, sq_size, false);
        assert!((p.x - (7.0 * 80.0 + 40.0)).abs() < 0.01);
        assert!((p.y - 40.0).abs() < 0.01);
    }

    #[test]
    fn test_sq_center_flipped() {
        let sq_size = 80.0;
        let p = sq_center(0, 0, sq_size, true);
        assert!((p.x - (7.0 * 80.0 + 40.0)).abs() < 0.01);
        assert!((p.y - 40.0).abs() < 0.01);
    }

    fn numbered(to: types::Square, step: u8) -> BoardArrow {
        BoardArrow::new(types::Square::E2, to, MarkColor::Orange, ArrowRole::Gambit).with_step(step)
    }

    #[test]
    fn a_number_is_clicked_where_it_stands() {
        types::init();
        let arrows = [
            numbered(types::Square::E4, 3),
            numbered(types::Square::D5, 4),
        ];
        for flipped in [false, true] {
            for badge in step_badges(&arrows, 64.0, flipped, ArrowShape::Smart) {
                let hit = |x, y| hit_step_badge(&arrows, x, y, 64.0, flipped, ArrowShape::Smart);
                assert_eq!(hit(badge.center.x, badge.center.y), Some(badge.step));
                assert_eq!(hit(badge.center.x, badge.center.y + 30.0), None);
            }
        }
    }

    #[test]
    fn numbers_stand_on_their_arrows_and_do_not_cover_each_other() {
        types::init();
        let arrows = [1, 2, 3].map(|step| numbered(types::Square::E4, step));
        let badges = step_badges(&arrows, 100.0, false, ArrowShape::Smart);
        for (index, one) in badges.iter().enumerate() {
            for other in &badges[index + 1..] {
                let apart = length(sub(one.center, other.center));
                assert!(apart >= 170.0 * BADGE_RADIUS, "{one:?} {other:?}");
            }
            assert_eq!(one.center.x, sq_center(4, 1, 100.0, false).x);
        }
        // That of a knight stands in the bend.
        let knight = BoardArrow::new(
            types::Square::G1,
            types::Square::F3,
            MarkColor::Green,
            ArrowRole::EngineBest,
        );
        let badges = step_badges(&[knight.with_step(1)], 100.0, false, ArrowShape::Smart);
        assert_eq!(badges[0].center, sq_center(6, 2, 100.0, false));
    }

    #[test]
    fn user_arrow_maps_settings_color() {
        let arrow = user_arrow(
            types::Square::from_index(12),
            types::Square::from_index(28),
            ArrowColor::Blue,
        );
        assert_eq!(arrow.color, MarkColor::Blue);
        assert_eq!(arrow.role, ArrowRole::User);
    }

    #[test]
    fn eval_graph_accepts_sparse_and_decisive_scores() {
        let scores = [None, Some(0), Some(42), Some(30_000), Some(-30_000)];
        let points = eval_graph_points(&scores, 100.0, 40.0);
        assert_eq!(points.len(), 4);
        assert!((30_000_f32 / 450.0).tanh() <= 1.0);
    }

    fn outline(from: types::Square, to: types::Square, size: ArrowSize) -> Vec<Point> {
        let appearance = ArrowAppearance {
            shape: ArrowShape::Smart,
            size,
        };
        let arrow = user_arrow(from, to, ArrowColor::Orange);
        arrow_geometry(&arrow, 100.0, false, appearance)
            .expect("an arrow")
            .outline
    }

    /// Whether a point is inside, by the parity of the edges to its right.
    fn covers(outline: &[Point], at: Point) -> bool {
        let edges = outline.iter().zip(outline.iter().cycle().skip(1));
        let crossed = edges.filter(|(a, b)| {
            (a.y > at.y) != (b.y > at.y) && at.x < (b.x - a.x) * (at.y - a.y) / (b.y - a.y) + a.x
        });
        crossed.count() % 2 == 1
    }

    #[test]
    fn an_arrow_leaves_its_piece_free_and_ends_on_the_target() {
        types::init();
        for size in ArrowSize::ALL {
            for (from, to) in [
                (types::Square::A1, types::Square::A5),
                (types::Square::C1, types::Square::H6),
                (types::Square::G1, types::Square::F3),
                (types::Square::E2, types::Square::E3),
            ] {
                let shape = outline(from, to, size);
                let start = sq_center(from.file(), from.rank(), 100.0, false);
                let end = sq_center(to.file(), to.rank(), 100.0, false);
                let nearest = |point: Point| {
                    let far = shape.iter().map(|at| length(sub(*at, point)));
                    far.fold(f32::MAX, f32::min)
                };
                assert!(!covers(&shape, start), "{from:?}{to:?}");
                assert!(nearest(start) > 25.0, "{from:?}{to:?}");
                assert!(nearest(end) < 5.0, "{from:?}{to:?}");
            }
        }
    }

    #[test]
    fn a_knight_arrow_bends_once_and_never_crosses_itself() {
        types::init();
        for (from, to) in [
            (types::Square::G1, types::Square::F3),
            (types::Square::B8, types::Square::C6),
            (types::Square::D4, types::Square::B3),
            (types::Square::D4, types::Square::F5),
        ] {
            let shape = outline(from, to, ArrowSize::Bold);
            let count = shape.len();
            let edge = |index: usize| (shape[index], shape[(index + 1) % count]);
            let side = |(a, b): (Point, Point), at: Point| {
                (b.x - a.x) * (at.y - a.y) - (b.y - a.y) * (at.x - a.x)
            };
            for one in 0..count {
                for other in one + 2..count {
                    if (other + 1) % count == one {
                        continue;
                    }
                    let (first, second) = (edge(one), edge(other));
                    let crossed = side(first, second.0) * side(first, second.1) < -1e-2
                        && side(second, first.0) * side(second, first.1) < -1e-2;
                    assert!(!crossed, "{from:?}{to:?}: edges {one} and {other}");
                }
            }
        }
    }

    fn played(from: &str, to: &str, names: &[&str]) -> NamedArrow {
        let square = |name: &str| -> types::Square { name.parse().expect("a square") };
        NamedArrow {
            from: square(from),
            to: square(to),
            names: names.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[test]
    fn names_stand_on_the_last_square_and_make_room_for_others() {
        let arrows = [
            played("e2", "e4", &["Ada", "Bo", "Cy", "Di", "Ed", "Flo"]),
            played("c4", "d5", &["Gil"]),
            played("e4", "d5", &["Hal"]),
        ];
        for (size, flipped) in [(112.0, false), (40.0, true)] {
            let tags = name_tags(&arrows, size, flipped);
            let to = sq_center(4, 3, size, flipped);
            assert!((tags[0].center.x - to.x).abs() < 0.01);
            assert!(tags[0].center.y > to.y && tags[0].center.y < to.y + size);
            let more = tags[0].names.last().expect("a line");
            let shown = tags[0].names.len() - 1;
            assert_eq!(*more, format!("+{}", 6 - shown));
            assert!(length(sub(tags[1].center, tags[2].center)) > size * 0.4);
        }
    }

    #[test]
    fn a_long_name_is_cut_to_the_board() {
        assert_eq!(short_name("Bo", 112.0), "Bo");
        assert_eq!(short_name("Magnus Carlsen", 50.0), "Carlsen");
        let cut = short_name("somebody_with_a_long_name", 50.0);
        assert!(cut.ends_with('…') && cut.chars().count() < 12, "{cut}");
    }
}
