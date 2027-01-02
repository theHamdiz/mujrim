//! Animation timing and system motion helpers for the GUI.

use types::chess_move::MoveFlag;

use super::acclaim::{self, Honour};
use super::settings::{CaptureAnimStyle, PieceAnimStyle};

/// Piece / capture animation pacing controlled from settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimPace {
    Fast,
    Normal,
    Slow,
}

impl AnimPace {
    pub const ALL: [Self; 3] = [Self::Fast, Self::Normal, Self::Slow];

    pub fn from_setting(value: i32) -> Self {
        match value {
            0 => Self::Fast,
            2 => Self::Slow,
            _ => Self::Normal,
        }
    }

    pub const fn to_setting(self) -> i32 {
        match self {
            Self::Fast => 0,
            Self::Normal => 1,
            Self::Slow => 2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Normal => "Normal",
            Self::Slow => "Slow",
        }
    }

    /// How many times longer than at the normal pace everything takes.
    pub fn scale(self) -> f32 {
        match self {
            Self::Fast => 0.55,
            Self::Normal => 1.0,
            Self::Slow => 1.75,
        }
    }

    /// How long a piece is under way. Long moves take a little longer than short ones.
    fn travel(self, squares: f64) -> f64 {
        self.of(150.0 + 11.0 * squares)
    }

    /// How long a captured piece takes to go. The next move does not wait for it.
    fn effect(self, style: CaptureAnimStyle) -> f64 {
        self.of(match style {
            CaptureAnimStyle::Instant => 0.0,
            CaptureAnimStyle::Knock => 560.0,
            CaptureAnimStyle::Slice | CaptureAnimStyle::Vortex => 600.0,
            CaptureAnimStyle::Shatter | CaptureAnimStyle::Explosion => 660.0,
            CaptureAnimStyle::Fire | CaptureAnimStyle::Dust => 800.0,
        })
    }

    /// A time at this pace, in milliseconds.
    fn of(self, millis: f64) -> f64 {
        millis * f64::from(self.scale())
    }
}

impl std::fmt::Display for AnimPace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Fast at first, slow into the square.
pub fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// The pull that makes a cubic go `beyond` its end, as a part of the way.
fn pull_for(beyond: f64) -> f64 {
    let past = |pull: f64| 4.0 * pull.powi(3) / (27.0 * (pull + 1.0).powi(2));
    let (mut low, mut high) = (0.0, 4.0);
    for _ in 0..24 {
        let middle = (low + high) / 2.0;
        if past(middle) < beyond {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// Like [`ease_out`], but `beyond` (a part of the way) past the end and back.
fn ease_past(t: f64, beyond: f64) -> f64 {
    let pull = pull_for(beyond);
    let back = t.clamp(0.0, 1.0) - 1.0;
    1.0 + (pull + 1.0) * back.powi(3) + pull * back.powi(2)
}

fn ease_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (6.0 * t - 15.0) + 10.0)
}

/// How something is drawn beside the way it stands. Places are squares of the board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub at: (f64, f64),
    pub scale: (f64, f64),
    /// Clockwise, in radians.
    pub turn: f64,
    pub alpha: f64,
}

impl Pose {
    pub const REST: Self = Self {
        at: (0.0, 0.0),
        scale: (1.0, 1.0),
        turn: 0.0,
        alpha: 1.0,
    };
}

/// Where a moving piece is, in rows and columns of the board as it is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PieceFlight {
    pub row: f64,
    pub col: f64,
    pub scale: f64,
    /// How far above the board it is, from 0 to 1.
    pub lift: f64,
    /// How far it leans, clockwise in radians.
    pub turn: f64,
}

/// When a piece that strikes reaches its square, as a part of its way.
const STRUCK: f64 = 0.72;

/// A piece that `strikes` takes a run-up, gains speed until it hits, and comes to rest.
pub fn piece_flight(
    style: PieceAnimStyle,
    strikes: bool,
    t: f64,
    (from_row, from_col): (f64, f64),
    (to_row, to_col): (f64, f64),
) -> PieceFlight {
    let t = t.clamp(0.0, 1.0);
    let squares = (to_row - from_row).hypot(to_col - from_col).max(1.0);
    let at = |part: f64, scale: f64, lift: f64, turn: f64| PieceFlight {
        row: from_row + (to_row - from_row) * part,
        col: from_col + (to_col - from_col) * part,
        scale,
        lift,
        turn,
    };
    let way = ((to_col - from_col) / squares).clamp(-1.0, 1.0);
    if strikes && matches!(style, PieceAnimStyle::Slide | PieceAnimStyle::Bounce) {
        return if t < STRUCK {
            let run = t / STRUCK;
            let pull = pull_for(0.16 / squares);
            let part = run * run * ((pull + 1.0) * run - pull);
            let lift = 0.45 * (std::f64::consts::PI * run).sin();
            at(part, 1.0 + 0.07 * lift, lift, 0.20 * way * run * run)
        } else {
            let rest = (t - STRUCK) / (1.0 - STRUCK);
            let past = 0.09 / squares * (std::f64::consts::PI * rest).sin() * (1.0 - rest);
            at(1.0 + past, 1.0, 0.0, 0.20 * way * (1.0 - ease_out(rest)))
        };
    }
    match style {
        PieceAnimStyle::Instant => at(1.0, 1.0, 0.0, 0.0),
        PieceAnimStyle::Slide => at(ease_out(t), 1.0, 0.0, 0.0),
        PieceAnimStyle::Arc => {
            let height = (std::f64::consts::PI * t).sin();
            let lean = 0.13 * way * (std::f64::consts::TAU * t).sin();
            at(ease_in_out(t), 1.0 + 0.16 * height, height, lean)
        }
        // A twelfth of a square, however far the piece came.
        PieceAnimStyle::Bounce => at(ease_past(t, 0.08 / squares), 1.0, 0.0, 0.0),
        PieceAnimStyle::Warp if t < 0.5 => at(0.0, 1.0 - ease_out(t * 2.0), 0.0, 2.2 * t),
        PieceAnimStyle::Warp => {
            let back = t * 2.0 - 1.0;
            at(1.0, ease_past(back, 0.08), 0.0, 1.1 * (back - 1.0))
        }
    }
}

