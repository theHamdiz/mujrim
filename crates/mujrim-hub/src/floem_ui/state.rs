//! Reactive application state shared across Floem views.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use floem::kurbo::Size;
use floem::prelude::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::reactive::{ArcRwSignal, Effect, Memo, Scope};
use mujrim_study::database::{GameSummary, StudyDatabase};
use mujrim_study::opening::{OpeningExplorer, PrepSide, SavedLine};
use mujrim_study::progress::Progress;
use mujrim_study::study_doc::Study;
use mujrim_study::tournament_store::StoredTournament;
use mujrim_study::training_store::{TrainingItem, TrainingStore};

use mujrim_study::annotation::MoveAnnotation;

use crate::app_core::acclaim::Honour;
use crate::app_core::ateed_studio;
use crate::app_core::audio::SoundEngine;
use crate::app_core::background;
use crate::app_core::board_art::Texture;
use crate::app_core::choices::LastChoices;
use crate::app_core::engine::{EngineConfig, GameMode, PlayerConfig, TelemetrySnapshot};
use crate::app_core::engine_check::EngineHealth;
use crate::app_core::feature::Feature;
use crate::app_core::game_kind::GameKind;
use crate::app_core::hub::CoinFlipState;
use crate::app_core::installed::Installed;
use crate::app_core::layout;
use crate::app_core::layout::EventTab;
use crate::app_core::match_controller;
use crate::app_core::motion::{AnimPace, Manner};
use crate::app_core::palette::Theme;
use crate::app_core::pieces::PieceAssets;
use crate::app_core::play_clock::PlayClock;
use crate::app_core::radio::Report;
use crate::app_core::recording::RecordingEngine;
use crate::app_core::settings::PieceAnimStyle;
use crate::app_core::settings::{AppSettings, OptionsTab, Screen};
use crate::app_core::today::{self, OwnGames};
use crate::app_core::tournament_arena::ArenaSlot;
use crate::app_core::tournament_live::{LiveTournamentHandle, LiveTournamentSnapshot};
use crate::app_core::tournament_setup::TournamentSetup;
use ateed_studio::AteedDataSource;

use super::confirm::Confirm;
use super::coursebook::BookState;
use super::courses::CourseState;
use super::develop::DevelopState;
use super::downloads::{Download, EngineHere};
use super::endings::EndingState;
use super::explore::{ExploreState, LiveHandle};
use super::holidays::HolidayState;
use super::lichess::{LichessHandle, LichessState};
use super::likeness::LikenessState;
use super::music::MusicState;
use super::openings::{LibraryRead, OpeningsState};
use super::passage::Passage;
use super::player_lists::ListsState;
use super::players::PlayersState;
use super::practice::PracticeState;
use super::reviews::{ReviewHandle, ReviewState};
use super::screens::tools::ToolsState;
use super::servers::{ServersHandle, ServersState};
use super::session::BoardSession;
use super::share::ShareState;
use super::soon::Soon;
use super::upkeep::UpkeepState;
use super::verdicts::JudgeHandle;
use super::widgets::Rows;

