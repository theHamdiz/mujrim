//! Persisted GUI settings and navigation enums.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use mujrim_study::durable;

use super::arrows::{ArrowColor, ArrowShape, ArrowSize};
use super::audio::{Music, SoundTheme};
use super::backdrop::Backdrop;
use super::board_look::BoardLook;
use super::choices::LastChoices;
use super::engine::EngineConfig;
use super::feature::{self, Feature};
use super::holidays::{Festive, Occasion};
use super::music::Tune;
use super::palette::BoardTheme;
use super::pieces::PieceSet;
use super::play_clock::PlayTime;
use super::radio::Station;
use super::upkeep::Upkeep;

/// What becomes of a captured piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CaptureAnimStyle {
    Knock,
    Slice,
    Shatter,
    Explosion,
    Fire,
    Vortex,
    #[serde(alias = "Spark")]
    Dust,
    Instant,
}

impl CaptureAnimStyle {
    pub const ALL: [Self; 8] = [
        Self::Knock,
        Self::Slice,
        Self::Shatter,
        Self::Explosion,
        Self::Fire,
        Self::Vortex,
        Self::Dust,
        Self::Instant,
    ];
}

impl std::fmt::Display for CaptureAnimStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Knock => "Knock",
            Self::Slice => "Slice",
            Self::Shatter => "Shatter",
            Self::Explosion => "Blast",
            Self::Fire => "Fire",
            Self::Vortex => "Vortex",
            Self::Dust => "Dust",
            Self::Instant => "Instant",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PieceAnimStyle {
    Slide,
    Arc,
    Bounce,
    Warp,
    Instant,
}

impl PieceAnimStyle {
    pub const ALL: [Self; 5] = [
        Self::Slide,
        Self::Arc,
        Self::Bounce,
        Self::Warp,
        Self::Instant,
    ];
}

impl std::fmt::Display for PieceAnimStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Slide => write!(f, "Slide"),
            Self::Arc => write!(f, "Arc hop"),
            Self::Bounce => write!(f, "Bounce"),
            Self::Warp => write!(f, "Warp"),
            Self::Instant => write!(f, "Instant"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CoordPosition {
    Inside,
    Outside,
    EverySquare,
}

impl CoordPosition {
    pub const ALL: [Self; 3] = [Self::Inside, Self::Outside, Self::EverySquare];
}

impl std::fmt::Display for CoordPosition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inside => write!(f, "Inside"),
            Self::Outside => write!(f, "Outside"),
            Self::EverySquare => write!(f, "On every square"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Play,
    Lichess,
    Servers,
    Tournaments,
    Bots,
    Learn,
    Repertoire,
    Analysis,
    Review,
    Players,
    Tools,
    Ateed,
    About,
}

impl Screen {
    pub const ALL: [Self; 14] = [
        Self::Home,
        Self::Play,
        Self::Lichess,
        Self::Servers,
        Self::Tournaments,
        Self::Bots,
        Self::Learn,
        Self::Repertoire,
        Self::Analysis,
        Self::Review,
        Self::Players,
        Self::Tools,
        Self::Ateed,
        Self::About,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Play => "Play",
            Self::Lichess => "Lichess",
            Self::Servers => "Servers",
            Self::Analysis => "Analysis",
            Self::Review => "Review",
            Self::Players => "Opponents",
            Self::Learn => "Learn",
            Self::Repertoire => "Repertoire",
            Self::Tournaments => "Tournaments",
            Self::Bots => "Bots",
            Self::Tools => "Tools",
            Self::Ateed => "Develop",
            Self::About => "About",
        }
    }

    /// Whether games are played on the board of this screen. They can end without the last position
    /// saying so.
    pub const fn holds_a_game(self) -> bool {
        matches!(self, Self::Play | Self::Lichess | Self::Servers)
    }

    /// Whether the board of this screen is there to practise on.
    pub const fn is_for_practice(self) -> bool {
        matches!(self, Self::Learn | Self::Repertoire)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum StudyTab {
    #[default]
    Learn,
    Endings,
    Studies,
    Courses,
}

impl StudyTab {
    pub const ALL: [Self; 4] = [Self::Learn, Self::Endings, Self::Studies, Self::Courses];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Learn => "Puzzles",
            Self::Endings => "Endings",
            Self::Studies => "Studies",
            Self::Courses => "Courses",
        }
    }
}