/// A piece that a move takes off the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub piece: types::Piece,
    pub color: types::Color,
    /// Beside the target square when a pawn is taken in passing.
    pub square: types::Square,
}

impl Taken {
    /// How much its end shakes the board, around 1.
    pub fn weight(&self) -> f64 {
        match self.piece {
            types::Piece::Pawn => 0.6,
            types::Piece::Knight | types::Piece::Bishop => 0.85,
            types::Piece::Rook => 1.0,
            _ => 1.2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveSlide {
    pub piece: types::Piece,
    pub color: types::Color,
    pub from: types::Square,
    pub to: types::Square,
    pub taken: Option<Taken>,
    pub rook_from: Option<types::Square>,
    pub rook_to: Option<types::Square>,
    /// What an explosion takes along, the piece that set it off first.
    pub blown: [Option<Taken>; 9],
    /// What a pawn becomes when it arrives.
    pub promoted: Option<types::Piece>,
    /// The king that stands in check afterwards.
    pub checked: Option<types::Square>,
    pub mate: bool,
    /// Whether the piece was carried to its square by hand and is there already.
    pub dropped: bool,
    /// Whether the move is taken back.
    pub undone: bool,
    /// Set for a move so strong that its piece leaps to its square.
    pub leaps: Option<Honour>,
}

/// What the board shows a moment after a move was made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// How far the piece is on its way, from 0 to 1.
    pub travel: f64,
    /// How far a captured piece is gone, from 0 to 1.
    pub gone: f64,
    /// The time since the blow, or `None` before it.
    pub struck: Option<f64>,
    /// How far the piece has settled on its square, from 0 to 1. `None` while it is under way.
    pub landed: Option<f64>,
    /// How far a pawn has become another piece.
    pub promoted: f64,
    /// How far the alarm about a check has gone.
    pub checked: f64,
    /// How far a king that is mated has fallen.
    pub fallen: f64,
    /// How far the board has celebrated the mate.
    pub won: f64,
}

/// How pieces move, as the settings say.
#[derive(Clone, Copy, Debug)]
pub struct Manner {
    pub pace: AnimPace,
    pub piece: PieceAnimStyle,
    pub capture: CaptureAnimStyle,
}

fn part_of(time: f64, whole: f64) -> f64 {
    if time < 0.0 {
        0.0
    } else if whole <= 0.0 {
        1.0
    } else {
        (time / whole).min(1.0)
    }
}

impl MoveSlide {
    /// The same way back. What was taken is there again at once.
    pub fn backwards(self) -> Option<Self> {
        if self.from == self.to {
            return None;
        }
        Some(Self {
            from: self.to,
            to: self.from,
            taken: None,
            blown: [None; 9],
            rook_from: self.rook_to,
            rook_to: self.rook_from,
            promoted: None,
            checked: None,
            mate: false,
            undone: true,
            leaps: None,
            ..self
        })
    }

    fn squares(&self) -> f64 {
        let files = f64::from(self.from.file()) - f64::from(self.to.file());
        let ranks = f64::from(self.from.rank()) - f64::from(self.to.rank());
        files.hypot(ranks).max(1.0)
    }

    /// Whether the piece itself is gone after the move.
    pub fn explodes(&self) -> bool {
        self.blown[0].is_some()
    }

    pub fn strikes(&self) -> bool {
        self.taken.is_some()
    }

    fn travel(&self, manner: Manner) -> f64 {
        if self.dropped || manner.piece == PieceAnimStyle::Instant {
            0.0
        } else if self.leaps.is_some() {
            manner.pace.of(acclaim::LEAP)
        } else {
            let run_up = if self.strikes() { 1.35 } else { 1.0 };
            run_up * manner.pace.travel(self.squares())
        }
    }

    /// When the moving piece touches the captured one.
    fn contact(&self, manner: Manner) -> f64 {
        if self.leaps.is_some() {
            return self.travel(manner);
        }
        let squares = self.squares();
        let touches = |t: f64| {
            let flight = piece_flight(manner.piece, true, t, (0.0, 0.0), (0.0, squares));
            flight.col >= squares - 0.45
        };
        let first = (0..=100)
            .map(|step| f64::from(step) / 100.0)
            .find(|t| touches(*t));
        self.travel(manner) * first.unwrap_or(1.0)
    }

    /// For a few frames after the blow nothing moves, which gives it its force.
    fn hold(&self, manner: Manner) -> f64 {
        match self.taken {
            _ if self.leaps.is_some() => 0.0,
            Some(taken) if self.travel(manner) > 0.0 => manner.pace.of(34.0 * taken.weight()),
            _ => 0.0,
        }
    }

    fn arrives(&self, manner: Manner) -> f64 {
        self.travel(manner) + self.hold(manner)
    }

    /// When a mated king strikes the board and when the winner is crowned, in milliseconds.
    pub fn mate_beats(&self, manner: Manner) -> [f64; 2] {
        [acclaim::KING_HITS, acclaim::CROWNED]
            .map(|beat| self.arrives(manner) + manner.pace.of(beat))
    }

    /// Milliseconds until everything stands still.
    pub fn lasts(&self, manner: Manner) -> f64 {
        let mut ends = self.arrives(manner);
        if self.taken.is_some() {
            ends = ends.max(self.contact(manner) + manner.pace.effect(manner.capture));
        }
        if manner.piece != PieceAnimStyle::Instant {
            let pace = manner.pace;
            ends = ends.max(self.arrives(manner) + pace.of(LANDING));
            if self.promoted.is_some() {
                ends = ends.max(self.arrives(manner) + pace.of(PROMOTION));
            }
            if self.mate {
                ends = ends.max(self.arrives(manner) + pace.of(acclaim::MATE_LASTS));
            } else if self.checked.is_some() {
                ends = ends.max(self.arrives(manner) + pace.of(ALARM));
            }
        }
        ends
    }

    pub fn moment(&self, manner: Manner, millis: f64) -> Moment {
        let pace = manner.pace;
        let (contact, hold) = (self.contact(manner), self.hold(manner));
        let moving = if millis < contact {
            millis
        } else {
            (millis - hold).max(contact)
        };
        let since = millis - self.arrives(manner);
        let quiet = manner.piece == PieceAnimStyle::Instant;
        let after = |begins: f64, lasts: f64| {
            if quiet {
                1.0
            } else {
                part_of(since - pace.of(begins), pace.of(lasts))
            }
        };
        Moment {
            travel: part_of(moving, self.travel(manner)),
            gone: part_of(millis - contact, pace.effect(manner.capture)),
            struck: (self.taken.is_some() && millis >= contact).then_some(millis - contact),
            landed: (since >= 0.0).then(|| after(0.0, LANDING)),
            promoted: after(0.0, PROMOTION),
            checked: after(0.0, ALARM),
            fallen: after(FALL_WAITS, FALL),
            won: after(0.0, acclaim::MATE_LASTS),
        }
    }
}

const LANDING: f64 = 170.0;
const PROMOTION: f64 = 460.0;
const ALARM: f64 = 520.0;
const FALL_WAITS: f64 = 140.0;
const FALL: f64 = 620.0;

/// A piece that comes down on its square gives a little, like something with weight.
pub fn landing(slide: &MoveSlide, style: PieceAnimStyle, landed: f64) -> Pose {
    let force = match style {
        _ if slide.strikes() => 0.13,
        PieceAnimStyle::Arc => 0.11,
        _ if slide.dropped => 0.07,
        PieceAnimStyle::Instant => 0.0,
        _ => 0.03,
    };
    let rest = 1.0 - landed;
    let give = force * rest * rest * (10.0 * landed).cos();
    let carried = if slide.dropped {
        0.12 * (1.0 - ease_out(landed * 1.6))
    } else {
        0.0
    };
    let scale = (1.0 + carried + give, 1.0 + carried - give);
    Pose {
        // It stands on its foot and not on its middle.
        at: (0.0, 0.42 * give),
        scale,
        ..Pose::REST
    }
}

/// How far a blow moves the board, in squares.
pub fn shake(struck: f64, weight: f64, push: (f64, f64)) -> (f64, f64) {
    let length = push.0.hypot(push.1).max(1e-6);
    let size = 0.045 * weight * (-struck / 75.0).exp() * (struck / 13.0).cos();
    if struck > 420.0 {
        return (0.0, 0.0);
    }
    (size * push.0 / length, size * push.1 / length)
}

/// A king in check, a part of the alarm after the move.
pub fn alarmed(checked: f64) -> Pose {
    let size = 0.055 * (1.0 - checked).powi(2);
    Pose {
        at: (size * (checked * 34.0).sin(), 0.0),
        ..Pose::REST
    }
}

/// A piece in the hand, `millis` after it was taken up: a little larger, and breathing.
pub fn held(millis: f64) -> Pose {
    const BEAT: f64 = 820.0;
    let size = 1.0
        + 0.10 * ease_out(part_of(millis, 110.0))
        + 0.035 * (std::f64::consts::TAU * millis / BEAT).sin();
    Pose {
        scale: (size, size),
        ..Pose::REST
    }
}

/// A mated king that falls over its foot, to the left if there is no room on the right.
pub fn falling(fallen: f64, leftwards: bool) -> Pose {
    // It falls faster and faster, and bounces once.
    let hits = 0.68;
    let part = if fallen < hits {
        (fallen / hits).powi(2)
    } else {
        let bounce = (fallen - hits) / (1.0 - hits);
        1.0 - 0.10 * (std::f64::consts::PI * bounce).sin()
    };
    // The middle of the piece, from the edge of the foot that it turns over.
    let (x, y): (f64, f64) = (-0.20, -0.36);
    let middle = |turn: f64| {
        let (sin, cos) = turn.sin_cos();
        (x * cos - y * sin - x, x * sin + y * cos - y)
    };
    let turn = part * std::f64::consts::FRAC_PI_2;
    let (to_x, to_y) = middle(turn);
    let (end_x, end_y) = middle(std::f64::consts::FRAC_PI_2);
    let way = if leftwards { -1.0 } else { 1.0 };
    Pose {
        // It slides back as it falls, and lies in the middle of its square.
        at: (way * (to_x - end_x * part), to_y - end_y * part),
        turn: way * turn,
        ..Pose::REST
    }
}

/// Another position on the board, which its pieces walk to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arrange {
    pub walks: Vec<Walk>,
    /// The board was turned around, so every piece crosses it.
    pub turned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Walk {
    pub piece: types::Piece,
    pub color: types::Color,
    /// `None` for a piece that was not there before.
    pub from: Option<types::Square>,
    /// `None` for a piece that is no longer there.
    pub to: Option<types::Square>,
}

pub type Placement = [Option<(types::Piece, types::Color)>; 64];

pub fn placement(board: &types::Board) -> Placement {
    types::Square::ALL.map(|square| board.piece_on(square))
}

impl Arrange {
    const LASTS: f64 = 360.0;
    /// How much later the last piece starts than the first.
    const SPREAD: f64 = 170.0;

    /// Gives every piece of `after` the nearest piece of its kind in `before`.
    pub fn between(before: &Placement, after: &Placement, turned: bool) -> Self {
        let far = |from: types::Square, to: types::Square| {
            let files = i32::from(from.file()) - i32::from(to.file());
            let ranks = i32::from(from.rank()) - i32::from(to.rank());
            files * files + ranks * ranks
        };
        let mut left = *before;
        let mut walks = Vec::new();
        let mut waiting = Vec::new();
        for (index, square) in types::Square::ALL.into_iter().enumerate() {
            let Some((piece, color)) = after[index] else {
                continue;
            };
            if left[index] == after[index] {
                left[index] = None;
                let (from, to) = (Some(square), Some(square));
                walks.push(Walk {
                    piece,
                    color,
                    from,
                    to,
                });
            } else {
                waiting.push((square, piece, color));
            }
        }
        for (to, piece, color) in waiting {
            let from = types::Square::ALL
                .into_iter()
                .enumerate()
                .filter(|(index, _)| left[*index] == Some((piece, color)))
                .min_by_key(|(_, from)| far(*from, to));
            if let Some((index, _)) = from {
                left[index] = None;
            }
            walks.push(Walk {
                piece,
                color,
                from: from.map(|(_, square)| square),
                to: Some(to),
            });
        }
        let gone = types::Square::ALL.into_iter().zip(left);
        walks.extend(gone.filter_map(|(square, kind)| {
            kind.map(|(piece, color)| Walk {
                piece,
                color,
                from: Some(square),
                to: None,
            })
        }));
        Self { walks, turned }
    }

    /// Whether there is anything to see.
    pub fn is_still(&self) -> bool {
        !self.turned && self.walks.iter().all(|walk| walk.from == walk.to)
    }

    pub fn lasts(&self, manner: Manner) -> f64 {
        if manner.piece == PieceAnimStyle::Instant || self.is_still() {
            0.0
        } else {
            manner.pace.of(Self::LASTS + Self::SPREAD)
        }
    }

    /// Where a piece is when it has gone `part` of its way, in rows and columns. When the board is
    /// `turned`, the pieces swing around its middle and do not meet there.
    pub fn between_squares(
        from: (f64, f64),
        to: (f64, f64),
        turned: bool,
        part: f64,
    ) -> (f64, f64) {
        const MIDDLE: f64 = 3.5;
        let across = (from.0 + to.0 - 2.0 * MIDDLE).hypot(from.1 + to.1 - 2.0 * MIDDLE) < 1e-6;
        if !(turned && across) {
            return (
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            );
        }
        let (row, col) = (from.0 - MIDDLE, from.1 - MIDDLE);
        let (sin, cos) = (std::f64::consts::PI * part).sin_cos();
        // The corners run along the edge of the board and do not leave it.
        let near = 1.0 / (sin.abs() + cos.abs());
        (
            MIDDLE + near * (row * cos + col * sin),
            MIDDLE + near * (col * cos - row * sin),
        )
    }

    /// How far a piece is on its way after `millis`, and how it looks there. `at` is its column
    /// on the board as it is shown: new pieces arrive from the middle outwards.
    pub fn step(walk: &Walk, column: f64, manner: Manner, millis: f64) -> (f64, Pose) {
        let waits = if walk.from == walk.to {
            0.0
        } else {
            (column - 3.5).abs() / 3.5 * Self::SPREAD
        };
        let t = part_of(millis - manner.pace.of(waits), manner.pace.of(Self::LASTS));
        match (walk.from, walk.to) {
            (Some(_), Some(_)) => (ease_in_out(t), Pose::REST),
            (None, _) => {
                let size = ease_past(t, 0.10).max(0.01);
                let pose = Pose {
                    at: (0.0, -0.55 * (1.0 - ease_out(t))),
                    scale: (0.6 + 0.4 * size, 0.6 + 0.4 * size),
                    turn: 0.0,
                    alpha: (t * 2.5).min(1.0),
                };
                (1.0, pose)
            }
            (_, None) => {
                let size = 1.0 - 0.45 * ease_out(t);
                let pose = Pose {
                    scale: (size, size),
                    alpha: 1.0 - ease_out(t),
                    ..Pose::REST
                };
                (0.0, pose)
            }
        }
    }
}

/// Everything that can go on over a board.
#[derive(Clone, Debug, PartialEq)]
pub enum Motion {
    Move(MoveSlide),
    Arrange(std::rc::Rc<Arrange>),
    /// A piece let go where it cannot stand returns from there, in rows and columns as shown.
    Back {
        square: types::Square,
        from: (f64, f64),
    },
    /// A piece was chosen, and the squares it can go to appear.
    Pick {
        square: types::Square,
    },
    /// The verdict about the last move appears.
    Acclaim {
        square: types::Square,
        honour: Honour,
    },
}

impl Motion {
    /// Whether it goes on beside the others and does not end them.
    pub fn is_beside(&self) -> bool {
        matches!(self, Self::Pick { .. } | Self::Acclaim { .. })
    }

    pub fn lasts(&self, manner: Manner) -> f64 {
        match self {
            Self::Move(slide) => slide.lasts(manner),
            Self::Arrange(arrange) => arrange.lasts(manner),
            Self::Back { .. } | Self::Pick { .. } | Self::Acclaim { .. }
                if manner.piece == PieceAnimStyle::Instant =>
            {
                0.0
            }
            Self::Pick { .. } => manner.pace.of(150.0),
            Self::Acclaim { honour, .. } => manner.pace.of(honour.lasts()),
            Self::Back { .. } => manner.pace.of(190.0),
        }
    }

    /// Where a returning piece is between the place it was let go and `home`.
    pub fn back((row, col): (f64, f64), home: (f64, f64), t: f64) -> (f64, f64) {
        let part = ease_past(t, 0.03);
        (row + (home.0 - row) * part, col + (home.1 - col) * part)
    }
}

/// One of the things that go on, and since when.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub motion: Motion,
    pub millis: f64,
    /// A later move was made: only what it left behind is still shown.
    pub past: bool,
}

/// Where the rook of a castling stands and where it goes.
pub fn castle_rook_squares(
    board: &types::Board,
    mv: types::Move,
) -> Option<(types::Square, types::Square)> {
    let (_, color) = board.piece_on(mv.from).filter(|_| mv.is_castling())?;
    let short = mv.flag == MoveFlag::KingCastle;
    Some((
        board.castling_rook_from(color, short),
        types::Board::castling_rook_landing(color, short),
    ))
}

/// Where the piece of a move ends up. In Chess960 a king castles by going onto its rook.
pub fn lands(mv: types::Move) -> types::Square {
    if !mv.is_castling() {
        return mv.to;
    }
    let color = if mv.from.rank() == 0 {
        types::Color::White
    } else {
        types::Color::Black
    };
    types::Board::castling_king_landing(color, mv.flag == MoveFlag::KingCastle)
}

/// The squares that are marked after a move: where its piece came from and where it is.
pub fn touched(mv: types::Move) -> Vec<types::Square> {
    let to = lands(mv);
    if mv.from == mv.to && mv.dropped().is_some() {
        vec![to]
    } else {
        vec![mv.from, to]
    }
}

/// What blows up when `mover` arrives on `to`: everything that was there before and is not
/// afterwards. The captured piece has an end of its own.
fn blown(
    board: &types::Board,
    after: &types::Board,
    mv: types::Move,
    taken: Taken,
) -> [Option<Taken>; 9] {
    let mut blown = [None; 9];
    if after.piece_on(mv.to).is_some() {
        return blown;
    }
    let at = |square: types::Square, from: types::Square| {
        let (piece, color) = board.piece_on(from)?;
        Some(Taken {
            piece,
            color,
            square,
        })
    };
    let around = types::Square::ALL.into_iter().filter(|&square| {
        square != mv.from && square != taken.square && after.piece_on(square).is_none()
    });
    let all = std::iter::once(at(mv.to, mv.from)).chain(around.map(|square| at(square, square)));
    for (place, gone) in blown.iter_mut().zip(all.filter(Option::is_some)) {
        *place = gone;
    }
    blown
}

pub fn en_passant_capture_square(mv: types::Move) -> Option<types::Square> {
    if mv.flag != MoveFlag::EnPassant {
        return None;
    }
    Some(types::Square::from_file_rank(mv.to.file(), mv.from.rank()))
}

/// What `mv` will show on the board it is about to be played on.
pub fn move_slide(board: &types::Board, mv: types::Move) -> Option<MoveSlide> {
    let (piece, color) = match mv.dropped() {
        Some(piece) => (piece, board.side_to_move),
        None => board.piece_on(mv.from)?,
    };
    let mut after = board.clone();
    after.make_move(mv);
    let checked = super::logic::checked_king(&after);
    // In Chess960 it may stand where it goes.
    let rook = castle_rook_squares(board, mv).filter(|(from, to)| from != to);
    let to = lands(mv);
    let square = en_passant_capture_square(mv).unwrap_or(mv.to);
    let taken = board
        .piece_on(square)
        .filter(|(_, other)| *other != color)
        .map(|(piece, color)| Taken {
            piece,
            color,
            square,
        });
    Some(MoveSlide {
        piece,
        color,
        from: mv.from,
        to,
        taken,
        blown: taken.map_or([None; 9], |taken| blown(board, &after, mv, taken)),
        rook_from: rook.map(|(from, _)| from),
        rook_to: rook.map(|(_, to)| to),
        promoted: after
            .piece_on(to)
            .map(|(now, _)| now)
            .filter(|now| *now != piece),
        checked,
        mate: checked.is_some() && super::logic::is_mated(&after),
        // A piece out of the hand comes down on its square.
        dropped: mv.dropped().is_some(),
        undone: false,
        leaps: None,
    })
}

/// The same for a move that has just been played on `board`.
pub fn move_slide_after(board: &types::Board, mv: types::Move) -> Option<MoveSlide> {
    let mut before = board.clone();
    before.unmake_move(mv);
    move_slide(&before, mv)
}

#[cfg(test)]
mod tests {
    use types::Square;

