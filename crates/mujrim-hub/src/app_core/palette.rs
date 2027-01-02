//! Framework-free colors and board themes.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    #[expect(clippy::self_named_constructors)]
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_u8(self) -> [u8; 4] {
        [
            (self.r.clamp(0.0, 1.0) * 255.0) as u8,
            (self.g.clamp(0.0, 1.0) * 255.0) as u8,
            (self.b.clamp(0.0, 1.0) * 255.0) as u8,
            (self.a.clamp(0.0, 1.0) * 255.0) as u8,
        ]
    }

    fn luminance(self) -> f32 {
        let linear = |value: f32| {
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// WCAG contrast ratio, from 1 (the same color) to 21 (black on white).
    pub fn contrast(self, other: Self) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }

    /// `share` of the light of the color, and a stronger hue: the shade of its own material.
    fn deepened(self, share: f32) -> Self {
        let part = |part: f32| share * part.powf(1.55);
        Self {
            r: part(self.r),
            g: part(self.g),
            b: part(self.b),
            a: self.a,
        }
    }
}

/// A family of colors for the board and for everything around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BoardTheme {
    Classic,
    Emerald,
    Ocean,
    Royal,
    Walnut,
    Midnight,
    Forest,
    Sakura,
    Ivory,
    // What the app wears on holidays, and all year for who likes it.
    Fireworks,
    Lanterns,
    Crescent,
    Pilgrims,
    StillWater,
}

impl std::fmt::Display for BoardTheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Classic => write!(f, "Classic"),
            Self::Emerald => write!(f, "Emerald"),
            Self::Ocean => write!(f, "Ocean"),
            Self::Royal => write!(f, "Royal"),
            Self::Walnut => write!(f, "Walnut"),
            Self::Midnight => write!(f, "Midnight"),
            Self::Forest => write!(f, "Forest"),
            Self::Sakura => write!(f, "Sakura"),
            Self::Ivory => write!(f, "Ivory"),
            Self::Fireworks => write!(f, "Fireworks"),
            Self::Lanterns => write!(f, "Lanterns"),
            Self::Crescent => write!(f, "Crescent"),
            Self::Pilgrims => write!(f, "Pilgrims"),
            Self::StillWater => write!(f, "Still water"),
        }
    }
}

/// The colors of the app. A theme is one family of grays and a single accent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuiPalette {
    /// The page, and the cards and dialogs on it, which only a line sets apart.
    pub bg: Rgba,
    /// What can be pressed stands out from the page: buttons, tabs, rows, the cards of Home.
    pub panel: Rgba,
    /// What is sunk into its surroundings: fields, lists, the tracks of switches.
    pub well: Rgba,
    /// The side of a button, seen under its face.
    pub sole: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    /// Marks what is chosen: lines, outlines and small signs.
    pub accent: Rgba,
    /// The face of the main button and of what is switched on.
    pub main: Rgba,
    pub border: Rgba,
}

/// How something that takes time stands. The colors are the same in all dark and in all light
/// themes and differ from the accent, which marks the main button and what is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Running,
    Done,
    /// It waits for somebody.
    Paused,
    Failed,
}

/// The least contrast body text needs to be read with ease (WCAG AA).
pub const READABLE: f32 = 4.5;
/// The least contrast of lines and marks that mean something.
#[cfg(test)]
pub const VISIBLE: f32 = 3.0;

impl GuiPalette {
    /// Text and icons on a surface filled with the accent or the color of a state.
    pub const ON_ACCENT: Rgba = Rgba::rgb(0.09, 0.065, 0.04);

    pub fn is_light(&self) -> bool {
        self.bg.luminance() > 0.5
    }

    pub fn tone(&self, tone: Tone) -> Rgba {
        match (tone, self.is_light()) {
            (Tone::Running, false) => Rgba::rgb(0.25, 0.82, 0.78),
            (Tone::Running, true) => Rgba::rgb(0.00, 0.57, 0.59),
            (Tone::Done, false) => Rgba::rgb(0.063, 0.725, 0.506),
            (Tone::Done, true) => Rgba::rgb(0.26, 0.58, 0.02),
            (Tone::Paused, false) => Rgba::rgb(0.99, 0.90, 0.66),
            (Tone::Paused, true) => Rgba::rgb(0.52, 0.49, 0.56),
            (Tone::Failed, false) => Rgba::rgb(0.949, 0.412, 0.412),
            (Tone::Failed, true) => Rgba::rgb(0.95, 0.19, 0.22),
        }
    }

    /// The fill of what is chosen. The full accent is left to the main button.
    pub fn chosen(&self) -> Rgba {
        let share = if self.is_light() { 0.36 } else { 0.28 };
        self.panel.mix(self.accent, share)
    }