#[derive(Clone, Copy)]
pub struct AppState {
    pub screen: RwSignal<Screen>,
    /// The board this copy of the state works on. See [`AppState::on`].
    pub board: BoardSession,
    boards: RwSignal<[BoardSession; Screen::ALL.len()]>,
    pub window_size: RwSignal<Size>,
    /// How much larger everything in the window is drawn.
    pub window_scale: RwSignal<f64>,
    pub maximized: RwSignal<bool>,
    /// Play shows the players and engine settings instead of its board.
    pub play_setup: RwSignal<bool>,
    pub game_generation: RwSignal<u64>,
    pub searching: RwSignal<bool>,
    pub selected_mode: RwSignal<GameMode>,
    /// Who plays the next game. The running one keeps the players of its board.
    next_white: RwSignal<PlayerConfig>,
    next_black: RwSignal<PlayerConfig>,
    pub engine_cfg: RwSignal<EngineConfig>,
    pub settings: RwSignal<AppSettings>,
    /// The engines on this computer. `actions::look_for_engines` brings it up to date.
    pub installed: RwSignal<Arc<Installed>>,
    pub looks_for_engines: RwSignal<bool>,
    /// The event that was running when the app ended.
    pub left_event: RwSignal<Option<String>>,
    /// Whether the desktop is light, as far as it says.
    pub system_light: RwSignal<bool>,
    theme_now: Memo<Theme>,
    text_font_now: Memo<String>,
    numbers_font_now: Memo<String>,
    /// The families of the fonts that the person added.
    pub own_fonts: RwSignal<Vec<String>>,
    hidden_now: Memo<BTreeSet<Feature>>,
    /// The picture behind the app, once it is ready.
    pub backdrop: RwSignal<Option<Texture>>,
    /// Why the last picture could not be used.
    pub backdrop_problem: RwSignal<String>,
    pub show_options: RwSignal<bool>,
    /// The guide to the signs of verdicts.
    pub show_signs: RwSignal<bool>,
    pub options_tab: RwSignal<OptionsTab>,
    /// The step that waits for a yes. See [`super::confirm`].
    pub confirm: RwSignal<Option<Confirm>>,
    /// What is known about the engine files.
    pub engine_health: RwSignal<BTreeMap<PathBuf, EngineHealth>>,
    pub lichess: LichessState,
    pub servers: ServersState,
    pub study_query: RwSignal<String>,
    pub study_results: RwSignal<Rows<GameSummary>>,
    pub library_read: RwSignal<LibraryRead>,
    pub training_due: RwSignal<Vec<TrainingItem>>,
    /// The own games in the library, for the plan of the day.
    pub own_games: RwSignal<OwnGames>,
    /// What `own_games` was read from.
    pub own_games_from: RwSignal<Option<today::Source>>,
    /// The next event, as the setup page edits it.
    pub tournament_setup: RwSignal<TournamentSetup>,
    /// Tournaments shows the setup page instead of the event.
    pub event_setup: RwSignal<bool>,
    /// What the event on the screen is played with.
    pub event_rules: RwSignal<TournamentSetup>,
    /// Two engines whose games are listed instead of all.
    pub event_pair: RwSignal<Option<(String, String)>>,
    /// An event ended while another screen was in front.
    pub event_news: RwSignal<bool>,
    pub tournament_snapshot: RwSignal<LiveTournamentSnapshot>,
    pub tournament_status: RwSignal<String>,
    pub selected_tournament_game_id: RwSignal<Option<usize>>,
    pub dock_open: RwSignal<bool>,
    pub event_tab: RwSignal<EventTab>,
    pub tables_download: Download,
    pub networks_download: Download,
    pub engines_download: Download,
    /// What is here of the engines that can be downloaded.
    pub engines_here: RwSignal<Vec<EngineHere>>,
    pub syzygy_piece_set: RwSignal<updater::syzygy::SyzygyPieceSet>,
    pub recording_label: RwSignal<String>,
    pub home_opens: Passage,
    pub coin_flip: RwSignal<CoinFlipState>,
    pub engine_retries: RwSignal<u8>,
    pub bgm_on: RwSignal<bool>,
    pub tournament_event: RwSignal<String>,
    pub tournament_site: RwSignal<String>,
    pub explore: ExploreState,
    pub reviews: ReviewState,
    pub practice: PracticeState,
    /// The courses that people make, and the one that is open.
    pub book: BookState,
    pub players: PlayersState,
    pub lists: ListsState,
    pub upkeep: UpkeepState,
    pub holidays: HolidayState,
    pub likeness: LikenessState,
    pub music: MusicState,
    pub share: ShareState,
    pub courses: CourseState,
    pub endings: EndingState,
    /// Whether the explorer counts the own games in place of those on Lichess.
    pub explore_own: RwSignal<bool>,
    pub tools: ToolsState,
    pub openings: OpeningsState,
    pub saved_lines: RwSignal<Vec<SavedLine>>,
    /// The saved line that is on the board to be changed.
    pub line_open: RwSignal<Option<String>>,
    pub line_name: RwSignal<String>,
    pub prep_notes: RwSignal<String>,
    pub prep_side: RwSignal<PrepSide>,
    pub studies: RwSignal<Vec<Study>>,
    pub study_title: RwSignal<String>,
    pub chapter_title: RwSignal<String>,
    pub tournament_history: RwSignal<Vec<StoredTournament>>,
    pub current_tournament_id: RwSignal<Option<String>>,
    /// The game on the Play board and the settings wait here for the disk.
    pub game_save: Soon,
    pub settings_save: Soon,
    pub game_resume_prompt: RwSignal<Option<crate::app_core::game_resume::ActiveGameCheckpoint>>,
    /// The clocks of the game on the Play board, if it has any.
    pub play_clock: RwSignal<Option<PlayClock>>,
    /// The rules of the next game, and the position of Chess960 that it begins with.
    pub game_kind: RwSignal<GameKind>,
    pub chess960_number: RwSignal<String>,
    /// What was found out about the engines of the next game.
    pub readiness: RwSignal<Vec<(super::readiness::Wanted, super::readiness::Readiness)>>,
    /// Whether the game starts as soon as its engines are ready.
    pub start_waits: RwSignal<bool>,
    /// Whether an event starts as soon as its engines are checked.
    pub event_waits: RwSignal<bool>,
    /// Why the game did not start.
    pub start_problem: RwSignal<String>,
    pub clock_now_ms: RwSignal<u64>,
    pub focused_live_key: RwSignal<Option<String>>,
    pub announced_played_games: RwSignal<usize>,
    pub tournament_ui_fingerprint: RwSignal<u64>,
    pub tournament_heavy_fingerprint: RwSignal<u64>,
    pub arena_slots: RwSignal<Vec<ArenaSlot>>,
    pub ateed: AteedStudioState,
    pub develop: DevelopState,
}