    use super::*;
    use crate::app_core::settings::{CaptureAnimStyle, PieceAnimStyle};

    fn slide(uci: &str, fen: &str) -> MoveSlide {
        types::init();
        let mut board = types::Board::from_fen(fen).expect("a position");
        let moves = board.generate_legal_moves();
        let mv = moves.iter().find(|mv| mv.to_uci() == uci).expect("legal");
        let before = move_slide(&board, *mv).expect("a piece");
        board.make_move(*mv);
        assert_eq!(move_slide_after(&board, *mv), Some(before));
        before
    }

    fn manner(piece: PieceAnimStyle, capture: CaptureAnimStyle) -> Manner {
        Manner {
            pace: AnimPace::Normal,
            piece,
            capture,
        }
    }

    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
    const TRADE: &str = "rnbqkbnr/ppp1pppp/8/3p4/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2";

    #[test]
    fn pace_changes_how_long_everything_takes() {
        let slide = slide("e4d5", TRADE);
        let lasts = |pace| {
            let manner = manner(PieceAnimStyle::Slide, CaptureAnimStyle::Shatter);
            slide.lasts(Manner { pace, ..manner })
        };
        assert!(lasts(AnimPace::Fast) < lasts(AnimPace::Normal));
        assert!(lasts(AnimPace::Slow) > lasts(AnimPace::Normal));
        for pace in AnimPace::ALL {
            assert_eq!(AnimPace::from_setting(pace.to_setting()), pace);
        }
    }

