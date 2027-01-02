//! How a board looks beyond its theme: colours, material, frame, marks and pieces.

use std::fmt::{Display, Formatter};
use std::sync::LazyLock;

use super::palette::{BoardTheme, Rgba, ThemeColors};

/// A type whose values are chosen from a list, each with a name for people.
macro_rules! choice {
    ($(#[$about:meta])* $name:ident { $first:ident => $first_label:literal, $($value:ident => $label:literal),+ $(,)? }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            #[default]
            $first,
            $($value),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[Self::$first, $(Self::$value),+];
        }

        impl Display for $name {
            fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
                f.write_str(match self {
                    Self::$first => $first_label,
                    $(Self::$value => $label),+
                })
            }
        }
    };
}

choice! {
    /// The colours of the squares.
    SquareColors {
        Theme => "Theme",
        Blue => "Blue",
        Green => "Green",
        Brown => "Brown",
        Grey => "Grey",
        Ice => "Ice",
        Slate => "Slate",
        Olive => "Olive",
        Sand => "Sand",
        Rosewood => "Rosewood",
        Coral => "Coral",
        Plum => "Plum",
        Teal => "Teal",
        Newsprint => "Newsprint",
        Night => "Night",
        Own => "Your own",
    }
}

choice! {
    /// What is seen through the squares.
    Ground {
        Solid => "Nothing",
        App => "The background",
        Own => "Your picture",
    }
}

choice! {
    /// What the squares seem to be made of.
    Material {
        Plain => "Plain",
        Wood => "Wood",
        Marble => "Marble",
        Hatched => "Hatched",
        Bevelled => "Bevelled",
        Stone => "Stone",
        Leather => "Leather",
        Linen => "Linen",
        Metal => "Metal",
        Glass => "Glass",
    }
}

choice! {
    BoardFrame {
        None => "None",
        Thin => "Thin",
        Wide => "Wide",
    }
}

impl BoardFrame {
    /// Its width on the screen.
    pub const fn px(self) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Thin => 6.0,
            Self::Wide => 22.0,
        }
    }
}

choice! {
    /// How the squares of the last move are marked.
    MoveMark {
        Filled => "Filled",
        Outline => "Outline",
        Corners => "Corners",
    }
}

choice! {
    /// How the squares are shown that a chosen piece can go to.
    MoveHints {
        Dots => "Dots",
        Rings => "Rings",
        Squares => "Squares",
    }
}

choice! {
    /// How a king in check is marked.
    CheckMark {
        Glow => "Glow",
        Filled => "Filled",
        Ring => "Ring",
    }
}

choice! {
    /// What is seen of the pieces, for those who train without looking.
    PiecesShown {
        All => "Shown",
        Discs => "Discs",
        Hidden => "Hidden",
    }
}

choice! {
    /// The colour of a mark on the board.
    Hue {
        Usual => "Usual",
        Yellow => "Yellow",
        Green => "Green",
        Blue => "Blue",
        Orange => "Orange",
        Red => "Red",
        Grey => "Grey",
    }
}

impl Hue {
    pub const fn color(self) -> Option<Rgba> {
        Some(match self {
            Self::Usual => return None,
            Self::Yellow => Rgba::rgb(0.965, 0.855, 0.243),
            Self::Green => Rgba::rgb(0.404, 0.745, 0.349),
            Self::Blue => Rgba::rgb(0.263, 0.635, 0.886),
            Self::Orange => Rgba::rgb(0.953, 0.573, 0.204),
            Self::Red => Rgba::rgb(0.851, 0.325, 0.290),
            Self::Grey => Rgba::rgb(0.443, 0.467, 0.494),
        })
    }
}

/// A colour that is written as `#rrggbb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Shade(pub [u8; 3]);