#[derive(Clone, Copy)]
pub struct AteedStudioState {
    pub source_kind: RwSignal<String>,
    pub source_value: RwSignal<String>,
    pub source_weight: RwSignal<String>,
    pub sources: RwSignal<Vec<AteedDataSource>>,
    pub running: RwSignal<bool>,
    /// Self-play was asked to end and has not ended yet.
    pub stopping: RwSignal<bool>,
    pub datagen_paused: RwSignal<bool>,
    pub datagen_started_ms: RwSignal<u64>,
    pub progress: RwSignal<f32>,
    pub telemetry_kind: RwSignal<Option<updater::progress::JobKind>>,
    pub nps: RwSignal<u64>,
    pub games: RwSignal<u64>,
    pub positions: RwSignal<u64>,
    pub wdl: RwSignal<(u64, u64, u64)>,
    pub log: RwSignal<Vec<String>>,
    pub cli_available: RwSignal<bool>,
    pub cli_path: RwSignal<String>,
    pub data_path: RwSignal<String>,
    pub batch_positions: RwSignal<String>,
    pub batch_depth: RwSignal<String>,
    pub resume_prompt: RwSignal<Option<crate::app_core::ateed_resume::ActiveAteedJob>>,
    pub index_prompt: RwSignal<Option<ateed_studio::AteedIndexPrompt>>,
}