impl std::fmt::Display for StudyTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// The pages of Repertoire.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RepertoireTab {
    #[default]
    Openings,
    Explorer,
    Lines,
}

impl RepertoireTab {
    pub const ALL: [Self; 3] = [Self::Openings, Self::Explorer, Self::Lines];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Openings => "Openings",
            Self::Explorer => "Explorer",
            Self::Lines => "My lines",
        }
    }
}

impl std::fmt::Display for RepertoireTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// The pages of a reviewed game.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReviewTab {
    #[default]
    Report,
    Moves,
}

impl ReviewTab {
    pub const ALL: [Self; 2] = [Self::Report, Self::Moves];
}

impl std::fmt::Display for ReviewTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Report => "Report",
            Self::Moves => "Moves",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionsTab {
    You,
    Look,
    Shown,
    Board,
    Playing,
    Arrows,
    Sound,
    Engine,
    Downloads,
}

impl OptionsTab {
    pub const ALL: [Self; 9] = [
        Self::You,
        Self::Look,
        Self::Shown,
        Self::Board,
        Self::Playing,
        Self::Arrows,
        Self::Sound,
        Self::Engine,
        Self::Downloads,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::You => "You",
            Self::Look => "Look",
            Self::Shown => "Show and hide",
            Self::Board => "Board",
            Self::Playing => "Playing",
            Self::Arrows => "Arrows",
            Self::Sound => "Sound",
            Self::Engine => "Engine",
            Self::Downloads => "Downloads",
        }
    }

    /// What the page is for.
    pub const fn about(self) -> &'static str {
        match self {
            Self::You => "Your name, and the names you play under elsewhere.",
            Self::Look => "Theme, size and letters.",
            Self::Shown => "Switch off what you do not use.",
            Self::Board => "Squares, pieces and what is marked on them.",
            Self::Playing => "How moves are made and shown.",
            Self::Arrows => "What is drawn over the board.",
            Self::Sound => "Music and the sounds of the board.",
            Self::Engine => "How much an engine may use, and what it may read.",
            Self::Downloads => "Files that make engines stronger.",
        }
    }
}

/// Whether the app is dark or light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Appearance {
    #[default]
    Dark,
    Light,
    /// As the desktop is, also when that changes.
    System,
}

impl Appearance {
    /// Whether the app is light, where `system` says it for the desktop.
    pub const fn is_light(self, system: bool) -> bool {
        match self {
            Self::Dark => false,
            Self::Light => true,
            Self::System => system,
        }
    }
}

impl Appearance {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::System];
}

impl std::fmt::Display for Appearance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::System => "System",
        })
    }
}

/// How large everything is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InterfaceSize {
    /// By the size of the window.
    #[default]
    Automatic,
    Small,
    Normal,
    Large,
    Huge,
}

impl InterfaceSize {
    pub const ALL: [Self; 5] = [
        Self::Automatic,
        Self::Small,
        Self::Normal,
        Self::Large,
        Self::Huge,
    ];

    /// The scale for a window of `width` by `height` pixels.
    pub fn scale(self, width: f64, height: f64) -> f64 {
        match self {
            Self::Automatic => super::layout::roomy_scale(width, height),
            Self::Small => 0.9,
            Self::Normal => 1.0,
            Self::Large => 1.25,
            Self::Huge => 1.5,
        }
    }
}

impl std::fmt::Display for InterfaceSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Automatic => "Automatic",
            Self::Small => "90 %",
            Self::Normal => "100 %",
            Self::Large => "125 %",
            Self::Huge => "150 %",
        })
    }
}

/// What happens when a move in a puzzle was wrong and has been taken back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AfterMiss {
    /// The same puzzle again, until the tries are used up and the answer is shown.
    #[default]
    TryAgain,
    NextPuzzle,
}