    #[test]
    fn every_flight_starts_and_ends_on_its_squares() {
        for style in PieceAnimStyle::ALL {
            let at = |t| piece_flight(style, false, t, (7.0, 4.0), (4.0, 1.0));
            let end = at(1.0);
            assert!((end.row - 4.0).abs() < 1e-3, "{style}: {end:?}");
            assert!((end.col - 1.0).abs() < 1e-3, "{style}: {end:?}");
            assert!((end.scale - 1.0).abs() < 1e-9, "{style}: {end:?}");
            assert!(end.lift.abs() < 1e-9, "{style}: {end:?}");
            if style != PieceAnimStyle::Instant {
                let start = at(0.0);
                assert!((start.row - 7.0).abs() < 1e-3, "{style}: {start:?}");
            }
        }
    }

    #[test]
    fn a_bounce_goes_a_little_too_far_whatever_the_distance() {
        for squares in [1.0, 3.0, 7.0] {
            let farthest = (0..=100)
                .map(|t| {
                    let t = f64::from(t) / 100.0;
                    piece_flight(PieceAnimStyle::Bounce, false, t, (0.0, 0.0), (0.0, squares)).col
                })
                .fold(0.0, f64::max);
            assert!(
                (farthest - squares - 0.08).abs() < 0.01,
                "{farthest} of {squares}"
            );
        }
    }