impl Shade {
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.trim().trim_start_matches('#');
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        let [_, r, g, b] = value.to_be_bytes();
        Some(Self([r, g, b]))
    }

    pub fn color(self) -> Rgba {
        let [r, g, b] = self.0.map(|part| f32::from(part) / 255.0);
        Rgba::rgb(r, g, b)
    }

    pub fn of(color: Rgba) -> Self {
        let part = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self([part(color.r), part(color.g), part(color.b)])
    }
}

impl Display for Shade {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl TryFrom<String> for Shade {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text).ok_or_else(|| format!("'{text}' is not a colour like #8ca2ad"))
    }
}

impl From<Shade> for String {
    fn from(shade: Shade) -> Self {
        shade.to_string()
    }
}

impl SquareColors {
    /// The light and the dark squares. The theme and a person's own colours are not known here.
    const fn pair(self) -> Option<(Shade, Shade)> {
        let (light, dark) = match self {
            Self::Theme | Self::Own => return None,
            Self::Blue => ([222, 230, 238], [110, 148, 184]),
            Self::Green => ([236, 238, 214], [112, 148, 88]),
            Self::Brown => ([238, 217, 184], [176, 134, 100]),
            Self::Grey => ([214, 214, 214], [140, 140, 142]),
            Self::Ice => ([232, 242, 246], [150, 188, 206]),
            Self::Slate => ([196, 204, 212], [88, 102, 118]),
            Self::Olive => ([226, 222, 190], [134, 132, 82]),
            Self::Sand => ([246, 234, 206], [212, 178, 128]),
            Self::Rosewood => ([232, 204, 182], [140, 72, 62]),
            Self::Coral => ([248, 224, 212], [226, 128, 104]),
            Self::Plum => ([230, 218, 230], [136, 104, 142]),
            Self::Teal => ([214, 232, 228], [72, 138, 134]),
            Self::Newsprint => ([242, 241, 236], [176, 175, 168]),
            Self::Night => ([112, 120, 134], [52, 58, 70]),
        };
        Some((Shade(light), Shade(dark)))
    }
}