impl AfterMiss {
    pub const ALL: [Self; 2] = [Self::TryAgain, Self::NextPuzzle];
}

impl std::fmt::Display for AfterMiss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TryAgain => "Try again",
            Self::NextPuzzle => "Next puzzle",
        })
    }
}

/// How many tries a puzzle can have before its answer is shown.
pub const PUZZLE_TRIES: (i32, i32) = (1, 10);

/// Counts the redesigns of the app that brought new themes or fonts.
const LOOK: u32 = 6;

const fn first_look() -> u32 {
    1
}

/// The names a person plays under elsewhere. Empty where there is none.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Accounts {
    pub lichess: String,
    pub chess_com: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// The look these settings were made for. Older files do not say.
    #[serde(default = "first_look")]
    pub look: u32,
    pub board_theme: BoardTheme,
    pub festive: Festive,
    /// The holiday that the app is dressed up for. It is never saved.
    #[serde(skip)]
    pub worn: Option<Occasion>,
    pub appearance: Appearance,
    pub piece_set: PieceSet,
    pub board: BoardLook,
    pub backdrop: Backdrop,
    pub show_coords: bool,
    pub anim_speed: i32,
    pub sfx_on: bool,
    pub bgm_on: bool,
    pub bgm_volume: i32,
    pub tune: Tune,
    /// The station that plays in place of the tune.
    pub radio: Option<Station>,
    /// Stations that were heard, the newest first.
    pub stations: Vec<Station>,
    pub sound_theme: SoundTheme,
    /// The parts of the app that are not shown.
    pub hidden: BTreeSet<Feature>,
    pub sidebar_width_px: f64,
    /// Whether the navigation has words beside its icons.
    pub nav_open: bool,
    pub auto_flip_black: bool,
    pub show_legal_moves: bool,
    pub show_last_move: bool,
    pub premoves_enabled: bool,
    pub capture_anim_style: CaptureAnimStyle,
    /// Whether a capture is felt on the whole board.
    pub board_shake: bool,
    /// Whether pages, dialogs, bars and numbers move to their places.
    pub ui_motion: bool,
    /// Whether strong moves and a mate are celebrated.
    pub celebrate: bool,
    pub piece_anim_style: PieceAnimStyle,
    pub coord_position: CoordPosition,
    pub multi_premoves: bool,
    /// Whether a pawn at the end of the board becomes a queen without asking.
    pub always_queen: bool,
    pub draw_arrows: bool,
    pub arrow_shape: ArrowShape,
    pub arrow_color: ArrowColor,
    pub arrow_size: ArrowSize,
    pub interface_size: InterfaceSize,
    pub piece_slide: bool,
    pub last_move_arrow: bool,
    pub ponder_arrow: bool,
    pub show_threats: bool,
    pub dock_height_px: f64,
    pub eval_bar_engine: String,
    pub study_tab: StudyTab,
    pub repertoire_tab: RepertoireTab,
    pub review_tab: ReviewTab,
    pub explain_speak: bool,
    pub ui_font: String,
    pub mono_font: String,
    pub custom_font_paths: Vec<String>,
    /// Shows scores, lines and arrows of the engine while a person plays.
    pub engine_help_in_games: bool,
    /// Gives the moves of games between engines and of finished games their signs at once.
    pub judge_games: bool,
    /// Asks before a bad move against an engine counts.
    pub warn_of_blunders: bool,
    pub after_miss: AfterMiss,
    /// The tries at a puzzle, with the first one.
    pub puzzle_tries: i32,
    /// What the person here is called in games and their files. Empty stands for "You".
    pub player_name: String,
    /// The files of the engines on the analysis board. Empty: the first that works.
    pub analysis_engines: Vec<String>,
    /// The folder with the training runs. Empty: looked for near the app.
    pub training_folder: String,
    pub engine: EngineConfig,
    /// The clocks of new games on the Play board.
    pub play_time: PlayTime,
    pub accounts: Accounts,
    /// Keeping up with the games played there.
    pub upkeep: Upkeep,
    /// Whether the app has asked where the person plays.
    pub welcomed: bool,
    pub last: LastChoices,
}