    #[test]
    fn a_captured_piece_stands_until_it_is_touched() {
        let slide = slide("e4d5", TRADE);
        let taken = slide.taken.expect("a pawn");
        assert_eq!(
            (taken.piece, taken.square),
            (types::Piece::Pawn, types::Square::D5)
        );
        for style in CaptureAnimStyle::ALL {
            let manner = manner(PieceAnimStyle::Slide, style);
            assert_eq!(slide.moment(manner, 0.0).gone, 0.0, "{style}");
            let end = slide.moment(manner, slide.lasts(manner));
            assert_eq!((end.travel, end.gone), (1.0, 1.0), "{style}");
        }
    }

    #[test]
    fn a_piece_dropped_by_hand_does_not_travel_again() {
        let mut slide = slide("e4d5", TRADE);
        slide.dropped = true;
        let manner = manner(PieceAnimStyle::Slide, CaptureAnimStyle::Shatter);
        let start = slide.moment(manner, 0.0);
        assert_eq!(start.travel, 1.0);
        assert!(slide.moment(manner, 50.0).gone > 0.0);
        assert!(slide.lasts(manner) > 0.0);
    }

    #[test]
    fn a_strike_gathers_speed_and_holds_still_when_it_hits() {
        let way = |strikes, t| {
            piece_flight(PieceAnimStyle::Slide, strikes, t, (0.0, 0.0), (0.0, 3.0)).col
        };
        let least = (0..100)
            .map(|t| way(true, f64::from(t) / 100.0))
            .fold(0.0, f64::min);
        assert!((least + 0.16).abs() < 0.02, "the run-up is {least}");
        assert!(way(false, 0.1) > 0.0);
        let slide = slide("e4d5", TRADE);
        let manner = manner(PieceAnimStyle::Slide, CaptureAnimStyle::Knock);
        let hits = slide.contact(manner);
        let (now, later) = (
            slide.moment(manner, hits),
            slide.moment(manner, hits + slide.hold(manner) * 0.9),
        );
        assert_eq!(now.travel, later.travel);
        assert!(later.gone > now.gone && now.struck == Some(0.0));
    }