#[derive(Clone)]
pub struct AppHandles {
    pub assets: Rc<PieceAssets>,
    pub sound: Rc<RefCell<Option<SoundEngine>>>,
    /// What the station with this address says about itself.
    pub station_says: ArcRwSignal<Option<(String, Report)>>,
    /// Whether somebody waits to let go of the sound card.
    pub sound_rests: Rc<Cell<bool>>,
    pub recorder: RecordingEngine,
    pub training: Rc<RefCell<Option<TrainingStore>>>,
    /// How the puzzles went so far.
    pub progress: Rc<RefCell<Option<Progress>>>,
    pub explorer: Rc<RefCell<OpeningExplorer>>,
    pub tournament: Rc<RefCell<Option<LiveTournamentHandle>>>,
    /// The engines of the analysis board.
    pub live: LiveHandle,
    /// The review an engine is working on.
    pub review: ReviewHandle,
    /// The engine that judges the moves of the board in sight.
    pub judge: JudgeHandle,
    /// What listens to Lichess, and the bots that run.
    pub lichess: LichessHandle,
    /// The visit on a chess server.
    pub servers: ServersHandle,
    telemetry: [ArcRwSignal<TelemetrySnapshot>; Screen::ALL.len()],
    pub ui_scope: floem::reactive::Scope,
    #[cfg(feature = "book")]
    pub book: Rc<Option<types::book::OpeningBook>>,
}

impl AppState {
    /// Builds the state for the given sound output and engines, from the saved settings and
    /// library.
    pub fn with_environment(
        sound_cell: Option<SoundEngine>,
        installed: Installed,
    ) -> (Self, AppHandles) {
        // Timers and engine threads still read this while the window is closing,
        // so it does not belong to the window.
        Scope::new().enter(move || Self::build(sound_cell, installed))
    }