impl AppSettings {
    /// Whether the app still has to ask where the person plays.
    pub fn is_new_here(&self) -> bool {
        let Accounts { lichess, chess_com } = &self.accounts;
        !self.welcomed && lichess.is_empty() && chess_com.is_empty()
    }

    /// The colours in use: those of a holiday, or those that were chosen.
    pub fn theme_now(&self) -> BoardTheme {
        self.worn
            .map_or(self.board_theme, |worn| worn.holiday.colors())
    }

    /// Takes the look of the present holiday off until the next one, or until the next year.
    pub fn wear_own_look(&mut self) {
        if let Some(worn) = self.worn {
            self.festive.put_off(&worn);
        }
    }

    /// The picture behind the pages, that of a holiday or the one that was chosen.
    pub fn backdrop_now(&self) -> Backdrop {
        match self.worn {
            Some(worn) => Backdrop {
                scene: worn.holiday.scene(),
                ..self.backdrop
            },
            None => self.backdrop,
        }
    }

    pub fn show(&mut self, part: Feature, shown: bool) {
        if shown {
            self.hidden.remove(&part);
        } else {
            self.hidden.insert(part);
        }
    }

    /// The pages of Learn that are not hidden.
    pub fn study_pages(&self) -> Vec<StudyTab> {
        let hidden = |page| Feature::of_learn(page).is_some_and(|part| self.hidden.contains(&part));
        let mut pages = Vec::from(StudyTab::ALL);
        pages.retain(|page| !hidden(*page));
        pages
    }

    /// The page of Learn that is open. One that was hidden gives way to the puzzles.
    pub fn study_page(&self) -> StudyTab {
        let open = self.study_pages().contains(&self.study_tab);
        if open {
            self.study_tab
        } else {
            StudyTab::default()
        }
    }

    /// What is heard while music is on.
    pub fn music(&self) -> Music {
        match &self.radio {
            Some(station) => Music::Radio(station.clone()),
            None => Music::Tune(self.tune),
        }
    }

    pub fn own_name(&self) -> &str {
        match self.player_name.trim() {
            "" => "You",
            name => name,
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            look: LOOK,
            board_theme: BoardTheme::Classic,
            festive: Festive::default(),
            worn: None,
            appearance: Appearance::Dark,
            piece_set: PieceSet::Cburnett,
            board: BoardLook::default(),
            backdrop: Backdrop::default(),
            show_coords: true,
            anim_speed: 1,
            sfx_on: true,
            bgm_on: true,
            bgm_volume: 50,
            tune: Tune::default(),
            radio: None,
            stations: Vec::new(),
            sound_theme: SoundTheme::Wood,
            hidden: feature::hidden_at_first(),
            sidebar_width_px: super::layout::SIDEBAR_IDEAL_PX,
            nav_open: true,
            auto_flip_black: false,
            show_legal_moves: true,
            show_last_move: true,
            premoves_enabled: true,
            capture_anim_style: CaptureAnimStyle::Knock,
            board_shake: true,
            ui_motion: true,
            celebrate: true,
            piece_anim_style: PieceAnimStyle::Slide,
            coord_position: CoordPosition::Inside,
            multi_premoves: true,
            always_queen: false,
            draw_arrows: true,
            arrow_shape: ArrowShape::Smart,
            arrow_color: ArrowColor::Orange,
            arrow_size: ArrowSize::Normal,
            interface_size: InterfaceSize::Automatic,
            piece_slide: true,
            last_move_arrow: false,
            ponder_arrow: true,
            show_threats: true,
            dock_height_px: super::layout::DOCK_OPEN_PX,
            eval_bar_engine: EVAL_BAR_DEFAULT_ENGINE.to_owned(),
            study_tab: StudyTab::Learn,
            repertoire_tab: RepertoireTab::Openings,
            review_tab: ReviewTab::Report,
            explain_speak: false,
            ui_font: DEFAULT_UI_FONT.to_owned(),
            mono_font: DEFAULT_MONO_FONT.to_owned(),
            custom_font_paths: Vec::new(),
            engine_help_in_games: false,
            judge_games: true,
            warn_of_blunders: false,
            after_miss: AfterMiss::default(),
            puzzle_tries: 3,
            player_name: String::new(),
            analysis_engines: Vec::new(),
            training_folder: String::new(),
            engine: EngineConfig::default(),
            play_time: PlayTime::default(),
            accounts: Accounts::default(),
            upkeep: Upkeep::default(),
            welcomed: false,
            last: LastChoices::default(),
        }
    }
}