    #[test]
    fn a_turning_board_keeps_its_pieces_apart_and_on_it() {
        let corner = ((0.0, 0.0), (7.0, 7.0));
        let middle = ((3.0, 3.0), (4.0, 4.0));
        for step in 0..=20 {
            let part = f64::from(step) / 20.0;
            let at = |(from, to)| Arrange::between_squares(from, to, true, part);
            let (far, near) = (at(corner), at(middle));
            assert!((-0.3..=7.3).contains(&far.0) && (-0.3..=7.3).contains(&far.1));
            assert!((far.0 - near.0).hypot(far.1 - near.1) > 2.0);
        }
        let end = Arrange::between_squares(corner.0, corner.1, true, 1.0);
        assert!((end.0 - 7.0).abs() < 1e-9 && (end.1 - 7.0).abs() < 1e-9);
        let half = Arrange::between_squares((0.0, 0.0), (2.0, 4.0), false, 0.5);
        assert_eq!(half, (1.0, 2.0));
    }

    #[test]
    fn a_landing_ends_at_rest() {
        let slide = slide("e4d5", TRADE);
        for style in PieceAnimStyle::ALL {
            assert_eq!(landing(&slide, style, 1.0), Pose::REST, "{style}");
        }
        assert_eq!(alarmed(1.0), Pose::REST);
        assert_eq!(shake(500.0, 1.0, (1.0, 0.0)), (0.0, 0.0));
    }