    fn build(mut sound_cell: Option<SoundEngine>, installed: Installed) -> (Self, AppHandles) {
        types::init();
        let settings = AppSettings::load();
        if let Some(engine) = sound_cell.as_mut() {
            engine.set_volume(settings.bgm_volume as f32 / 100.0);
            engine.set_sound_theme(settings.sound_theme);
        }
        let black = crate::app_core::logic::players_for_detected_engines(
            GameMode::HumanVsEngine,
            &installed.engines,
        )
        .1;
        let boards = Screen::ALL.map(BoardSession::new);
        let play = boards[Screen::Play as usize];
        let last = settings.last.clone();
        let (mode, white, black) =
            last.players()
                .unwrap_or((GameMode::HumanVsEngine, PlayerConfig::Human, black));
        play.status.set("Ready.".to_owned());
        let chosen = RwSignal::new(settings.clone());
        let system_light = RwSignal::new(settings.last.system_light);
        let backdrop = RwSignal::new(None);
        let has_backdrop = Memo::new(move |_| backdrop.with(Option::is_some));
        let state = Self {
            game_save: Soon::new(),
            settings_save: Soon::new(),
            screen: RwSignal::new(Screen::Home),
            board: play,
            boards: RwSignal::new(boards),
            window_size: RwSignal::new(last.window_size().into()),
            window_scale: RwSignal::new(1.0),
            maximized: RwSignal::new(last.maximized),
            play_setup: RwSignal::new(true),
            game_generation: RwSignal::new(0),
            searching: RwSignal::new(false),
            selected_mode: RwSignal::new(mode),
            next_white: RwSignal::new(white),
            next_black: RwSignal::new(black),
            engine_cfg: RwSignal::new(settings.engine.clone().within_limits()),
            settings: chosen,
            installed: RwSignal::new(Arc::new(installed)),
            looks_for_engines: RwSignal::new(false),
            left_event: RwSignal::new(None),
            system_light,
            text_font_now: Memo::new(move |_| chosen.with(|settings| settings.ui_font.clone())),
            numbers_font_now: Memo::new(move |_| {
                chosen.with(|settings| settings.mono_font.clone())
            }),
            own_fonts: RwSignal::new(Vec::new()),
            theme_now: Memo::new(move |_| {
                let system = system_light.get();
                chosen.with(|settings| Theme {
                    colors: settings.theme_now(),
                    light: settings.appearance.is_light(system),
                    over_picture: has_backdrop.get(),
                })
            }),
            hidden_now: Memo::new(move |_| chosen.with(|settings| settings.hidden.clone())),
            backdrop,
            backdrop_problem: RwSignal::new(String::new()),
            show_options: RwSignal::new(false),
            show_signs: RwSignal::new(false),
            options_tab: RwSignal::new(OptionsTab::Look),
            confirm: RwSignal::new(None),
            engine_health: RwSignal::new(BTreeMap::new()),
            lichess: LichessState::new(&last),
            servers: ServersState::new(&last),
            study_query: RwSignal::new(String::new()),
            study_results: RwSignal::default(),
            library_read: RwSignal::new(LibraryRead::Not),
            training_due: RwSignal::new(Vec::new()),
            own_games: RwSignal::new(OwnGames::default()),
            own_games_from: RwSignal::new(None),
            tournament_setup: RwSignal::new(last.tournament()),
            event_setup: RwSignal::new(true),
            event_rules: RwSignal::new(TournamentSetup::default()),
            event_pair: RwSignal::new(None),
            event_news: RwSignal::new(false),
            tournament_snapshot: RwSignal::new(LiveTournamentSnapshot::default()),
            tournament_status: RwSignal::new(String::new()),
            selected_tournament_game_id: RwSignal::new(None),
            dock_open: RwSignal::new(last.event_details_open),
            event_tab: RwSignal::new(EventTab::Crosstable),
            tables_download: Download::new(),
            networks_download: Download::new(),
            engines_download: Download::new(),
            engines_here: RwSignal::new(Vec::new()),
            syzygy_piece_set: RwSignal::new(updater::syzygy::SyzygyPieceSet::Standard),
            recording_label: RwSignal::new("Record".to_owned()),
            home_opens: Passage::new(),
            coin_flip: RwSignal::new(CoinFlipState::Idle),
            engine_retries: RwSignal::new(match_controller::DEFAULT_ENGINE_RETRIES),
            bgm_on: RwSignal::new(settings.bgm_on),
            tournament_event: RwSignal::new(last.event.clone()),
            tournament_site: RwSignal::new(String::new()),
            explore: ExploreState::new(last.analysis_lines),
            reviews: ReviewState::new(last.pace()),
            practice: PracticeState::new(last.puzzles()),
            book: BookState::new(last.course_for_everyone),
            players: PlayersState::new(&last),
            courses: CourseState::new(),
            endings: EndingState::new(),
            lists: ListsState::new(&last),
            upkeep: UpkeepState::default(),
            holidays: HolidayState::default(),
            likeness: LikenessState::new(),
            music: MusicState::new(settings.radio.is_some()),
            share: ShareState::new(&last),
            explore_own: RwSignal::new(last.explore_own),
            tools: ToolsState::new(&last),
            openings: OpeningsState::new(last.openings_shown, last.gambits_offered),
            saved_lines: RwSignal::new(Vec::new()),
            line_open: RwSignal::new(None),
            line_name: RwSignal::new(String::new()),
            prep_notes: RwSignal::new(String::new()),
            prep_side: RwSignal::new(if last.prepare_black {
                PrepSide::Black
            } else {
                PrepSide::White
            }),
            studies: RwSignal::new(Vec::new()),
            study_title: RwSignal::new("New study".to_owned()),
            chapter_title: RwSignal::new("Chapter 1".to_owned()),
            tournament_history: RwSignal::new(Vec::new()),
            current_tournament_id: RwSignal::new(None),
            game_resume_prompt: RwSignal::new(None),
            play_clock: RwSignal::new(None),
            readiness: RwSignal::new(Vec::new()),
            game_kind: RwSignal::new(GameKind::named(&last.game_kind).unwrap_or_default()),
            chess960_number: RwSignal::new(last.chess960_number.clone()),
            start_waits: RwSignal::new(false),
            event_waits: RwSignal::new(false),
            start_problem: RwSignal::new(String::new()),
            clock_now_ms: RwSignal::new(0),
            focused_live_key: RwSignal::new(None),
            announced_played_games: RwSignal::new(0),
            tournament_ui_fingerprint: RwSignal::new(0),
            tournament_heavy_fingerprint: RwSignal::new(0),
            arena_slots: RwSignal::new(Vec::new()),
            develop: DevelopState::new(
                Some(std::path::Path::new(&settings.training_folder))
                    .filter(|folder| !folder.as_os_str().is_empty()),
            ),
            ateed: AteedStudioState {
                source_kind: RwSignal::new("http".to_owned()),
                source_value: RwSignal::new(String::new()),
                source_weight: RwSignal::new("1".to_owned()),
                sources: RwSignal::new(Vec::new()),
                running: RwSignal::new(false),
                stopping: RwSignal::new(false),
                datagen_paused: RwSignal::new(false),
                datagen_started_ms: RwSignal::new(0),
                progress: RwSignal::new(0.0),
                telemetry_kind: RwSignal::new(None),
                nps: RwSignal::new(0),
                games: RwSignal::new(0),
                positions: RwSignal::new(0),
                wdl: RwSignal::new((0, 0, 0)),
                log: RwSignal::new(Vec::new()),
                cli_available: RwSignal::new(false),
                cli_path: RwSignal::new(String::new()),
                data_path: RwSignal::new(ateed_studio::default_datagen_output_str()),
                batch_positions: RwSignal::new("1000000".to_owned()),
                batch_depth: RwSignal::new("6".to_owned()),
                resume_prompt: RwSignal::new(None),
                index_prompt: RwSignal::new(None),
            },
        };
        let mut training = crate::app_core::practice::collection().ok();
        if let Some(store) = training.as_mut() {
            store.save_with(|save| {
                // The window goes on with what it has in memory, and the next answer tries again.
                background::later(move || drop(save()));
                Ok(())
            });
        }
        let due = training
            .as_ref()
            .map(|store| store.due(crate::app_core::logic::today_day()))
            .unwrap_or_default();
        state.training_due.set(due);
        let progress = crate::app_core::practice::progress().ok();
        if let Some(progress) = &progress {
            let today = crate::app_core::logic::today_day();
            state
                .practice
                .standing
                .set(crate::app_core::practice::Standing::of(progress, today));
        }
        let handles = AppHandles {
            assets: Rc::new(PieceAssets::load()),
            sound: Rc::new(RefCell::new(sound_cell)),
            station_says: ArcRwSignal::new(None),
            sound_rests: Rc::default(),
            recorder: RecordingEngine::new(),
            training: Rc::new(RefCell::new(training)),
            progress: Rc::new(RefCell::new(progress)),
            explorer: Rc::new(RefCell::new(OpeningExplorer::default())),
            tournament: Rc::new(RefCell::new(None)),
            live: Rc::new(RefCell::new(None)),
            judge: JudgeHandle::default(),
            lichess: LichessHandle::default(),
            servers: ServersHandle::default(),
            review: Rc::new(RefCell::new(None)),
            telemetry: Screen::ALL.map(|_| ArcRwSignal::new(TelemetrySnapshot::default())),
            ui_scope: floem::reactive::Scope::current(),
            #[cfg(feature = "book")]
            book: Rc::new(types::book::OpeningBook::load_default().ok()),
        };
        (state, handles)
    }