/// The least and the greatest size of the board and of its pieces, in percent.
pub const BOARD_PERCENT: (i32, i32) = (60, 100);
pub const PIECE_PERCENT: (i32, i32) = (70, 100);
/// How much can be seen through the squares while they still differ.
pub const GROUND_PERCENT: (i32, i32) = (10, 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BoardLook {
    pub colors: SquareColors,
    pub own_light: Shade,
    pub own_dark: Shade,
    pub material: Material,
    pub frame: BoardFrame,
    pub round_corners: bool,
    pub ground: Ground,
    /// How much of it is seen through the squares, in percent.
    pub ground_percent: i32,
    /// Goes up with each new picture of the person.
    pub ground_edition: u32,
    /// The share of its place that the board takes.
    pub board_percent: i32,
    /// The size of the pieces, where 100 is their usual one.
    pub piece_percent: i32,
    pub pieces: PiecesShown,
    pub last_move: MoveMark,
    pub last_move_hue: Hue,
    pub hints: MoveHints,
    pub check: CheckMark,
    pub premove_hue: Hue,
}

impl Default for BoardLook {
    fn default() -> Self {
        Self {
            colors: SquareColors::Theme,
            own_light: Shade([236, 226, 208]),
            own_dark: Shade([120, 136, 120]),
            material: Material::Plain,
            frame: BoardFrame::None,
            round_corners: true,
            ground: Ground::Solid,
            ground_percent: 35,
            ground_edition: 0,
            board_percent: 100,
            piece_percent: 100,
            pieces: PiecesShown::All,
            last_move: MoveMark::Filled,
            last_move_hue: Hue::Usual,
            hints: MoveHints::Dots,
            check: CheckMark::Glow,
            premove_hue: Hue::Usual,
        }
    }
}

/// A board that is set up with one press: its colours, what it is made of, and its frame.
#[derive(Clone, Copy, Debug)]
pub struct Design {
    pub name: &'static str,
    colors: SquareColors,
    material: Material,
    frame: BoardFrame,
}

impl Design {
    pub const fn apply(&self, look: &mut BoardLook) {
        look.colors = self.colors;
        look.material = self.material;
        look.frame = self.frame;
    }

    /// Whether `look` is this design.
    pub fn is(&self, look: &BoardLook) -> bool {
        (look.colors, look.material, look.frame) == (self.colors, self.material, self.frame)
    }
}

pub const DESIGNS: [Design; 12] = {
    use BoardFrame::{None, Thin, Wide};
    use {Material as M, SquareColors as C};
    const fn design(name: &'static str, colors: C, material: M, frame: BoardFrame) -> Design {
        Design {
            name,
            colors,
            material,
            frame,
        }
    }
    [
        design("Walnut", C::Brown, M::Wood, Wide),
        design("Maple", C::Sand, M::Wood, Thin),
        design("Mahogany", C::Rosewood, M::Wood, Wide),
        design("Carrara", C::Grey, M::Marble, Wide),
        design("Malachite", C::Green, M::Marble, Thin),
        design("Slate", C::Slate, M::Stone, Thin),
        design("Club", C::Olive, M::Leather, Wide),
        design("Travel", C::Teal, M::Linen, None),
        design("Steel", C::Blue, M::Metal, Thin),
        design("Ice", C::Ice, M::Glass, None),
        design("Midnight", C::Night, M::Glass, Thin),
        design("Book", C::Newsprint, M::Hatched, Thin),
    ]
};

const PREMOVE: Rgba = Rgba::rgb(0.80, 0.27, 0.24);

impl BoardLook {
    /// The colours of a board in `theme`.
    pub fn colors(&self, theme: BoardTheme) -> ThemeColors {
        let pair = match self.colors {
            SquareColors::Own => Some((self.own_light, self.own_dark)),
            named => named.pair(),
        };
        let mut colors = theme.colors();
        if let Some((light, dark)) = pair {
            (colors.light, colors.dark) = (light.color(), dark.color());
        }
        let usual = Hue::Yellow.color().filter(|_| pair.is_some());
        if let Some(hue) = self.last_move_hue.color().or(usual) {
            colors.last_light = marked(colors.light, hue);
            colors.last_dark = marked(colors.dark, hue);
        }
        colors
    }

    /// The colours on the board of the window. With something behind the squares light ones are
    /// lighter and dark ones darker, so that they still differ.
    pub fn seen_colors(&self, theme: BoardTheme) -> ThemeColors {
        let mut colors = self.colors(theme);
        let apart = (1.0 - self.square_density()) * 1.3;
        colors.light = colors.light.mix(Rgba::rgb(1.0, 1.0, 1.0), apart);
        colors.dark = colors.dark.mix(Rgba::rgb(0.0, 0.0, 0.0), apart);
        colors
    }

    /// Begins a person's own colours with those that are on the board now.
    pub fn start_own(&mut self, theme: BoardTheme) {
        if self.colors != SquareColors::Own {
            let now = self.colors(theme);
            self.own_light = Shade::of(now.light);
            self.own_dark = Shade::of(now.dark);
            self.colors = SquareColors::Own;
        }
    }

    /// Whether the two colours of the squares can be told apart.
    pub fn is_clear(&self, theme: BoardTheme) -> bool {
        let colors = self.colors(theme);
        colors.light.contrast(colors.dark) >= 1.25
    }

    pub fn premove_color(&self) -> Rgba {
        self.premove_hue.color().unwrap_or(PREMOVE)
    }

    /// The colour of the frame, and of letters that stand on it.
    pub fn frame_colors(&self, theme: BoardTheme) -> (Rgba, Rgba) {
        let colors = self.colors(theme);
        let frame = colors.dark.mix(Rgba::rgb(0.05, 0.05, 0.06), 0.62);
        (frame, frame.mix(Rgba::rgb(1.0, 1.0, 1.0), 0.72))
    }

    pub fn board_share(&self) -> f64 {
        share(self.board_percent, BOARD_PERCENT)
    }

    /// How dense the squares are.
    pub fn square_density(&self) -> f32 {
        match self.ground {
            Ground::Solid => 1.0,
            _ => 1.0 - share(self.ground_percent, GROUND_PERCENT) as f32,
        }
    }

    pub fn piece_share(&self) -> f64 {
        share(self.piece_percent, PIECE_PERCENT)
    }
}

/// A square in `hue`, brighter where the square has nearly that colour already.
fn marked(square: Rgba, hue: Rgba) -> Rgba {
    let mixed = square.mix(hue, 0.52);
    let change =
        (mixed.r - square.r).abs() + (mixed.g - square.g).abs() + (mixed.b - square.b).abs();
    if change > 0.2 {
        return mixed;
    }
    mixed.mix(Rgba::rgb(1.0, 1.0, 1.0), 0.3)
}

/// A file that was changed by hand may hold any number.
fn share(percent: i32, (least, most): (i32, i32)) -> f64 {
    f64::from(percent.clamp(least, most)) / 100.0
}

/// A see-through drawing that lies over a square, for materials made of lines that stay sharp in
/// every size. The others are pictures of the whole board (`board_art`).
pub fn grain(material: Material, light: bool) -> Option<&'static str> {
    static HATCHED: LazyLock<[String; 2]> = LazyLock::new(|| [false, true].map(hatched));
    static BEVELLED: LazyLock<[String; 2]> = LazyLock::new(|| [false, true].map(bevelled));
    let pictures = match material {
        Material::Hatched => &*HATCHED,
        Material::Bevelled => &*BEVELLED,
        _ => return None,
    };
    let picture = &pictures[usize::from(light)];
    (!picture.is_empty()).then_some(picture)
}