    #[test]
    fn check_and_mate_are_known_from_the_move() {
        let check = slide("e1e8", "6k1/5p2/8/8/8/8/8/4R1K1 w - - 0 1");
        assert_eq!(
            (check.checked, check.mate),
            (Some(types::Square::G8), false)
        );
        let mate = slide("e1e8", "6k1/5ppp/8/8/8/8/8/4R1K1 w - - 0 1");
        assert!(mate.mate);
        let manner = manner(PieceAnimStyle::Slide, CaptureAnimStyle::Knock);
        assert!(mate.lasts(manner) > check.lasts(manner));
        assert!(mate.backwards().is_some_and(|back| back.checked.is_none()));
        // It lies within its square, whichever way it fell.
        for leftwards in [false, true] {
            let pose = falling(1.0, leftwards);
            assert!(pose.at.0.abs() < 1e-9 && pose.at.1.abs() < 1e-9, "{pose:?}");
            assert!((pose.turn.abs() - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        }
        assert_eq!(falling(0.0, false), Pose::REST);
    }

    #[test]
    fn a_held_piece_breathes_and_is_never_smaller_than_it_was() {
        assert_eq!(held(0.0), Pose::REST);
        let sizes: Vec<f64> = (1..400)
            .map(|step| held(f64::from(step) * 10.0).scale.0)
            .collect();
        assert!(sizes.iter().all(|size| (1.0..1.15).contains(size)));
        let later = &sizes[100..];
        assert!(later.iter().any(|size| *size > 1.13));
        assert!(later.iter().any(|size| *size < 1.07));
    }

    #[test]
    fn pieces_walk_to_the_nearest_place_of_their_kind() {
        types::init();
        let at = |fen| placement(&types::Board::from_fen(fen).expect("a position"));
        let before = at("4k3/8/8/8/8/8/P6P/4K3 w - - 0 1");
        let after = at("4k3/8/8/8/7P/8/P7/3K3N w - - 0 1");
        let arrange = Arrange::between(&before, &after, false);
        let walk = |to| {
            let found = arrange.walks.iter().find(|walk| walk.to == Some(to));
            found.expect("a piece").from
        };
        assert_eq!(walk(types::Square::H4), Some(types::Square::H2));
        assert_eq!(walk(types::Square::A2), Some(types::Square::A2));
        assert_eq!(walk(types::Square::D1), Some(types::Square::E1));
        assert_eq!(walk(types::Square::H1), None);
        let gone = Arrange::between(&after, &before, false);
        assert!(gone.walks.iter().any(|walk| walk.to.is_none()));
        assert!(Arrange::between(&before, &before, false).is_still());
        assert!(!Arrange::between(&before, &before, true).is_still());
        let manner = manner(PieceAnimStyle::Slide, CaptureAnimStyle::Knock);
        for walk in &gone.walks {
            let (part, pose) = Arrange::step(walk, 7.0, manner, gone.lasts(manner));
            let shown = if walk.to.is_some() { 1.0 } else { 0.0 };
            assert!((part - shown).abs() < 1e-9 && (pose.alpha - shown).abs() < 1e-9);
        }
    }

    #[test]
    fn a_king_of_chess960_lands_beside_its_rook() {
        // The king goes onto the rook, and both end where they do in chess.
        let castle = slide("e1f1", "4k3/8/8/8/8/8/8/R3KR2 w FA - 0 1");
        assert_eq!((castle.from, castle.to), (Square::E1, Square::G1));
        assert_eq!(castle.rook_from.zip(castle.rook_to), None);
        assert!(!castle.strikes());
        let short = slide("b1h1", "4k3/8/8/8/8/8/8/RK5R w HA - 0 1");
        assert_eq!(short.to, Square::G1);
        assert_eq!(
            short.rook_from.zip(short.rook_to),
            Some((Square::H1, Square::F1))
        );
    }

    #[test]
    fn a_piece_out_of_the_hand_comes_down_on_its_square() {
        let drop = slide("N@f3", "crazyhouse 4k3/8/8/8/8/8/8/4K3[N] w - - 0 1");
        assert_eq!((drop.from, drop.to), (Square::F3, Square::F3));
        assert_eq!(drop.piece, types::Piece::Knight);
        assert!(drop.dropped && !drop.strikes());
        assert!(drop.backwards().is_none(), "it only goes away");
    }

    #[test]
    fn an_explosion_takes_everything_around_it_but_pawns() {
        let blow = slide(
            "d1d7",
            "atomic rnbqkbnr/pppp1ppp/8/8/8/8/PPP1PPPP/RNBQKBNR w KQkq - 0 1",
        );
        assert!(blow.explodes() && blow.strikes());
        let gone: Vec<Square> = blow
            .blown
            .iter()
            .flatten()
            .map(|gone| gone.square)
            .collect();
        // The queen itself, and what stood on the last row. The pawns beside it stay.
        assert_eq!(gone, [Square::D7, Square::C8, Square::D8, Square::E8]);
        assert!(!blow.mate, "a king that is gone does not fall");
        let quiet = slide(
            "e2e4",
            "atomic rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        );
        assert!(!quiet.explodes());
    }

    #[test]
    fn castling_takes_the_rook_along_and_a_pawn_is_taken_in_passing() {
        let castle = slide("e1g1", "4k3/8/8/8/8/8/8/4K2R w K - 0 1");
        assert_eq!(castle.rook_from, Some(types::Square::H1));
        assert_eq!(castle.rook_to, Some(types::Square::F1));
        assert_eq!(castle.taken, None);
        let passing = slide("e5d6", "4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 2");
        assert_eq!(
            passing.taken.map(|taken| taken.square),
            Some(types::Square::D5)
        );
        assert_eq!(slide("e2e4", START).taken, None);
        // A pawn stays a pawn until it has arrived.
        let queen = slide("a7a8q", "4k3/P7/8/8/8/8/8/4K3 w - - 0 1");
        assert_eq!(queen.piece, types::Piece::Pawn);
        assert_eq!(queen.promoted, Some(types::Piece::Queen));
    }
}