    /// The main button under the pointer.
    pub fn main_hover(&self) -> Rgba {
        self.main.mix(Rgba::rgb(0.0, 0.0, 0.0), 0.075)
    }

    /// The side of a button whose face has the color `face`.
    pub fn sole_of(face: Rgba) -> Rgba {
        face.deepened(0.55)
    }

    /// The side of what is chosen, which stays bright.
    pub fn chosen_sole(&self) -> Rgba {
        if self.is_light() {
            return self.accent;
        }
        self.accent.deepened(0.976)
    }

    /// The groove of a switch that is on.
    pub fn lit_well(&self) -> Rgba {
        if self.is_light() {
            self.well.mix(self.main, 0.35)
        } else {
            self.sole.mix(self.accent, 0.08)
        }
    }

    /// The share of Black in a bar whose other part is white.
    pub fn black_share(&self) -> Rgba {
        if self.is_light() {
            self.text_primary.mix(self.bg, 0.15)
        } else {
            self.well.mix(self.text_secondary, 0.25)
        }
    }

    /// A raised surface under the pointer.
    pub fn panel_hover(&self) -> Rgba {
        self.panel.mix(self.text_primary, 0.046)
    }

    /// The outline of a button under the pointer, and of scroll bars.
    pub fn edge(&self) -> Rgba {
        self.border.mix(self.text_secondary, 0.14)
    }

    /// The line around cards and between the rows of a list.
    pub fn line(&self) -> Rgba {
        self.bg.mix(self.border, 0.54)
    }

    /// The rim of what is sunk into its surroundings.
    pub fn rim(&self) -> Rgba {
        self.well.mix(self.text_primary, 0.03)
    }

    /// Text to read at length, between the two strengths of text.
    pub fn text_body(&self) -> Rgba {
        self.text_secondary.mix(self.text_primary, 0.53)
    }

    /// `color` as text: moved towards the text color until it can be read on every surface.
    pub fn as_text(&self, color: Rgba) -> Rgba {
        (0..=10)
            .map(|step| color.mix(self.text_primary, step as f32 / 10.0))
            .find(|text| {
                [self.bg, self.panel, self.well]
                    .iter()
                    .all(|surface| text.contrast(*surface) >= READABLE)
            })
            .unwrap_or(self.text_primary)
    }
}

/// The colors of the whole app: those of a theme, dark or light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub colors: BoardTheme,
    pub light: bool,
    /// Whether a picture is behind the pages.
    pub over_picture: bool,
}

impl Theme {
    pub fn gui_palette(self) -> GuiPalette {
        let mut pal = self.on_plain_ground();
        if self.over_picture {
            // The stronger the quiet text, the more of the picture can be seen.
            pal.text_secondary = pal.text_secondary.mix(pal.text_primary, 0.45);
        }
        pal
    }