pub const EVAL_BAR_DEFAULT_ENGINE: &str = mujrim_protocols::catalog::DEFAULT_MUJRIM_ENGINE_ID;
pub const DEFAULT_UI_FONT: &str = "Onest";
pub const DEFAULT_MONO_FONT: &str = "JetBrains Mono";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalBarEngineChoice {
    pub id: String,
    pub label: String,
}

impl std::fmt::Display for EvalBarEngineChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// The files of settings that were there but could not be read.
fn unread() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    static UNREAD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    UNREAD.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AppSettings {
    pub fn config_path() -> PathBuf {
        super::storage::config_dir().join("settings.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        let text = match std::fs::read_to_string(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Self::default(),
            text => text.ok(),
        };
        let is_toml = |text: &String| toml::from_str::<toml::Table>(text).is_ok();
        let Some(text) = text.filter(is_toml) else {
            unread().insert(path);
            return Self::default();
        };
        Self::read(&text)
    }

    /// Reads what can be read. A value that means nothing to this version costs only itself.
    fn read(text: &str) -> Self {
        let whole = toml::from_str::<Self>(text);
        let settings = whole.or_else(|_| {
            let mut entries = toml::from_str::<toml::Table>(text)?;
            let reads = |name: &str, value: toml::Value| {
                let alone = toml::Table::from_iter([(name.to_owned(), value)]);
                alone.try_into::<Self>().is_ok()
            };
            entries.retain(|name, value| {
                if reads(name, value.clone()) {
                    return true;
                }
                if let toml::Value::Table(group) = value {
                    group.retain(|inner, value| {
                        let alone = toml::Table::from_iter([(inner.to_owned(), value.clone())]);
                        reads(name, toml::Value::Table(alone))
                    });
                }
                reads(name, value.clone())
            });
            entries.try_into()
        });
        settings.map_or_else(|_| Self::default(), Self::in_the_present_look)
    }

    /// Themes chosen under an older look start once from the default of the present one.
    fn in_the_present_look(mut self) -> Self {
        if self.look < 2 {
            self.board_theme = BoardTheme::Classic;
        }
        // The font of the looks before this one, which the app no longer brings along.
        if self.look < 3 && self.ui_font == "Inter" {
            DEFAULT_UI_FONT.clone_into(&mut self.ui_font);
        }
        // The way a captured piece went by default before this look.
        if self.look < 4 && self.capture_anim_style == CaptureAnimStyle::Shatter {
            self.capture_anim_style = CaptureAnimStyle::Knock;
        }
        // Ivory was the one light theme before every theme could be either.
        if self.look < 5 && self.board_theme == BoardTheme::Ivory {
            self.appearance = Appearance::Light;
        }
        // Develop was in the navigation of everybody.
        if self.look < 6 {
            self.show(Feature::Develop, true);
        }
        self.look = LOOK;
        self
    }

    pub fn save(&self) {
        if let Err(error) = self.try_save() {
            eprintln!("{error}");
        }
    }

    pub fn try_save(&self) -> Result<(), String> {
        let path = Self::config_path();
        // These settings do not know what stands in a file that could not be read.
        let aside = if unread().contains(&path) && path.exists() {
            durable::put_aside(&path).map(drop)
        } else {
            Ok(())
        };
        aside
            .inspect(|()| {
                unread().remove(&path);
            })
            .and_then(|()| toml::to_string_pretty(self).map_err(|error| error.to_string()))
            .and_then(|text| {
                if durable::read_text(&path).as_ref() == Some(&text) {
                    return Ok(());
                }
                durable::atomic_write_text(&path, &text)
            })
            .map_err(|error| format!("The settings could not be saved: {error}"))
    }
}