    /// The theme that is chosen. Other settings can change without disturbing who reads it.
    pub fn theme(self) -> Theme {
        self.theme_now.get()
    }

    /// The font of everything but the figures.
    pub fn text_font(self) -> String {
        self.text_font_now.get()
    }

    /// The font of scores, clocks, move numbers and lines of an engine.
    pub fn numbers_font(self) -> String {
        self.numbers_font_now.get()
    }

    /// Whether this part of the app is shown. Other settings do not disturb who asks.
    pub fn shows(self, part: Feature) -> bool {
        self.hidden_now.with(|hidden| !hidden.contains(&part))
    }

    /// The same state working on the board of `screen`.
    pub fn on(self, screen: Screen) -> Self {
        Self {
            board: self.boards.with_untracked(|boards| boards[screen as usize]),
            ..self
        }
    }

    /// Brings `screen` to the front and returns the state working on its board.
    pub fn open(self, screen: Screen) -> Self {
        self.screen.set(screen);
        self.on(screen)
    }

    /// Who plays this side in the next game.
    pub const fn next_player(self, white: bool) -> RwSignal<PlayerConfig> {
        if white {
            self.next_white
        } else {
            self.next_black
        }
    }

    /// Whether the person can see this board now.
    pub fn is_shown(self) -> bool {
        self.screen.get_untracked() == self.board.screen
    }