    fn on_plain_ground(self) -> GuiPalette {
        match (self.colors, self.light) {
            (BoardTheme::Classic, false) => GuiPalette {
                bg: Rgba::rgb(0.090, 0.090, 0.090),
                panel: Rgba::rgb(0.141, 0.141, 0.141),
                well: Rgba::rgb(0.075, 0.075, 0.075),
                sole: Rgba::rgb(0.031, 0.031, 0.031),
                text_primary: Rgba::rgb(1.000, 1.000, 1.000),
                text_secondary: Rgba::rgb(0.639, 0.639, 0.639),
                accent: Rgba::rgb(0.984, 0.749, 0.141),
                main: Rgba::rgb(0.984, 0.749, 0.141),
                border: Rgba::rgb(0.200, 0.200, 0.200),
            },
            (BoardTheme::Emerald, false) => GuiPalette {
                bg: Rgba::rgb(0.082, 0.094, 0.086),
                panel: Rgba::rgb(0.129, 0.149, 0.137),
                well: Rgba::rgb(0.059, 0.071, 0.063),
                sole: Rgba::rgb(0.027, 0.035, 0.031),
                text_primary: Rgba::rgb(0.945, 0.961, 0.949),
                text_secondary: Rgba::rgb(0.620, 0.659, 0.631),
                accent: Rgba::rgb(0.310, 0.784, 0.482),
                main: Rgba::rgb(0.310, 0.784, 0.482),
                border: Rgba::rgb(0.188, 0.216, 0.196),
            },
            (BoardTheme::Ocean, false) => GuiPalette {
                bg: Rgba::rgb(0.078, 0.094, 0.114),
                panel: Rgba::rgb(0.125, 0.149, 0.176),
                well: Rgba::rgb(0.055, 0.071, 0.086),
                sole: Rgba::rgb(0.024, 0.031, 0.043),
                text_primary: Rgba::rgb(0.941, 0.957, 0.973),
                text_secondary: Rgba::rgb(0.604, 0.647, 0.694),
                accent: Rgba::rgb(0.357, 0.659, 0.961),
                main: Rgba::rgb(0.357, 0.659, 0.961),
                border: Rgba::rgb(0.180, 0.212, 0.247),
            },
            (BoardTheme::Royal, false) => GuiPalette {
                bg: Rgba::rgb(0.094, 0.086, 0.110),
                panel: Rgba::rgb(0.145, 0.133, 0.169),
                well: Rgba::rgb(0.067, 0.059, 0.078),
                sole: Rgba::rgb(0.031, 0.027, 0.039),
                text_primary: Rgba::rgb(0.961, 0.953, 0.973),
                text_secondary: Rgba::rgb(0.655, 0.631, 0.694),
                accent: Rgba::rgb(0.718, 0.584, 0.949),
                main: Rgba::rgb(0.718, 0.584, 0.949),
                border: Rgba::rgb(0.212, 0.192, 0.247),
            },
            (BoardTheme::Walnut, false) => GuiPalette {
                bg: Rgba::rgb(0.102, 0.090, 0.078),
                panel: Rgba::rgb(0.153, 0.137, 0.125),
                well: Rgba::rgb(0.075, 0.063, 0.055),
                sole: Rgba::rgb(0.039, 0.031, 0.024),
                text_primary: Rgba::rgb(0.969, 0.953, 0.933),
                text_secondary: Rgba::rgb(0.678, 0.635, 0.588),
                accent: Rgba::rgb(0.859, 0.659, 0.471),
                main: Rgba::rgb(0.859, 0.659, 0.471),
                border: Rgba::rgb(0.224, 0.200, 0.176),
            },
            (BoardTheme::Midnight, false) => GuiPalette {
                bg: Rgba::rgb(0.063, 0.071, 0.086),
                panel: Rgba::rgb(0.110, 0.122, 0.149),
                well: Rgba::rgb(0.039, 0.047, 0.059),
                sole: Rgba::rgb(0.016, 0.020, 0.024),
                text_primary: Rgba::rgb(0.933, 0.945, 0.965),
                text_secondary: Rgba::rgb(0.588, 0.616, 0.667),
                accent: Rgba::rgb(0.549, 0.678, 1.000),
                main: Rgba::rgb(0.549, 0.678, 1.000),
                border: Rgba::rgb(0.165, 0.184, 0.224),
            },
            (BoardTheme::Forest, false) => GuiPalette {
                bg: Rgba::rgb(0.086, 0.094, 0.078),
                panel: Rgba::rgb(0.137, 0.149, 0.122),
                well: Rgba::rgb(0.063, 0.071, 0.055),
                sole: Rgba::rgb(0.031, 0.035, 0.024),
                text_primary: Rgba::rgb(0.953, 0.961, 0.937),
                text_secondary: Rgba::rgb(0.635, 0.659, 0.596),
                accent: Rgba::rgb(0.502, 0.722, 0.549),
                main: Rgba::rgb(0.502, 0.722, 0.549),
                border: Rgba::rgb(0.200, 0.220, 0.161),
            },
            (BoardTheme::Sakura, false) => GuiPalette {
                bg: Rgba::rgb(0.102, 0.086, 0.094),
                panel: Rgba::rgb(0.157, 0.133, 0.145),
                well: Rgba::rgb(0.075, 0.059, 0.067),
                sole: Rgba::rgb(0.039, 0.027, 0.035),
                text_primary: Rgba::rgb(0.973, 0.949, 0.961),
                text_secondary: Rgba::rgb(0.686, 0.635, 0.659),
                accent: Rgba::rgb(0.929, 0.502, 0.678),
                main: Rgba::rgb(0.929, 0.502, 0.678),
                border: Rgba::rgb(0.227, 0.192, 0.212),
            },
            (BoardTheme::Ivory, false) => GuiPalette {
                bg: Rgba::rgb(0.098, 0.092, 0.075),
                panel: Rgba::rgb(0.153, 0.145, 0.122),
                well: Rgba::rgb(0.071, 0.067, 0.051),
                sole: Rgba::rgb(0.035, 0.031, 0.020),
                text_primary: Rgba::rgb(0.969, 0.957, 0.922),
                text_secondary: Rgba::rgb(0.671, 0.643, 0.573),
                accent: Rgba::rgb(0.922, 0.753, 0.357),
                main: Rgba::rgb(0.922, 0.753, 0.357),
                border: Rgba::rgb(0.224, 0.212, 0.173),
            },
            (BoardTheme::Classic, true) => GuiPalette {
                bg: Rgba::rgb(0.945, 0.945, 0.945),
                panel: Rgba::rgb(0.992, 0.992, 0.992),
                well: Rgba::rgb(0.898, 0.898, 0.898),
                sole: Rgba::rgb(0.743, 0.743, 0.743),
                text_primary: Rgba::rgb(0.113, 0.113, 0.113),
                text_secondary: Rgba::rgb(0.356, 0.356, 0.356),
                accent: Rgba::rgb(0.700, 0.457, 0.028),
                main: Rgba::rgb(0.984, 0.749, 0.141),
                border: Rgba::rgb(0.829, 0.829, 0.829),
            },
            (BoardTheme::Emerald, true) => GuiPalette {
                bg: Rgba::rgb(0.930, 0.952, 0.936),
                panel: Rgba::rgb(0.987, 0.995, 0.989),
                well: Rgba::rgb(0.880, 0.907, 0.887),
                sole: Rgba::rgb(0.717, 0.755, 0.728),
                text_primary: Rgba::rgb(0.099, 0.119, 0.105),
                text_secondary: Rgba::rgb(0.336, 0.364, 0.344),
                accent: Rgba::rgb(0.064, 0.585, 0.302),
                main: Rgba::rgb(0.310, 0.784, 0.482),
                border: Rgba::rgb(0.807, 0.839, 0.816),
            },
            (BoardTheme::Ocean, true) => GuiPalette {
                bg: Rgba::rgb(0.927, 0.949, 0.965),
                panel: Rgba::rgb(0.986, 0.993, 0.999),
                well: Rgba::rgb(0.877, 0.903, 0.923),
                sole: Rgba::rgb(0.713, 0.750, 0.777),
                text_primary: Rgba::rgb(0.097, 0.116, 0.131),
                text_secondary: Rgba::rgb(0.333, 0.360, 0.380),
                accent: Rgba::rgb(0.163, 0.522, 0.843),
                main: Rgba::rgb(0.357, 0.659, 0.961),
                border: Rgba::rgb(0.803, 0.834, 0.858),
            },
            (BoardTheme::Royal, true) => GuiPalette {
                bg: Rgba::rgb(0.949, 0.940, 0.969),
                panel: Rgba::rgb(0.993, 0.990, 1.000),
                well: Rgba::rgb(0.903, 0.892, 0.928),
                sole: Rgba::rgb(0.750, 0.735, 0.784),
                text_primary: Rgba::rgb(0.117, 0.108, 0.134),
                text_secondary: Rgba::rgb(0.360, 0.349, 0.385),
                accent: Rgba::rgb(0.589, 0.411, 0.893),
                main: Rgba::rgb(0.718, 0.584, 0.949),
                border: Rgba::rgb(0.834, 0.822, 0.864),
            },
            (BoardTheme::Walnut, true) => GuiPalette {
                bg: Rgba::rgb(0.965, 0.941, 0.915),
                panel: Rgba::rgb(0.999, 0.991, 0.982),
                well: Rgba::rgb(0.923, 0.893, 0.861),
                sole: Rgba::rgb(0.777, 0.736, 0.692),
                text_primary: Rgba::rgb(0.131, 0.109, 0.085),
                text_secondary: Rgba::rgb(0.380, 0.351, 0.319),
                accent: Rgba::rgb(0.716, 0.443, 0.245),
                main: Rgba::rgb(0.859, 0.659, 0.471),
                border: Rgba::rgb(0.858, 0.823, 0.785),
            },
            (BoardTheme::Midnight, true) => GuiPalette {
                bg: Rgba::rgb(0.931, 0.946, 0.976),
                panel: Rgba::rgb(0.989, 0.992, 1.000),
                well: Rgba::rgb(0.881, 0.899, 0.936),
                sole: Rgba::rgb(0.719, 0.744, 0.796),
                text_primary: Rgba::rgb(0.100, 0.113, 0.140),
                text_secondary: Rgba::rgb(0.338, 0.356, 0.394),
                accent: Rgba::rgb(0.347, 0.483, 0.914),
                main: Rgba::rgb(0.549, 0.678, 1.000),
                border: Rgba::rgb(0.809, 0.830, 0.874),
            },
            (BoardTheme::Forest, true) => GuiPalette {
                bg: Rgba::rgb(0.938, 0.951, 0.920),
                panel: Rgba::rgb(0.990, 0.994, 0.983),
                well: Rgba::rgb(0.890, 0.906, 0.867),
                sole: Rgba::rgb(0.732, 0.754, 0.700),
                text_primary: Rgba::rgb(0.107, 0.118, 0.090),
                text_secondary: Rgba::rgb(0.347, 0.363, 0.324),
                accent: Rgba::rgb(0.339, 0.558, 0.347),
                main: Rgba::rgb(0.502, 0.722, 0.549),
                border: Rgba::rgb(0.819, 0.838, 0.792),
            },
            (BoardTheme::Sakura, true) => GuiPalette {
                bg: Rgba::rgb(0.968, 0.935, 0.949),
                panel: Rgba::rgb(1.000, 0.989, 0.993),
                well: Rgba::rgb(0.926, 0.886, 0.903),
                sole: Rgba::rgb(0.782, 0.726, 0.750),
                text_primary: Rgba::rgb(0.133, 0.104, 0.117),
                text_secondary: Rgba::rgb(0.384, 0.343, 0.360),
                accent: Rgba::rgb(0.868, 0.292, 0.536),
                main: Rgba::rgb(0.929, 0.502, 0.678),
                border: Rgba::rgb(0.862, 0.815, 0.835),
            },
            (BoardTheme::Ivory, true) => GuiPalette {
                bg: Rgba::rgb(0.970, 0.944, 0.882),
                panel: Rgba::rgb(1.000, 0.992, 0.973),
                well: Rgba::rgb(0.929, 0.897, 0.820),
                sole: Rgba::rgb(0.786, 0.740, 0.633),
                text_primary: Rgba::rgb(0.135, 0.110, 0.049),
                text_secondary: Rgba::rgb(0.386, 0.353, 0.273),
                accent: Rgba::rgb(0.673, 0.470, 0.035),
                main: Rgba::rgb(0.922, 0.753, 0.357),
                border: Rgba::rgb(0.865, 0.827, 0.736),
            },
            (BoardTheme::Fireworks, false) => GuiPalette {
                bg: Rgba::rgb(0.067, 0.067, 0.102),
                panel: Rgba::rgb(0.118, 0.118, 0.169),
                well: Rgba::rgb(0.043, 0.043, 0.071),
                sole: Rgba::rgb(0.018, 0.018, 0.033),
                text_primary: Rgba::rgb(0.965, 0.961, 0.945),
                text_secondary: Rgba::rgb(0.635, 0.635, 0.690),
                accent: Rgba::rgb(0.976, 0.784, 0.388),
                main: Rgba::rgb(0.976, 0.784, 0.388),
                border: Rgba::rgb(0.180, 0.180, 0.247),
            },
            (BoardTheme::Lanterns, false) => GuiPalette {
                bg: Rgba::rgb(0.055, 0.082, 0.102),
                panel: Rgba::rgb(0.098, 0.137, 0.165),
                well: Rgba::rgb(0.035, 0.055, 0.071),
                sole: Rgba::rgb(0.014, 0.024, 0.033),
                text_primary: Rgba::rgb(0.973, 0.957, 0.925),
                text_secondary: Rgba::rgb(0.612, 0.659, 0.682),
                accent: Rgba::rgb(0.988, 0.694, 0.341),
                main: Rgba::rgb(0.988, 0.694, 0.341),
                border: Rgba::rgb(0.157, 0.208, 0.243),
            },
            (BoardTheme::Crescent, false) => GuiPalette {
                bg: Rgba::rgb(0.055, 0.090, 0.078),
                panel: Rgba::rgb(0.098, 0.149, 0.129),
                well: Rgba::rgb(0.035, 0.063, 0.055),
                sole: Rgba::rgb(0.014, 0.029, 0.024),
                text_primary: Rgba::rgb(0.961, 0.965, 0.937),
                text_secondary: Rgba::rgb(0.604, 0.667, 0.635),
                accent: Rgba::rgb(0.878, 0.769, 0.431),
                main: Rgba::rgb(0.878, 0.769, 0.431),
                border: Rgba::rgb(0.157, 0.224, 0.196),
            },
            (BoardTheme::Pilgrims, false) => GuiPalette {
                bg: Rgba::rgb(0.098, 0.082, 0.075),
                panel: Rgba::rgb(0.157, 0.133, 0.122),
                well: Rgba::rgb(0.071, 0.055, 0.051),
                sole: Rgba::rgb(0.035, 0.027, 0.024),
                text_primary: Rgba::rgb(0.976, 0.957, 0.937),
                text_secondary: Rgba::rgb(0.690, 0.643, 0.612),
                accent: Rgba::rgb(0.933, 0.694, 0.502),
                main: Rgba::rgb(0.933, 0.694, 0.502),
                border: Rgba::rgb(0.235, 0.200, 0.184),
            },
            (BoardTheme::StillWater, false) => GuiPalette {
                bg: Rgba::rgb(0.071, 0.082, 0.094),
                panel: Rgba::rgb(0.118, 0.133, 0.149),
                well: Rgba::rgb(0.047, 0.057, 0.067),
                sole: Rgba::rgb(0.020, 0.025, 0.031),
                text_primary: Rgba::rgb(0.933, 0.945, 0.953),
                text_secondary: Rgba::rgb(0.600, 0.631, 0.655),
                accent: Rgba::rgb(0.655, 0.745, 0.800),
                main: Rgba::rgb(0.655, 0.745, 0.800),
                border: Rgba::rgb(0.176, 0.196, 0.216),
            },
            (BoardTheme::Fireworks, true) => GuiPalette {
                bg: Rgba::rgb(0.949, 0.945, 0.961),
                panel: Rgba::rgb(0.996, 0.994, 1.000),
                well: Rgba::rgb(0.902, 0.897, 0.921),
                sole: Rgba::rgb(0.745, 0.739, 0.776),
                text_primary: Rgba::rgb(0.110, 0.108, 0.137),
                text_secondary: Rgba::rgb(0.353, 0.349, 0.388),
                accent: Rgba::rgb(0.680, 0.447, 0.055),
                main: Rgba::rgb(0.976, 0.784, 0.388),
                border: Rgba::rgb(0.832, 0.827, 0.858),
            },
            (BoardTheme::Lanterns, true) => GuiPalette {
                bg: Rgba::rgb(0.925, 0.947, 0.953),
                panel: Rgba::rgb(0.985, 0.993, 0.996),
                well: Rgba::rgb(0.874, 0.901, 0.909),
                sole: Rgba::rgb(0.708, 0.745, 0.757),
                text_primary: Rgba::rgb(0.090, 0.117, 0.126),
                text_secondary: Rgba::rgb(0.325, 0.359, 0.371),
                accent: Rgba::rgb(0.753, 0.408, 0.055),
                main: Rgba::rgb(0.988, 0.694, 0.341),
                border: Rgba::rgb(0.800, 0.832, 0.842),
            },
            (BoardTheme::Crescent, true) => GuiPalette {
                bg: Rgba::rgb(0.929, 0.951, 0.937),
                panel: Rgba::rgb(0.987, 0.995, 0.990),
                well: Rgba::rgb(0.879, 0.906, 0.889),
                sole: Rgba::rgb(0.715, 0.752, 0.729),
                text_primary: Rgba::rgb(0.092, 0.121, 0.108),
                text_secondary: Rgba::rgb(0.329, 0.365, 0.347),
                accent: Rgba::rgb(0.545, 0.455, 0.110),
                main: Rgba::rgb(0.878, 0.769, 0.431),
                border: Rgba::rgb(0.805, 0.838, 0.817),
            },
            (BoardTheme::Pilgrims, true) => GuiPalette {
                bg: Rgba::rgb(0.969, 0.943, 0.922),
                panel: Rgba::rgb(1.000, 0.992, 0.984),
                well: Rgba::rgb(0.928, 0.896, 0.870),
                sole: Rgba::rgb(0.783, 0.739, 0.704),
                text_primary: Rgba::rgb(0.137, 0.110, 0.093),
                text_secondary: Rgba::rgb(0.385, 0.351, 0.328),
                accent: Rgba::rgb(0.722, 0.408, 0.204),
                main: Rgba::rgb(0.933, 0.694, 0.502),
                border: Rgba::rgb(0.862, 0.825, 0.795),
            },
            (BoardTheme::StillWater, true) => GuiPalette {
                bg: Rgba::rgb(0.935, 0.945, 0.951),
                panel: Rgba::rgb(0.990, 0.994, 0.997),
                well: Rgba::rgb(0.887, 0.899, 0.907),
                sole: Rgba::rgb(0.727, 0.743, 0.753),
                text_primary: Rgba::rgb(0.106, 0.116, 0.123),
                text_secondary: Rgba::rgb(0.345, 0.359, 0.369),
                accent: Rgba::rgb(0.227, 0.447, 0.580),
                main: Rgba::rgb(0.655, 0.745, 0.800),
                border: Rgba::rgb(0.814, 0.828, 0.837),
            },
        }
    }
}