/// Live tail is `None`; earlier plies stay `Some`.
pub const fn review_cursor_for_view(ply: usize, len: usize) -> Option<usize> {
    if ply >= len { None } else { Some(ply) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::board_look::SquareColors;

    #[test]
    fn one_value_that_cannot_be_read_costs_only_itself() {
        let text = "board_theme = \"Neon\"\nbgm_volume = 20\nsfx_on = false\nlook = 3\n\
                    unknown = 4\n\
                    capture_anim_style = \"Spark\"\n[engine]\nhash_mb = 128\n";
        let settings = AppSettings::read(text);
        assert_eq!(settings.board_theme, BoardTheme::Classic);
        assert_eq!((settings.bgm_volume, settings.sfx_on), (20, false));
        assert_eq!(settings.engine.hash_mb, 128);
        assert_eq!(settings.capture_anim_style, CaptureAnimStyle::Dust);
        assert_eq!(AppSettings::read("not [ toml").bgm_volume, 50);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_put_aside() {
        let path = AppSettings::config_path();
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        std::fs::write(&path, "bgm_volume = 20\n not [ toml").expect("a broken file");
        let settings = AppSettings::load();
        assert_eq!(settings.bgm_volume, AppSettings::default().bgm_volume);
        settings.try_save().expect("saved");
        settings.try_save().expect("saved again");
        let aside = path.with_file_name("settings.toml.broken");
        let kept = std::fs::read_to_string(&aside).expect("the old file");
        assert!(kept.starts_with("bgm_volume = 20"));
        assert!(!path.with_file_name("settings.toml.broken.2").exists());
        let text = std::fs::read_to_string(&path).expect("the new file");
        assert!(toml::from_str::<AppSettings>(&text).is_ok());
    }

    #[test]
    fn one_wrong_value_in_a_group_costs_only_itself() {
        let text = "[board]\ncolors = \"Coral\"\nmaterial = \"Velvet\"\nown_dark = \"blue\"\n\
                    board_percent = 80\n[engine]\nhash_mb = 128\n";
        let settings = AppSettings::read(text);
        let expected = BoardLook {
            colors: SquareColors::Coral,
            board_percent: 80,
            ..BoardLook::default()
        };
        assert_eq!(settings.board, expected);
        assert_eq!(settings.engine.hash_mb, 128);
    }

    #[test]
    fn an_older_file_gets_the_new_look_once() {
        let old: AppSettings =
            toml::from_str("board_theme = \"Royal\"\nui_font = \"Inter\"").expect("settings");
        let mut now = old.in_the_present_look();
        assert_eq!(now.ui_font, DEFAULT_UI_FONT);
        assert_eq!(now.board_theme, BoardTheme::Classic);
        now.board_theme = BoardTheme::Royal;
        let saved = toml::to_string(&now).expect("text");
        let again: AppSettings = toml::from_str(&saved).expect("settings");
        assert_eq!(again.in_the_present_look().board_theme, BoardTheme::Royal);
    }

    #[test]
    fn develop_is_hidden_from_new_people_and_kept_for_others() {
        assert_eq!(
            AppSettings::default().hidden,
            BTreeSet::from([Feature::Develop])
        );
        let mut before = AppSettings::read("look = 5");
        assert!(before.hidden.is_empty());
        before.show(Feature::Develop, false);
        before.show(Feature::Coach, false);
        let again = AppSettings::read(&toml::to_string(&before).expect("text"));
        assert_eq!(again.hidden, before.hidden);
    }

    #[test]
    fn a_light_theme_stays_light() {
        let old: AppSettings =
            toml::from_str("board_theme = \"Ivory\"\nlook = 4").expect("settings");
        assert_eq!(old.in_the_present_look().appearance, Appearance::Light);
    }

    #[test]
    fn engine_settings_are_kept() {
        let mut settings = AppSettings::default();
        settings.engine.threads = 3;
        settings.engine.eval_file = Some("/nets/own.nnue".to_owned());
        let saved = toml::to_string_pretty(&settings).expect("text");
        let again: AppSettings = toml::from_str(&saved).expect("settings");
        assert_eq!(again.engine, settings.engine);
        let older: AppSettings = toml::from_str("sfx_on = false").expect("settings");
        assert_eq!(older.engine, EngineConfig::default());
    }

    #[test]
    fn defaults_match_classic_cburnett() {
        let settings = AppSettings::default();
        assert_eq!(settings.board_theme, BoardTheme::Classic);
        assert_eq!(settings.piece_set, PieceSet::Cburnett);
        assert!(settings.piece_slide);
        assert!(settings.show_threats);
        assert_eq!(BoardTheme::ALL.len(), 14);
        assert_eq!(CaptureAnimStyle::ALL.len(), 8);
        assert_eq!(PieceAnimStyle::ALL.len(), 5);
        assert_eq!(CoordPosition::ALL.len(), 3);
        assert!(settings.bgm_on);
        assert!(
            (settings.sidebar_width_px - crate::app_core::layout::SIDEBAR_IDEAL_PX).abs()
                < f64::EPSILON
        );
        assert_eq!(settings.eval_bar_engine, EVAL_BAR_DEFAULT_ENGINE);
        assert_eq!(settings.study_tab, StudyTab::Learn);
        assert_eq!(settings.ui_font, DEFAULT_UI_FONT);
        assert_eq!(settings.mono_font, DEFAULT_MONO_FONT);
        assert!(!settings.explain_speak);
        assert!(
            (settings.dock_height_px - crate::app_core::layout::DOCK_OPEN_PX).abs() < f64::EPSILON
        );
    }

    #[test]
    fn screens_are_numbered_in_the_order_they_are_listed() {
        for (index, screen) in Screen::ALL.into_iter().enumerate() {
            assert_eq!(screen as usize, index, "{}", screen.label());
        }
    }

    #[test]
    fn toml_round_trip_keeps_floem_only_fields() {
        let settings = AppSettings {
            draw_arrows: false,
            show_threats: false,
            bgm_on: false,
            capture_anim_style: CaptureAnimStyle::Shatter,
            piece_anim_style: PieceAnimStyle::Warp,
            sidebar_width_px: 400.0,
            ui_font: "Custom".to_owned(),
            mono_font: "JetBrains Mono".to_owned(),
            explain_speak: true,
            custom_font_paths: vec!["/tmp/Custom.ttf".to_owned()],
            ..AppSettings::default()
        };
        let encoded = toml::to_string(&settings).expect("encode");
        let decoded: AppSettings = toml::from_str(&encoded).expect("decode");
        assert!(!decoded.draw_arrows);
        assert!(!decoded.show_threats);
        assert!(!decoded.bgm_on);
        assert_eq!(decoded.capture_anim_style, CaptureAnimStyle::Shatter);
        assert_eq!(decoded.piece_anim_style, PieceAnimStyle::Warp);
        assert!((decoded.sidebar_width_px - 400.0).abs() < f64::EPSILON);
        assert_eq!(decoded.ui_font, "Custom");
        assert_eq!(decoded.mono_font, "JetBrains Mono");
        assert!(decoded.explain_speak);
        assert_eq!(
            decoded.custom_font_paths,
            vec!["/tmp/Custom.ttf".to_owned()]
        );
    }

    #[test]
    fn review_cursor_treats_tail_as_live() {
        assert_eq!(review_cursor_for_view(0, 0), None);
        assert_eq!(review_cursor_for_view(3, 3), None);
        assert_eq!(review_cursor_for_view(2, 3), Some(2));
    }

    #[test]
    fn draw_arrows_survives_a_simulated_move_patch() {
        let settings = AppSettings {
            draw_arrows: true,
            ..AppSettings::default()
        };
        let encoded = toml::to_string(&settings).expect("encode");
        let mut decoded: AppSettings = toml::from_str(&encoded).expect("decode");
        decoded.anim_speed = 2;
        assert!(decoded.draw_arrows);
    }
}