    /// What is chosen on the screens, apart from the options.
    pub fn choices(self) -> (EngineConfig, LastChoices) {
        let (width, height) = {
            let size = self.window_size.get() * self.window_scale.get();
            (size.width.round(), size.height.round())
        };
        let shared = self.share.choice.get();
        let mut last = LastChoices {
            event: self.tournament_event.get(),
            analysis_lines: self.explore.lines.get(),
            prepare_black: self.prep_side.get() == PrepSide::Black,
            event_details_open: self.dock_open.get(),
            system_light: self.system_light.get(),
            openings_shown: self.openings.shown.get(),
            gambits_offered: self.openings.offered.get(),
            explore_own: self.explore_own.get(),
            course_for_everyone: self.book.for_everyone.get(),
            table_time: self.tools.time.get(),
            ratings: (self.tools.own.get(), self.tools.other.get()),
            rating_pace: self.tools.pace.get(),
            player_site: self.players.site.get(),
            player_amount: self.players.amount.get(),
            player_list: self.lists.chosen.get(),
            share_format: shared.format,
            share_tempo: shared.tempo,
            share_pieces: shared.pieces,
            share_music: shared.music,
            game_kind: self.game_kind.get().to_string(),
            chess960_number: self.chess960_number.get(),
            window: (width, height),
            maximized: self.maximized.get(),
            lichess_account: self.lichess.chosen.get(),
            lichess_wish: self.lichess.wish.get(),
            lichess_bots: self.lichess.plans.get(),
            server: self.servers.address.get(),
            server_name: self.servers.name.get(),
            server_wish: self.servers.wish.get(),
            ..LastChoices::default()
        };
        last.set_players(
            self.selected_mode.get(),
            &self.next_white.get(),
            &self.next_black.get(),
        );
        self.tournament_setup
            .with(|setup| last.set_tournament(setup));
        last.set_pace(self.reviews.pace.get());
        last.set_puzzles(self.practice.choice.get());
        (self.engine_cfg.get(), last)
    }

    /// Saves the settings soon, and only once for everything that is set meanwhile.
    pub fn persist_settings(self) {
        self.settings_save
            .ask(Duration::from_millis(600), move || self.save_settings_now());
    }

    /// Saves the settings without waiting.
    pub fn save_settings_now(self) {
        self.settings_save.take();
        let mut settings = self.settings.get_untracked();
        (settings.engine, settings.last) = Effect::untrack(|| self.choices());
        background::later(move || settings.save());
    }

    /// Whether the navigation has words beside its icons.
    pub fn nav_open(self) -> bool {
        let wanted = self.settings.with(|settings| settings.nav_open);
        layout::nav_is_open(wanted, self.window_size.get().width)
    }

    /// Whether the window is as narrow as a phone.
    pub fn is_pocket(self) -> bool {
        layout::is_pocket(self.window_size.get().width)
    }

    /// The margin around a page of cards.
    pub fn page_margin(self) -> f64 {
        if self.is_pocket() { 12.0 } else { 24.0 }
    }