fn picture(inside: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">{inside}</svg>"#)
}

/// Dark squares as they are printed in books.
fn hatched(light: bool) -> String {
    if light {
        return String::new();
    }
    let lines: String = (0..20)
        .map(|index| {
            let start = index * 10 - 95;
            format!("M{start} 105L{} -5", start + 110)
        })
        .collect();
    picture(&format!(
        r##"<path d="{lines}" fill="none" stroke="#000" stroke-opacity="0.26" stroke-width="2.4"/>"##
    ))
}

/// Squares that stand out a little, lit from above.
fn bevelled(light: bool) -> String {
    let (shine, shade) = if light { (0.55, 0.16) } else { (0.24, 0.30) };
    picture(&format!(
        r##"<path fill="#fff" fill-opacity="{shine}" d="M0 0H100L96 4H4V96L0 100z"/><path fill="#000" fill-opacity="{shade}" d="M100 100H0L4 96H96V4L100 0z"/>"##
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apart(a: Rgba, b: Rgba) -> f32 {
        (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs()
    }

    #[test]
    fn every_choice_of_colours_gives_a_board_that_can_be_read() {
        for colors in SquareColors::ALL {
            for hue in Hue::ALL {
                let look = BoardLook {
                    colors: *colors,
                    last_move_hue: *hue,
                    ..BoardLook::default()
                };
                let board = look.colors(BoardTheme::Classic);
                assert!(look.is_clear(BoardTheme::Classic), "{colors}");
                let marked = [
                    (board.light, board.last_light),
                    (board.dark, board.last_dark),
                ];
                for (plain, last) in marked {
                    assert!(apart(plain, last) > 0.12, "{colors}, {hue}");
                }
            }
        }
    }

    #[test]
    fn squares_differ_over_every_picture() {
        for theme in BoardTheme::ALL {
            for colors in SquareColors::ALL {
                for ground_percent in [GROUND_PERCENT.0, 35, GROUND_PERCENT.1] {
                    let look = BoardLook {
                        colors: *colors,
                        ground: Ground::App,
                        ground_percent,
                        ..BoardLook::default()
                    };
                    let colors = look.seen_colors(theme);
                    for behind in [0.0, 0.5, 1.0] {
                        let behind = Rgba::rgb(behind, behind, behind);
                        let over = |color: Rgba| behind.mix(color, look.square_density());
                        let contrast = over(colors.light).contrast(over(colors.dark));
                        assert!(contrast > 1.4, "{theme} {} {contrast}", look.colors);
                    }
                }
            }
        }
    }

    #[test]
    fn the_theme_decides_until_something_else_is_chosen() {
        let usual = BoardLook::default();
        for theme in BoardTheme::ALL {
            let (own, themed) = (usual.colors(theme), theme.colors());
            assert_eq!(own.light, themed.light);
            assert_eq!(own.last_dark, themed.last_dark);
        }
        assert_eq!(usual.premove_color(), PREMOVE);
    }

    #[test]
    fn own_colours_begin_with_those_on_the_board() {
        let mut look = BoardLook {
            colors: SquareColors::Coral,
            ..BoardLook::default()
        };
        let before = look.colors(BoardTheme::Ocean);
        look.start_own(BoardTheme::Ocean);
        assert_eq!(look.colors, SquareColors::Own);
        assert!(apart(before.light, look.colors(BoardTheme::Ocean).light) < 0.01);
        look.own_dark = Shade([1, 2, 3]);
        look.start_own(BoardTheme::Ocean);
        assert_eq!(look.own_dark, Shade([1, 2, 3]));
        look.own_light = look.own_dark;
        assert!(!look.is_clear(BoardTheme::Ocean));
    }

    #[test]
    fn colours_are_written_as_people_write_them() {
        assert_eq!(Shade::parse(" #8CA2ad "), Some(Shade([140, 162, 173])));
        assert_eq!(
            Shade::parse("8ca2ad").map(|own| own.to_string()).as_deref(),
            Some("#8ca2ad")
        );
        for wrong in ["", "#fff", "#12345g", "+12345", "#1234567", "äöü"] {
            assert_eq!(Shade::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_look_survives_its_file() {
        let look = BoardLook {
            colors: SquareColors::Own,
            own_dark: Shade([9, 20, 200]),
            material: Material::Wood,
            pieces: PiecesShown::Hidden,
            premove_hue: Hue::Blue,
            piece_percent: 84,
            ..BoardLook::default()
        };
        let text = toml::to_string(&look).expect("text");
        assert_eq!(toml::from_str::<BoardLook>(&text).expect("look"), look);
        let wild: BoardLook =
            toml::from_str("board_percent = 900\npiece_percent = -4").expect("look");
        assert_eq!((wild.board_share(), wild.piece_share()), (1.0, 0.7));
    }

    #[test]
    fn a_material_of_lines_is_a_drawing() {
        for material in Material::ALL.iter().copied() {
            let own = [false, true].map(|light| grain(material, light));
            for svg in own.into_iter().flatten() {
                usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
                    .expect("a picture");
            }
            let expected = match material {
                Material::Hatched => [true, false],
                Material::Bevelled => [true, true],
                _ => [false, false],
            };
            assert_eq!(own.map(|svg| svg.is_some()), expected, "{material}");
        }
    }

    #[test]
    fn every_design_is_a_board_of_its_own() {
        for (place, design) in DESIGNS.iter().enumerate() {
            let mut look = BoardLook {
                piece_percent: 80,
                ..BoardLook::default()
            };
            design.apply(&mut look);
            assert!(look.is_clear(BoardTheme::Classic), "{}", design.name);
            assert_eq!(look.piece_percent, 80);
            let same: Vec<_> = DESIGNS.iter().filter(|one| one.is(&look)).collect();
            assert_eq!(same.len(), 1, "{}", design.name);
            assert_eq!(same[0].name, DESIGNS[place].name);
        }
        assert!(
            DESIGNS
                .iter()
                .all(|design| !design.is(&BoardLook::default()))
        );
    }
}