/// Square colors for the board grid.
#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub light: Rgba,
    pub dark: Rgba,
    pub selected: Rgba,
    pub last_light: Rgba,
    pub last_dark: Rgba,
}

impl ThemeColors {
    pub fn coord_color(self, is_light: bool) -> Rgba {
        if is_light { self.dark } else { self.light }
    }
}

impl BoardTheme {
    pub const ALL: [BoardTheme; 14] = [
        BoardTheme::Classic,
        BoardTheme::Emerald,
        BoardTheme::Ocean,
        BoardTheme::Royal,
        BoardTheme::Walnut,
        BoardTheme::Midnight,
        BoardTheme::Forest,
        BoardTheme::Sakura,
        BoardTheme::Ivory,
        BoardTheme::Fireworks,
        BoardTheme::Lanterns,
        BoardTheme::Crescent,
        BoardTheme::Pilgrims,
        BoardTheme::StillWater,
    ];

    pub fn colors(self) -> ThemeColors {
        match self {
            BoardTheme::Classic => ThemeColors {
                light: Rgba::rgb(0.910, 0.922, 0.941),
                dark: Rgba::rgb(0.290, 0.443, 0.600),
                selected: Rgba::rgb(0.949, 0.757, 0.306),
                last_light: Rgba::rgb(0.812, 0.863, 0.604),
                last_dark: Rgba::rgb(0.561, 0.682, 0.431),
            },
            BoardTheme::Emerald => ThemeColors {
                light: Rgba::rgb(0.922, 0.925, 0.816),
                dark: Rgba::rgb(0.451, 0.584, 0.322),
                selected: Rgba::rgb(0.941, 0.761, 0.294),
                last_light: Rgba::rgb(0.961, 0.965, 0.510),
                last_dark: Rgba::rgb(0.725, 0.792, 0.263),
            },
            BoardTheme::Ocean => ThemeColors {
                light: Rgba::rgb(0.871, 0.890, 0.902),
                dark: Rgba::rgb(0.357, 0.545, 0.706),
                selected: Rgba::rgb(0.937, 0.776, 0.353),
                last_light: Rgba::rgb(0.788, 0.875, 0.933),
                last_dark: Rgba::rgb(0.498, 0.702, 0.851),
            },
            BoardTheme::Royal => ThemeColors {
                light: Rgba::rgb(0.914, 0.894, 0.945),
                dark: Rgba::rgb(0.541, 0.455, 0.706),
                selected: Rgba::rgb(0.941, 0.765, 0.353),
                last_light: Rgba::rgb(0.851, 0.816, 0.706),
                last_dark: Rgba::rgb(0.655, 0.604, 0.494),
            },
            BoardTheme::Walnut => ThemeColors {
                light: Rgba::rgb(0.929, 0.851, 0.737),
                dark: Rgba::rgb(0.663, 0.467, 0.310),
                selected: Rgba::rgb(0.890, 0.710, 0.306),
                last_light: Rgba::rgb(0.914, 0.824, 0.494),
                last_dark: Rgba::rgb(0.788, 0.635, 0.290),
            },
            BoardTheme::Midnight => ThemeColors {
                light: Rgba::rgb(0.788, 0.812, 0.855),
                dark: Rgba::rgb(0.298, 0.337, 0.435),
                selected: Rgba::rgb(0.902, 0.737, 0.345),
                last_light: Rgba::rgb(0.686, 0.757, 0.902),
                last_dark: Rgba::rgb(0.424, 0.510, 0.706),
            },
            BoardTheme::Forest => ThemeColors {
                light: Rgba::rgb(0.890, 0.910, 0.855),
                dark: Rgba::rgb(0.376, 0.475, 0.353),
                selected: Rgba::rgb(0.910, 0.749, 0.333),
                last_light: Rgba::rgb(0.835, 0.871, 0.612),
                last_dark: Rgba::rgb(0.584, 0.659, 0.384),
            },
            BoardTheme::Sakura => ThemeColors {
                light: Rgba::rgb(0.961, 0.894, 0.918),
                dark: Rgba::rgb(0.737, 0.478, 0.565),
                selected: Rgba::rgb(0.945, 0.761, 0.361),
                last_light: Rgba::rgb(0.953, 0.835, 0.620),
                last_dark: Rgba::rgb(0.851, 0.651, 0.416),
            },
            BoardTheme::Ivory => ThemeColors {
                light: Rgba::rgb(0.953, 0.902, 0.800),
                dark: Rgba::rgb(0.745, 0.604, 0.420),
                selected: Rgba::rgb(0.914, 0.663, 0.227),
                last_light: Rgba::rgb(0.949, 0.859, 0.525),
                last_dark: Rgba::rgb(0.839, 0.706, 0.333),
            },
            BoardTheme::Fireworks => ThemeColors {
                light: Rgba::rgb(0.871, 0.871, 0.910),
                dark: Rgba::rgb(0.353, 0.353, 0.525),
                selected: Rgba::rgb(0.949, 0.773, 0.345),
                last_light: Rgba::rgb(0.953, 0.875, 0.596),
                last_dark: Rgba::rgb(0.725, 0.620, 0.376),
            },
            BoardTheme::Lanterns => ThemeColors {
                light: Rgba::rgb(0.925, 0.898, 0.835),
                dark: Rgba::rgb(0.286, 0.455, 0.506),
                selected: Rgba::rgb(0.961, 0.706, 0.322),
                last_light: Rgba::rgb(0.965, 0.824, 0.557),
                last_dark: Rgba::rgb(0.706, 0.608, 0.376),
            },
            BoardTheme::Crescent => ThemeColors {
                light: Rgba::rgb(0.925, 0.918, 0.847),
                dark: Rgba::rgb(0.290, 0.494, 0.404),
                selected: Rgba::rgb(0.933, 0.769, 0.357),
                last_light: Rgba::rgb(0.937, 0.875, 0.557),
                last_dark: Rgba::rgb(0.655, 0.667, 0.353),
            },
            BoardTheme::Pilgrims => ThemeColors {
                light: Rgba::rgb(0.953, 0.894, 0.827),
                dark: Rgba::rgb(0.706, 0.522, 0.400),
                selected: Rgba::rgb(0.925, 0.686, 0.286),
                last_light: Rgba::rgb(0.949, 0.839, 0.573),
                last_dark: Rgba::rgb(0.827, 0.671, 0.380),
            },
            BoardTheme::StillWater => ThemeColors {
                light: Rgba::rgb(0.875, 0.894, 0.906),
                dark: Rgba::rgb(0.400, 0.502, 0.565),
                selected: Rgba::rgb(0.843, 0.784, 0.569),
                last_light: Rgba::rgb(0.816, 0.855, 0.800),
                last_dark: Rgba::rgb(0.573, 0.659, 0.639),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = Theme> {
        BoardTheme::ALL.into_iter().flat_map(|colors| {
            [false, true].map(|light| Theme {
                colors,
                light,
                over_picture: false,
            })
        })
    }

    #[test]
    fn contrast_matches_known_pairs() {
        let black = Rgba::rgb(0.0, 0.0, 0.0);
        let white = Rgba::rgb(1.0, 1.0, 1.0);
        assert!((black.contrast(white) - 21.0).abs() < 0.01);
        assert!((white.contrast(white) - 1.0).abs() < 0.01);
    }

    #[test]
    fn every_theme_can_be_read() {
        for theme in all() {
            let pal = theme.gui_palette();
            for surface in [pal.bg, pal.panel, pal.well] {
                for text in [
                    pal.text_primary,
                    pal.text_secondary,
                    pal.as_text(pal.accent),
                ] {
                    let contrast = text.contrast(surface);
                    assert!(contrast >= READABLE, "{theme:?}: {text:?} {contrast}");
                }
            }
            for surface in [pal.bg, pal.panel, pal.well] {
                let contrast = pal.accent.contrast(surface);
                assert!(contrast >= VISIBLE, "{theme:?}: accent {contrast}");
            }
            assert!(
                GuiPalette::ON_ACCENT.contrast(pal.main) >= READABLE,
                "{theme:?}"
            );
        }
    }

    #[test]
    fn states_are_told_apart_from_each_other_and_from_the_accent() {
        const TONES: [Tone; 4] = [Tone::Running, Tone::Done, Tone::Paused, Tone::Failed];
        let apart = |a: Rgba, b: Rgba| {
            ((a.r - b.r).powi(2) + (a.g - b.g).powi(2) + (a.b - b.b).powi(2)).sqrt()
        };
        for theme in all() {
            let pal = theme.gui_palette();
            for (index, tone) in TONES.into_iter().enumerate() {
                let color = pal.tone(tone);
                assert!(apart(color, pal.accent) > 0.25, "{theme:?}: {tone:?}");
                assert!(GuiPalette::ON_ACCENT.contrast(color) >= READABLE);
                for surface in [pal.bg, pal.panel, pal.well] {
                    let contrast = color.contrast(surface);
                    assert!(contrast >= VISIBLE, "{theme:?}: {tone:?} {contrast}");
                }
                for other in &TONES[index + 1..] {
                    assert!(apart(color, pal.tone(*other)) > 0.25, "{tone:?} {other:?}");
                }
            }
            let chosen = pal.chosen();
            assert!(pal.text_primary.contrast(chosen) >= READABLE, "{theme:?}");
            assert!(apart(chosen, pal.bg) > 0.15, "{theme:?}");
            assert!(
                apart(pal.sole, pal.panel) > 0.15,
                "{theme:?}: buttons need a side"
            );
            assert!(GuiPalette::ON_ACCENT.contrast(pal.main_hover()) >= READABLE);
        }
    }

    #[test]
    fn every_theme_has_opaque_palette() {
        for theme in all() {
            let pal = theme.gui_palette();
            assert!((pal.bg.a - 1.0).abs() < f32::EPSILON);
            let colors = theme.colors.colors();
            assert_eq!(pal.is_light(), theme.light);
            assert!(colors.light.r > colors.dark.r || colors.light.g > colors.dark.g);
        }
    }

    #[test]
    fn rgba_roundtrip_u8() {
        let c = Rgba::rgb(1.0, 0.0, 0.5);
        assert_eq!(c.to_u8()[0], 255);
        assert_eq!(c.to_u8()[1], 0);
    }
}