    /// The part of the window beside the navigation.
    pub fn room(self) -> Size {
        let window = self.window_size.get();
        if layout::is_pocket(window.width) {
            return Size::new(
                window.width,
                (window.height - layout::POCKET_BAR_PX).max(0.0),
            );
        }
        Size::new(
            (window.width - layout::nav_width(self.nav_open())).max(0.0),
            window.height,
        )
    }

    /// The width of a page of cards.
    pub fn page_width(self) -> f64 {
        layout::page_width(self.room().width)
    }

    /// How much is made of a move with this verdict. Without moving pieces there are no scenes.
    pub fn honour_of(self, verdict: MoveAnnotation) -> Honour {
        let still = self.manner().piece == PieceAnimStyle::Instant;
        if still || !self.settings.with_untracked(|settings| settings.celebrate) {
            Honour::Badge
        } else {
            Honour::of(verdict)
        }
    }

    /// How pieces move, as chosen in the options.
    pub fn manner(self) -> Manner {
        self.settings.with_untracked(|settings| Manner {
            pace: AnimPace::from_setting(settings.anim_speed),
            piece: if settings.piece_slide {
                settings.piece_anim_style
            } else {
                PieceAnimStyle::Instant
            },
            capture: settings.capture_anim_style,
        })
    }
}

impl AppHandles {
    /// Does `work` on a thread of its own and hands what came out to `then` on this one. False
    /// when the system has no thread left.
    pub fn ask<T: Send + 'static>(
        &self,
        name: &str,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(T) + 'static,
    ) -> bool {
        // The clicks of a test follow each other at once.
        if cfg!(test) {
            then(work());
            return true;
        }
        let on_done = self.ui_scope.create_sender(then);
        background::beside(name, move || on_done(work()))
    }

    /// Does `work` with the library on the worker and hands what came out to `then` on this
    /// thread.
    pub fn library<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut StudyDatabase) -> Result<T, String> + Send + 'static,
        then: impl FnOnce(Result<T, String>) + 'static,
    ) {
        let on_done = self.ui_scope.create_sender(then);
        background::with_library(move |library| {
            let library = library.ok_or_else(background::no_library);
            on_done(library.and_then(work));
        });
    }

    /// Does `work` on the worker and hands what came out to `then` on this thread.
    pub fn later<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(T) + 'static,
    ) {
        let on_done = self.ui_scope.create_sender(then);
        background::later(move || on_done(work()));
    }

    /// What the engine playing or searching on the board of `state` reports.
    pub fn telemetry(&self, state: AppState) -> &ArcRwSignal<TelemetrySnapshot> {
        &self.telemetry[state.board.screen as usize]
    }
}

pub fn refresh_ateed_cli(state: AppState) {
    match ateed_studio::discover_mujrim_cli_from_environment() {
        Some(path) => {
            state.ateed.cli_available.set(true);
            state.ateed.cli_path.set(path.display().to_string());
        }
        None => {
            state.ateed.cli_available.set(false);
            state.ateed.cli_path.set(String::new());
        }
    }
}

pub fn offer_ateed_index(state: AppState, handles: &AppHandles) {
    let data_path = state.ateed.data_path.get_untracked();
    if ateed_studio::is_legacy_datagen_path(&data_path) || data_path.is_empty() {
        state
            .ateed
            .data_path
            .set(ateed_studio::default_datagen_output_str());
    }
    for line in ateed_studio::migrate_legacy_datagen_files() {
        state.ateed.log.update(|lines| {
            lines.push(line);
            if lines.len() > 48 {
                let drop = lines.len() - 48;
                lines.drain(..drop);
            }
        });
    }
    handles.library(
        |library| {
            let games = ateed_studio::event_games(library)?;
            let folder = ateed_studio::writable_nnue_directory();
            Ok(ateed_studio::scan_event_games(&games, &folder))
        },
        move |prompt| state.ateed.index_prompt.set(prompt.ok().flatten()),
    );
}
