//! Runs the real window without a screen, so tests can click and type in it and read what it
//! shows. Settings, games and tournaments live in a temporary folder (see `app_core::storage`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use floem::ViewId;
use floem::headless::HeadlessHarness;
use floem::kurbo::{Point, Rect, Shape};
use floem::paint::PaintEntry;
use floem::peniko::Brush;
use floem::prelude::*;
use floem::ui_events::keyboard::{Code, Key, Modifiers, NamedKey};

use super::session::BoardSession;
use super::state::{AppHandles, AppState};
use mujrim_study::database::StudyDatabase;

use crate::app_core::feature::Feature;
use crate::app_core::installed::Installed;
use crate::app_core::palette::Rgba;
use crate::app_core::settings::{AppSettings, Screen};

/// The window size the app opens with.
pub const DEFAULT_SIZE: (f64, f64) = (1280.0, 850.0);

pub struct TestApp {
    pub window: HeadlessHarness,
    pub state: AppState,
    pub handles: AppHandles,
}

/// Text on screen that is too faint against what is painted behind it.
#[derive(Clone, Debug, PartialEq)]
pub struct FaintText {
    pub text: String,
    pub contrast: f64,
}

/// The library the app of this test reads, for games it should find there.
pub fn library() -> StudyDatabase {
    StudyDatabase::open(crate::app_core::logic::study_database_path()).expect("a library")
}

/// Nothing that was changed is lost when a window closes.
impl Drop for TestApp {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            super::actions::write_what_waits(self.state);
        }
    }
}

impl TestApp {
    pub fn open() -> Self {
        Self::open_with(DEFAULT_SIZE, |_, _| ())
    }

    /// Opens the window at `size`. `prepare` runs before the views
    /// are built, for saved data the app should find when it starts. Play is in front.
    pub fn open_with(
        size: (f64, f64),
        prepare: impl FnOnce(AppState, &AppHandles) + 'static,
    ) -> Self {
        super::register_bundled_fonts();
        let booted = Rc::new(RefCell::new(None));
        let slot = booted.clone();
        let window = HeadlessHarness::open_without_theme(
            move |window| {
                let (state, handles) = AppState::with_environment(None, Installed::find());
                state.settings.update(|settings| {
                    // The first page is in the way of every other test.
                    settings.welcomed = true;
                    settings.show(Feature::Develop, true);
                });
                prepare(state, &handles);
                *slot.borrow_mut() = Some((state, handles.clone()));
                super::mount(window, state, handles)
            },
            size,
        );
        let (state, handles) = booted.borrow_mut().take().expect("the window was built");
        let mut app = Self {
            window,
            state,
            handles,
        };
        app.settle();
        app.click("Play");
        app
    }

    /// Starts the game that is set up without asking whether its engine can play.
    pub fn start_unchecked(&mut self) {
        super::actions::new_game(self.state, &self.handles);
        self.settle();
    }

    /// The settings on disk, once what was changed has been written.
    pub fn saved_settings(&self) -> AppSettings {
        super::actions::write_what_waits(self.state);
        AppSettings::load()
    }

    pub fn board(&self, screen: Screen) -> BoardSession {
        self.state.on(screen).board
    }

    /// Where a square of the board in front is.
    pub fn square(&self, name: &str) -> Point {
        let board = self.board(self.state.screen.get_untracked());
        let geom = board.geom.get_untracked();
        let turned = board
            .game
            .with_untracked(|game| game.as_ref().is_some_and(|game| game.flipped));
        let canvas = self.largest_canvas();
        let mut name = name.bytes();
        let file = f64::from(name.next().expect("a file") - b'a');
        let rank = f64::from(name.next().expect("a rank") - b'1');
        let (file, rank) = if turned {
            (7.0 - file, 7.0 - rank)
        } else {
            (file, rank)
        };
        Point::new(
            canvas.x0 + geom.origin_x + (file + 0.5) * geom.square(),
            canvas.y0 + geom.origin_y + (7.5 - rank) * geom.square(),
        )
    }

    fn largest_canvas(&self) -> Rect {
        self.views()
            .into_iter()
            .filter(|view| view.debug_name().contains("Canvas"))
            .map(|view| self.window_rect(view))
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("a board")
    }

    /// The colour of a point, whatever is written or drawn over it.
    pub fn color_at(&mut self, at: Point) -> [u8; 4] {
        let record = self.window.paint_record();
        let behind = background_at(record.entries(), at);
        behind.map(|part| (part * 255.0).round() as u8)
    }

    /// The colour that a text is written in.
    pub fn ink_of(&mut self, text: &str) -> [u8; 4] {
        let views = self.labels(text);
        let record = self.window.paint_record();
        let ink = record.entries().iter().rev().find_map(|entry| match entry {
            PaintEntry::Glyphs {
                view: Some(view),
                brush: Brush::Solid(ink),
                ..
            } if views.contains(view) => Some(*ink),
            _ => None,
        });
        rgba(ink.expect("the text is painted")).map(|part| (part * 255.0).round() as u8)
    }

    /// The size of every board, those scrolled out of sight included.
    pub fn boards(&self) -> Vec<(f64, f64)> {
        self.views()
            .into_iter()
            .filter(|view| view.debug_name().contains("Canvas"))
            .filter_map(|view| self.window.size(view))
            .map(|size| (size.width, size.height))
            .filter(|(width, height)| *width > 60.0 && *height > 60.0)
            .collect()
    }

    /// Clicks both squares of a move, as in "e2e4", and the new piece, as in "e7e8n".
    pub fn play(&mut self, uci: &str) {
        for square in [&uci[..2], &uci[2..4]] {
            let at = self.square(square);
            self.click_at(at);
        }
        if let Some(piece) = uci[4..].chars().next() {
            // The pieces stand in a column that begins where the pawn arrives.
            let down = "qnrb".find(piece).expect("a piece to choose");
            let rank = if uci[3..].starts_with('8') {
                8 - down
            } else {
                1 + down
            };
            let at = self.square(&format!("{}{rank}", &uci[2..3]));
            self.click_at(at);
        }
    }

    /// Runs everything that is due, and lets half a second of animations pass.
    pub fn settle(&mut self) {
        // What a finished job shows can give the worker another one.
        for _ in 0..2 {
            crate::app_core::background::finish();
            self.window.settle().expect("the window settles");
        }
        while self.state.looks_for_engines.get_untracked() {
            std::thread::sleep(Duration::from_millis(1));
            self.window.settle().expect("the window settles");
        }
        self.window.settle().expect("the window settles");
        for _ in 0..5 {
            self.window.advance_clock(Duration::from_millis(100));
        }
        self.window.settle().expect("the window settles");
    }

    /// Every view on screen, front ones last.
    fn views(&self) -> Vec<ViewId> {
        fn walk(view: ViewId, found: &mut Vec<ViewId>) {
            if view.is_hidden() {
                return;
            }
            found.push(view);
            for child in view.children() {
                walk(child, found);
            }
        }
        let mut found = Vec::new();
        walk(self.window.root_id(), &mut found);
        found
    }

    fn label_text(view: ViewId) -> Option<String> {
        quoted_after(&view.debug_name(), "Label: ")
    }

    /// The labels and named buttons on screen that read exactly `text`, including those scrolled or
    /// clipped away.
    pub fn labels(&self, text: &str) -> Vec<ViewId> {
        let reads = |kind| {
            move |view: &ViewId| quoted_after(&view.debug_name(), kind).as_deref() == Some(text)
        };
        let (buttons, labels): (Vec<_>, Vec<_>) = self
            .views()
            .into_iter()
            .filter(|view| reads("Button: ")(view) || reads("Label: ")(view))
            .partition(reads("Button: "));
        // `find` takes the last one, and a button is what a click is meant for.
        labels.into_iter().chain(buttons).collect()
    }

    /// Every text on screen that has a visible part.
    pub fn texts(&self) -> Vec<String> {
        self.views()
            .into_iter()
            .filter(|view| is_visible(self.window_rect(*view)))
            .filter_map(Self::label_text)
            .filter(|text| !text.is_empty())
            .collect()
    }

    pub fn shows(&self, needle: &str) -> bool {
        self.texts().iter().any(|text| text.contains(needle))
    }

    /// Whether a button of this name can be pressed, words or not.
    pub fn offers(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// The visible part of a view, cut by the window and every clip around it.
    pub fn window_rect(&self, view: ViewId) -> Rect {
        let whole = self
            .window
            .size(self.window.root_id())
            .unwrap_or_default()
            .to_rect();
        view.visual_rect().intersect(whole)
    }

    /// Where `text` can be clicked. The front one wins when it appears more than once.
    pub fn find(&self, text: &str) -> Option<Point> {
        self.find_all(text).pop()
    }

    pub fn find_all(&self, text: &str) -> Vec<Point> {
        self.labels(text)
            .into_iter()
            .map(|view| self.window_rect(view))
            .filter(|rect| is_visible(*rect))
            .map(|rect| rect.center())
            .collect()
    }

    /// Clicks the text a person would read, and fails if they could not see it.
    #[track_caller]
    pub fn click(&mut self, text: &str) {
        let Some(at) = self.find(text) else {
            panic!("no visible {text:?}; on screen: {:#?}", self.texts());
        };
        self.click_at(at);
    }

    pub fn click_at(&mut self, at: Point) {
        self.window.click(at.x, at.y);
        self.settle();
    }

    /// Turns the wheel over `over` until `text` can be seen, as a person looking for it would.
    #[track_caller]
    pub fn scroll_to(&mut self, over: Point, text: &str) {
        for _ in 0..60 {
            if let Some(view) = self.labels(text).pop() {
                let seen = self.window_rect(view);
                if is_visible(seen) && seen.height() > view.visual_rect_no_clip().height() * 0.9 {
                    return;
                }
            }
            self.window.scroll_down(over.x, over.y, 80.0);
            self.settle();
        }
        let screen = self.state.screen.get_untracked();
        let places: Vec<_> = self
            .labels(text)
            .into_iter()
            .map(|view| self.window_rect(view))
            .collect();
        panic!(
            "{text:?} cannot be scrolled into view on {screen:?}: {places:?}; it shows {:?}",
            self.texts()
        );
    }

    pub fn press(&mut self, key: NamedKey, code: Code) {
        self.window
            .key_press(Key::Named(key), code, Modifiers::empty());
        self.settle();
    }

    /// Types into the field that has the keyboard.
    /// Every key is answered before the next, as in use.
    pub fn type_text(&mut self, text: &str) {
        for letter in text.chars() {
            self.window.type_text(letter.encode_utf8(&mut [0; 4]));
            self.settle();
        }
    }

    /// The text fields on screen, top to bottom.
    pub fn text_inputs(&self) -> Vec<Point> {
        let mut found: Vec<Point> = self
            .views()
            .into_iter()
            .filter(|view| view.debug_name().contains("TextInput"))
            .map(|view| self.window_rect(view))
            .filter(|rect| is_visible(*rect))
            .map(|rect| rect.center())
            .collect();
        found.sort_by(|a, b| a.y.total_cmp(&b.y));
        found
    }

    /// Text that runs past the edge of what holds it.
    pub fn cut_text(&self) -> Vec<String> {
        self.views()
            .into_iter()
            .filter(|view| {
                let seen = self.window_rect(*view);
                is_visible(seen) && seen.width() + 1.0 < view.visual_rect_no_clip().width()
            })
            .filter_map(Self::label_text)
            .collect()
    }

    /// Text painted with less than `minimum` contrast against the shapes behind it.
    pub fn faint_text(&mut self, minimum: f64) -> Vec<FaintText> {
        let record = self.window.paint_record();
        let mut faint = Vec::new();
        for (index, entry) in record.entries().iter().enumerate() {
            let PaintEntry::Glyphs {
                view: Some(view),
                brush: Brush::Solid(ink),
                font_size,
                glyphs,
                ..
            } = entry
            else {
                continue;
            };
            let Some(first) = glyphs.first() else {
                continue;
            };
            // A password is there but not drawn; its dots are.
            if ink.components[3] == 0.0 {
                continue;
            }
            let at = first.baseline - floem::kurbo::Vec2::new(0.0, f64::from(*font_size) * 0.3);
            if !self.window_rect(*view).contains(at) {
                continue;
            }
            let behind = background_at(&record.entries()[..index], at);
            let contrast = contrast(blend(rgba(*ink), behind), behind);
            if contrast < minimum {
                faint.push(FaintText {
                    text: view.debug_name(),
                    contrast,
                });
            }
        }
        faint
    }
}

fn quoted_after(name: &str, kind: &str) -> Option<String> {
    let quoted = name[name.find(kind)? + kind.len()..].strip_prefix('"')?;
    let mut text = String::new();
    let mut letters = quoted.chars();
    loop {
        match letters.next()? {
            '"' => return Some(text),
            '\\' => match letters.next()? {
                'n' => text.push('\n'),
                other => text.push(other),
            },
            letter => text.push(letter),
        }
    }
}

fn is_visible(rect: Rect) -> bool {
    rect.width() > 1.0 && rect.height() > 1.0
}

fn rgba(color: Color) -> [f64; 4] {
    color.components.map(f64::from)
}

fn blend(over: [f64; 4], under: [f64; 4]) -> [f64; 4] {
    let mix = |i: usize| over[i] * over[3] + under[i] * (1.0 - over[3]);
    [mix(0), mix(1), mix(2), 1.0]
}

fn background_at(entries: &[PaintEntry], at: Point) -> [f64; 4] {
    entries
        .iter()
        .fold([0.0, 0.0, 0.0, 1.0], |under, entry| match entry {
            PaintEntry::Fill {
                path,
                brush,
                blur_radius,
                ..
            } if *blur_radius == 0.0 && path.contains(at) => match brush {
                Brush::Solid(color) => blend(rgba(*color), under),
                // A sunk control is shaded at its upper edge only, above the text.
                Brush::Gradient(shade) => shade
                    .stops
                    .last()
                    .map_or(under, |end| blend(rgba(end.color.to_alpha_color()), under)),
                Brush::Image(_) => under,
            },
            _ => under,
        })
}

fn contrast(a: [f64; 4], b: [f64; 4]) -> f64 {
    let color = |c: [f64; 4]| Rgba::rgb(c[0] as f32, c[1] as f32, c[2] as f32);
    f64::from(color(a).contrast(color(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::play_clock::PlayTime;
    use crate::floem_ui::confirm::Confirm;
    use crate::floem_ui::{actions, events, lichess, servers};

    /// Lets this engine play Black.
    #[cfg(unix)]
    fn seat(app: &TestApp, engine: std::path::PathBuf) {
        use crate::app_core::engine::PlayerConfig;
        use crate::app_core::uci_process::ExternalEngineProtocol;
        let player = PlayerConfig::engine(engine.to_string_lossy(), ExternalEngineProtocol::Uci);
        app.state.next_player(false).set(player);
    }

    #[cfg(unix)]
    #[test]
    fn a_game_waits_until_its_engine_works() {
        use crate::app_core::storage::test_support::{KNIGHTS, engine};
        let mut app = TestApp::open();
        let broken = "read -r line; echo 'info string ERROR the network is missing'; exit 1";
        seat(&app, engine("unwell", broken));
        app.click("Start game");
        assert!(app.board(Screen::Play).game.with_untracked(Option::is_none));
        let problem = app.state.start_problem.get_untracked();
        assert!(problem.starts_with("unwell cannot play"), "{problem}");
        assert!(app.shows(&problem), "{:?}", app.texts());
        // Put right, it may play.
        engine("unwell", KNIGHTS);
        app.click("Start game");
        assert!(app.offers("Resign"), "{:?}", app.texts());
        assert!(app.state.start_problem.with_untracked(String::is_empty));
    }

    #[test]
    fn a_game_on_the_clock_ends_when_the_time_is_over() {
        use crate::app_core::play_clock::PlayTime;
        let mut app = TestApp::open();
        app.state
            .settings
            .update(|settings| settings.play_time = PlayTime::OneMinute);
        start_game(&mut app);
        assert!(app.shows("1:00"), "{:?}", app.texts());
        app.play("e2e4");
        app.play("e7e5");
        let clock = app.state.play_clock;
        assert!(clock.with_untracked(|clock| clock.is_some_and(|c| c.runs_since.is_some())));
        clock.update(|clock| {
            if let Some(clock) = clock {
                clock.runs_since = clock.runs_since.map(|since| since - 61_000);
            }
        });
        actions::watch_clock(app.state, &app.handles);
        app.settle();
        assert!(app.shows("0-1"), "{:?}", app.texts());
        assert!(
            app.state
                .on(Screen::Play)
                .board
                .status
                .with_untracked(|s| s.starts_with("White ran out of time."))
        );
    }

    #[test]
    fn start_game_opens_a_board() {
        let mut app = TestApp::open();
        app.start_unchecked();
        assert_eq!(app.state.screen.get_untracked(), Screen::Play);
        assert!(app.state.board.game.with_untracked(Option::is_some));
        assert!(app.offers("Resign"));
    }

    /// The person plays `side` and resigns with `to_move` to play.
    fn resign_as(side: types::Color, to_move: types::Color) -> String {
        use crate::app_core::engine::PlayerConfig;
        let mut app = TestApp::open();
        app.start_unchecked();
        let engine = PlayerConfig::BuiltIn { depth: 1 };
        let (white, black) = match side {
            types::Color::White => (PlayerConfig::Human, engine),
            types::Color::Black => (engine, PlayerConfig::Human),
        };
        app.state.board.white_player.set(white);
        app.state.board.black_player.set(black);
        let mut moves = vec!["e2e4".to_owned()];
        if to_move == types::Color::White {
            moves.push("e7e5".to_owned());
        }
        let game =
            crate::app_core::logic::replay_study_game(mujrim_study::opening::START_FEN, &moves);
        app.state.board.game.set(Some(game.expect("legal moves")));
        app.state.board.move_log.set(moves);
        let searching_for = app.state.game_generation.get_untracked();
        app.click("Resign");
        app.click("Resign now");
        assert_ne!(
            app.state.game_generation.get_untracked(),
            searching_for,
            "a search that ends later must not play on"
        );
        assert!(
            !crate::app_core::game_resume::ActiveGameCheckpoint::load()
                .is_some_and(|saved| saved.is_resumable())
        );
        app.click("Review");
        app.texts()
            .into_iter()
            .find(|text| text.contains("Casual game"))
            .expect("the game is in the library")
    }

    #[test]
    fn resigning_loses_whoever_is_to_move() {
        use types::Color::{Black, White};
        for (side, result) in [(White, "0-1"), (Black, "1-0")] {
            for to_move in [White, Black] {
                // Saved data belongs to a thread, so each game gets a library of its own.
                let row = std::thread::spawn(move || resign_as(side, to_move));
                let row = row.join().expect("the game is saved");
                assert!(row.starts_with(result), "{side:?} resigned: {row}");
            }
        }
    }

    fn with_games(_: AppState, _: &AppHandles) {
        library()
            .import_pgn_text(
                "[White \"Ada\"]\n[Black \"Bo\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 1-0\n",
            )
            .expect("import");
    }

    #[test]
    fn the_library_lists_and_opens_a_saved_game() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, with_games);
        app.click("Review");
        app.click("Ada – Bo");
        assert_eq!(
            app.board(Screen::Review).move_log.with_untracked(Vec::len),
            4
        );
        app.press(NamedKey::ArrowLeft, Code::ArrowLeft);
        assert_eq!(
            app.board(Screen::Review).review_ply.get_untracked(),
            Some(3)
        );
    }

    #[test]
    fn typing_reaches_the_focused_field() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, with_games);
        app.click("Review");
        let field = app.text_inputs()[0];
        app.click_at(field);
        app.window.type_text("Ada");
        app.settle();
        assert_eq!(app.state.study_query.get_untracked(), "Ada");
    }

    #[test]
    fn the_library_is_searched_while_one_types() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, with_games);
        app.click("Review");
        app.click_at(app.text_inputs()[0]);
        let found = |app: &TestApp| app.state.study_results.with_untracked(|games| games.len());
        assert_eq!(found(&app), 1);
        app.type_text("Nobody");
        app.settle();
        assert_eq!(found(&app), 0);
        for _ in 0.."Nobody".len() {
            app.press(NamedKey::Backspace, Code::Backspace);
        }
        app.settle();
        assert_eq!(found(&app), 1);
    }

    #[test]
    fn faint_text_sees_only_what_is_hard_to_read() {
        let mut app = TestApp::open();
        let faint = app.faint_text(21.1);
        assert!(faint.iter().any(|found| found.text.contains("New game")));
        assert!(app.faint_text(1.0).is_empty());
    }

    /// Inside a server, with somebody to play and somebody who asks.
    fn on_a_server(app: &TestApp) {
        use crate::app_core::servers::tests::seek;
        let here = app.state.servers;
        here.stage
            .set(servers::Stage::Inside("GuestABCD".to_owned()));
        here.seeks.set(vec![seek(1, "blitz"), seek(2, "suicide")]);
        here.offers.set(vec![mujrim_ics::Offer {
            number: 1,
            name: "Bob".to_owned(),
            about: mujrim_ics::About::Game,
            terms: "rated blitz 5 0".to_owned(),
        }]);
        here.log.set(vec![(0, "Welcome".to_owned())]);
    }

    fn on_lichess() -> Vec<mujrim_lichess::Account> {
        use crate::app_core::lichess::{Role, tests::account};
        vec![account("Ada", Role::Person), account("RoboAda", Role::Bot)]
    }

    const SIDEBAR: Point = Point::new(1090.0, 300.0);

    #[test]
    fn every_side_panel_scrolls_to_its_last_control() {
        for (size, over) in [
            (DEFAULT_SIZE, SIDEBAR),
            ((900.0, 600.0), Point::new(760.0, 300.0)),
            ((360.0, 700.0), Point::new(180.0, 570.0)),
        ] {
            for (screen, last) in [
                (Screen::Play, "Binpack"),
                (Screen::Review, "Ada – Bo"),
                (Screen::Analysis, "Save with my games"),
                (Screen::Learn, "Start"),
                (Screen::Repertoire, "Answering 1.e4 with 1...e5"),
                (Screen::Tournaments, "Binpack"),
                (Screen::Lichess, "Find a game"),
                (Screen::Servers, "Best long game"),
            ] {
                let mut app = TestApp::open_with(size, with_games);
                app.click("Learn");
                app.state.play_setup.set(false);
                app.state.event_setup.set(false);
                app.state.dock_open.set(size == DEFAULT_SIZE);
                app.state.lichess.accounts.set(on_lichess());
                on_a_server(&app);
                app.state.screen.set(screen);
                app.settle();
                app.scroll_to(over, last);
            }
        }
    }

    #[test]
    fn text_can_be_read_on_every_screen() {
        use crate::app_core::palette::{BoardTheme, READABLE};
        use crate::app_core::settings::{Appearance, OptionsTab, RepertoireTab, StudyTab};
        let mut app = TestApp::open_with(DEFAULT_SIZE, with_games);
        app.click("Learn");
        app.state.study_title.set("Typed".to_owned());
        let mut faint = Vec::new();
        let mut look = |app: &mut TestApp, place: String| {
            app.settle();
            for text in app.faint_text(f64::from(READABLE)) {
                // What is printed on a board has the colours of its squares.
                if text.text.contains("Canvas") {
                    continue;
                }
                faint.push(format!("{place}: {} {:.2}", text.text, text.contrast));
            }
        };
        // Every theme's colors are checked in `palette`; this finds text that uses others.
        for (theme, appearance) in [
            (BoardTheme::Classic, Appearance::Dark),
            (BoardTheme::Sakura, Appearance::Dark),
            (BoardTheme::Classic, Appearance::Light),
            (BoardTheme::Ivory, Appearance::Light),
        ] {
            app.state.settings.update(|settings| {
                settings.board_theme = theme;
                settings.appearance = appearance;
            });
            for screen in [
                Screen::Play,
                Screen::Analysis,
                Screen::Review,
                Screen::Tournaments,
                Screen::Ateed,
            ] {
                app.state.screen.set(screen);
                look(&mut app, format!("{theme} {appearance} {screen:?}"));
            }
            app.state.screen.set(Screen::Lichess);
            app.state.lichess.accounts.set(on_lichess());
            for tab in lichess::Tab::ALL {
                app.state.lichess.tab.set(tab);
                look(&mut app, format!("{theme} {appearance} Lichess {tab}"));
            }
            app.state.screen.set(Screen::Servers);
            on_a_server(&app);
            for tab in servers::Tab::ALL {
                app.state.servers.tab.set(tab);
                look(&mut app, format!("{theme} {appearance} Servers {tab}"));
            }
            app.state.screen.set(Screen::Play);
            app.state.play_setup.set(false);
            look(&mut app, format!("{theme} {appearance} game"));
            app.state.play_setup.set(true);
            look(&mut app, format!("{theme} {appearance} studio"));
            app.state.screen.set(Screen::Learn);
            for tab in StudyTab::ALL {
                app.state
                    .settings
                    .update(|settings| settings.study_tab = tab);
                look(&mut app, format!("{theme} {appearance} {tab:?}"));
            }
            app.state.screen.set(Screen::Repertoire);
            for tab in RepertoireTab::ALL {
                app.state
                    .settings
                    .update(|settings| settings.repertoire_tab = tab);
                look(&mut app, format!("{theme} {appearance} {tab:?}"));
            }
            app.state.show_options.set(true);
            for tab in OptionsTab::ALL {
                app.state.options_tab.set(tab);
                look(&mut app, format!("{theme} {appearance} options {tab:?}"));
            }
            app.state.show_options.set(false);
            app.state.confirm.set(Some(Confirm::StopEvent));
            look(&mut app, format!("{theme} {appearance} question"));
            app.state.confirm.set(None);
        }
        assert!(faint.is_empty(), "{faint:#?}");
    }

    #[test]
    fn the_opening_is_named_over_the_moves() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, with_games);
        start_game(&mut app);
        assert!(!app.shows("Starting position"));
        app.play("e2e4");
        app.play("c7c5");
        assert!(app.shows("Sicilian Defense") && app.shows("B20"));
        app.press(NamedKey::ArrowUp, Code::ArrowUp);
        assert!(app.shows("Starting position"), "{:?}", app.texts());
        app.click("Analysis");
        for played in ["e2e4", "e7e5", "g1f3"] {
            app.play(played);
        }
        assert!(app.shows("King's Knight Opening"), "{:?}", app.texts());
    }

    #[test]
    fn the_app_turns_light_and_dark_while_it_runs() {
        use crate::app_core::settings::Appearance;
        let mut app = TestApp::open();
        app.click("Home");
        let about = "Play, learn, look closer, or make the engine stronger.";
        let ink = |app: &mut TestApp| app.ink_of(about);
        let dark = ink(&mut app);
        app.click("Light mode");
        let light = ink(&mut app);
        assert!(light[0] < 110 && dark[0] > 150, "{light:?} {dark:?}");
        assert!(app.saved_settings().appearance == Appearance::Light);
        app.click("Dark mode");
        assert_eq!(ink(&mut app), dark);

        // The bars beside a long page are part of the toolkit and turn as well.
        app.click("Tournaments");
        app.click("New event");
        let bar = |app: &mut TestApp, edge: Rgba| {
            let edge = edge.to_u8();
            app.window.paint_record().entries().iter().any(|entry| {
                matches!(entry, PaintEntry::Fill { brush: Brush::Solid(color), .. }
                    if rgba(*color).map(|part| (part * 255.0).round() as u8) == edge)
            })
        };
        let edge = |app: &TestApp| app.state.theme().gui_palette().edge();
        let in_dark = edge(&app);
        assert!(bar(&mut app, in_dark));
        app.click("Light mode");
        let in_light = edge(&app);
        assert!(bar(&mut app, in_light) && !bar(&mut app, in_dark));
        // Nor does it matter which page is in front at that moment.
        app.click("Home");
        app.click("Dark mode");
        app.click("Tournaments");
        assert!(bar(&mut app, in_dark) && !bar(&mut app, in_light));
        app.click("Home");
        app.click("Light mode");
        app.click("Options");
        assert!(bar(&mut app, in_light) && !bar(&mut app, in_dark));
        app.click("Close");
        app.click("Dark mode");
        app.click("Home");

        // The desktop counts only for those who want that.
        app.state.system_light.set(true);
        app.settle();
        assert_eq!(ink(&mut app), dark);
        app.click("Options");
        app.click("System");
        app.click("Close");
        assert_eq!(ink(&mut app), light);
        app.state.system_light.set(false);
        app.settle();
        assert_eq!(ink(&mut app), dark);
    }

    #[test]
    fn the_board_takes_the_colours_and_the_size_it_is_given() {
        use crate::app_core::board_look::{BoardLook, Shade, SquareColors};
        use crate::app_core::settings::OptionsTab;
        let mut app = TestApp::open();
        app.state.show_options.set(true);
        app.state.options_tab.set(OptionsTab::Board);
        app.settle();
        let look = |app: &TestApp| app.state.settings.with_untracked(|settings| settings.board);
        let page = Point::new(700.0, 500.0);
        app.scroll_to(page, "Coral");
        app.click("Coral");
        assert_eq!(look(&app).colors, SquareColors::Coral);
        app.scroll_to(page, "Your own");
        app.click("Your own");
        let own = look(&app);
        assert_eq!(own.colors, SquareColors::Own);
        // They begin as they were, and the fields say so.
        assert_eq!(own.own_light, Shade([248, 224, 212]));
        app.click("Back to the usual look");
        assert_eq!(look(&app), BoardLook::default());
        app.state.show_options.set(false);

        app.state.play_setup.set(false);
        app.state.screen.set(Screen::Analysis);
        app.settle();
        let whole = app.state.board.geom.get_untracked().side;
        actions::update_settings(app.state, |settings| {
            settings.board.board_percent = 70;
            settings.board.pieces = crate::app_core::board_look::PiecesShown::Hidden;
        });
        app.settle();
        let _ = app.faint_text(1.0);
        let less = app
            .state
            .on(Screen::Analysis)
            .board
            .geom
            .get_untracked()
            .side;
        assert!(less <= whole * 0.72 || less < 560.0, "{less} of {whole}");
    }

    #[test]
    fn no_text_runs_off_its_panel() {
        use crate::app_core::openings::Shown;
        use crate::app_core::settings::{OptionsTab, RepertoireTab, StudyTab};
        for size in [
            DEFAULT_SIZE,
            (900.0, 600.0),
            (480.0, 520.0),
            (360.0, 700.0),
            (2440.0, 1340.0),
        ] {
            let mut app = TestApp::open_with(size, with_games);
            app.state.show_options.set(true);
            for tab in OptionsTab::ALL {
                app.state.options_tab.set(tab);
                app.settle();
                assert_eq!(app.cut_text(), [""; 0], "options, {tab:?} at {size:?}");
            }
            app.state.show_options.set(false);
            app.state.upkeep.welcome.set(true);
            app.settle();
            assert_eq!(app.cut_text(), [""; 0], "the first page at {size:?}");
            app.state.upkeep.welcome.set(false);
            app.click("Learn");
            for screen in [
                Screen::Home,
                Screen::Ateed,
                Screen::Play,
                Screen::Analysis,
                Screen::Review,
                Screen::Tournaments,
            ] {
                app.state.screen.set(screen);
                app.settle();
                assert_eq!(app.cut_text(), [""; 0], "{screen:?} at {size:?}");
            }
            app.state.play_setup.set(false);
            app.state.screen.set(Screen::Play);
            app.settle();
            assert_eq!(app.cut_text(), [""; 0], "a game at {size:?}");
            app.state.screen.set(Screen::Lichess);
            for known in [Vec::new(), on_lichess()] {
                app.state.lichess.accounts.set(known);
                for tab in lichess::Tab::ALL {
                    app.state.lichess.tab.set(tab);
                    app.settle();
                    assert_eq!(app.cut_text(), [""; 0], "Lichess, {tab} at {size:?}");
                }
            }
            app.state.screen.set(Screen::Servers);
            app.settle();
            assert_eq!(app.cut_text(), [""; 0], "outside a server at {size:?}");
            on_a_server(&app);
            for tab in servers::Tab::ALL {
                app.state.servers.tab.set(tab);
                app.settle();
                assert_eq!(app.cut_text(), [""; 0], "Servers, {tab} at {size:?}");
            }
            app.state.screen.set(Screen::Learn);
            for tab in StudyTab::ALL {
                app.state
                    .settings
                    .update(|settings| settings.study_tab = tab);
                app.settle();
                assert_eq!(app.cut_text(), [""; 0], "{tab:?} at {size:?}");
            }
            app.state.screen.set(Screen::Bots);
            app.settle();
            assert_eq!(app.cut_text(), [""; 0], "bots at {size:?}");
            app.state.screen.set(Screen::Repertoire);
            for tab in RepertoireTab::ALL {
                app.state
                    .settings
                    .update(|settings| settings.repertoire_tab = tab);
                for shown in Shown::ALL {
                    app.state.openings.shown.set(shown);
                    app.settle();
                    assert_eq!(app.cut_text(), [""; 0], "{tab:?}, {shown} at {size:?}");
                }
            }
        }
    }

    #[test]
    fn the_welcome_card_stands_in_the_middle() {
        let mut app = TestApp::open();
        app.click("Review");
        let title = app.find("No game chosen").expect("a welcome card");
        let sidebar = app.state.settings.get_untracked().sidebar_width_px;
        let nav = crate::app_core::layout::NAV_RAIL_PX;
        let middle = nav + (DEFAULT_SIZE.0 - nav - sidebar) / 2.0;
        assert!((title.x - middle).abs() < 16.0, "{} {middle}", title.x);
    }

    #[test]
    fn two_clicks_play_a_move() {
        let mut app = TestApp::open();
        app.click("Learn");
        let moves = |app: &TestApp| app.board(Screen::Learn).move_log.get_untracked();
        app.play("e2e4");
        assert_eq!(moves(&app), ["e2e4"]);
        // Another piece of the same side is chosen instead, and an empty square chooses nothing.
        for square in ["e7", "d7", "d5", "h5"] {
            let at = app.square(square);
            app.click_at(at);
        }
        assert_eq!(moves(&app), ["e2e4", "d7d5"]);
        // Dragging still works.
        let (from, to) = (app.square("e4"), app.square("d5"));
        app.window.pointer_down(from.x, from.y);
        app.window.pointer_move(to.x, to.y);
        app.window.pointer_up(to.x, to.y);
        app.settle();
        assert_eq!(moves(&app), ["e2e4", "d7d5", "e4d5"]);
    }

    #[test]
    fn new_studies_and_chapters_never_replace_others() {
        use crate::app_core::settings::StudyTab;
        let mut app = TestApp::open();
        app.click("Learn");
        app.state
            .settings
            .update(|settings| settings.study_tab = StudyTab::Studies);
        app.settle();
        app.click("Create study");
        app.scroll_to(SIDEBAR, "Add chapter");
        app.click("Add chapter");
        app.scroll_to(SIDEBAR, "Create study");
        app.click("Create study");
        let studies = app.state.studies.get_untracked();
        let mut chapters = studies
            .iter()
            .map(|study| (study.title.as_str(), study.chapters.len()))
            .collect::<Vec<_>>();
        chapters.sort_unstable();
        assert_eq!(chapters, [("New study", 2), ("New study 2", 1)]);
    }

    #[test]
    fn escape_closes_a_dialog_and_gives_the_keyboard_back() {
        let mut app = TestApp::open();
        app.click("Options");
        assert!(app.state.show_options.get_untracked());
        for _ in 0..40 {
            app.press(NamedKey::Tab, Code::Tab);
        }
        app.press(NamedKey::Escape, Code::Escape);
        assert!(!app.state.show_options.get_untracked());

        app.start_unchecked();
        app.click("Resign");
        assert!(app.shows("Resign the game?"));
        app.press(NamedKey::Escape, Code::Escape);
        assert!(!app.shows("Resign the game?"));
        app.play("e2e4");
        assert_eq!(app.board(Screen::Play).move_log.with_untracked(Vec::len), 1);
    }

    #[test]
    fn nothing_covers_the_status_line() {
        let mut app = TestApp::open();
        app.click("Learn");
        app.board(Screen::Learn)
            .status
            .set("All is well.".to_owned());
        app.settle();
        let status = app.labels("All is well.");
        let status = app.window_rect(*status.first().expect("a status line"));
        for view in app.views() {
            if view.debug_name().contains("Canvas") {
                let canvas = app.window_rect(view);
                assert!(
                    canvas.intersect(status).area() <= 0.0,
                    "{} covers it",
                    view.debug_name()
                );
            }
        }
    }

    #[test]
    fn closing_the_window_ends_quietly() {
        let mut app = TestApp::open();
        app.click_at(Point::new(DEFAULT_SIZE.0 - 22.0, 21.0));
        assert!(app.window.is_window_closed());
        // Clocks and engine readers may still have a turn before the process ends.
        app.window.advance_clock(Duration::from_secs(2));
    }

    #[test]
    fn puzzles_and_openings_are_found_by_search_and_kind() {
        let mut app = TestApp::open();
        app.click("Learn");
        app.click("Start");
        assert!(
            app.board(Screen::Learn)
                .active_puzzle
                .with_untracked(Option::is_some)
        );
        app.click("All puzzles");
        app.state
            .practice
            .kind
            .set(super::super::practice::Kind::Lines);
        app.settle();
        let page = app.find("New puzzles").expect("the page of puzzles");
        app.scroll_to(
            page,
            "Open a line in Repertoire and press “Practise this line”.",
        );

        app.click("Repertoire");
        app.click("All");
        let search = app.text_inputs()[0];
        app.click_at(search);
        app.window.type_text("accepted king");
        app.settle();
        app.click("King's Gambit Accepted");
        assert!(app.shows("Practise this line"));
    }

    #[test]
    fn what_is_opened_begins_at_its_top() {
        let mut app = TestApp::open();
        app.click("Learn");
        app.click("Endings");
        let list = app.find("Mate with one rook").expect("the list");
        app.scroll_to(list, "Knight against rook");
        assert!(app.find("Simple mates").is_none());
        app.click("Studies");
        assert!(app.find("Create study").is_some());
    }

    #[test]
    fn a_study_is_deleted_only_after_a_yes() {
        let mut app = TestApp::open();
        app.click("Learn");
        app.click("Studies");
        app.click("Create study");
        app.click("Delete…");
        assert!(app.shows("Delete “New study”?"));
        app.click("Keep it");
        assert_eq!(app.state.studies.with_untracked(Vec::len), 1);
        app.click("Delete…");
        app.click("Delete");
        assert_eq!(app.state.studies.with_untracked(Vec::len), 0);
    }

    #[test]
    fn pressing_a_move_shows_its_position() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, with_games);
        app.click("Review");
        app.click("Ada – Bo");
        app.scroll_to(SIDEBAR, "Nf3");
        app.click("e5");
        assert_eq!(
            app.board(Screen::Review).review_ply.get_untracked(),
            Some(2)
        );
        app.scroll_to(SIDEBAR, "First position");
        app.click("First position");
        assert_eq!(
            app.board(Screen::Review).review_ply.get_untracked(),
            Some(0)
        );
    }

    #[test]
    fn dragging_the_edge_widens_the_side_panel() {
        let mut app = TestApp::open();
        app.click("Analysis");
        let width = |app: &TestApp| app.state.settings.get_untracked().sidebar_width_px;
        let before = width(&app);
        let edge = DEFAULT_SIZE.0 - before - 4.0;
        app.window.pointer_down(edge, 300.0);
        app.window.pointer_move(edge - 60.0, 300.0);
        app.window.pointer_up(edge - 60.0, 300.0);
        app.settle();
        assert_eq!(width(&app), before + 60.0);
    }

    #[test]
    fn options_are_chosen_from_their_lists() {
        use crate::app_core::palette::BoardTheme;
        let mut app = TestApp::open();
        app.click("Options");
        app.click("Ocean");
        let theme = app.state.settings.get_untracked().board_theme;
        assert_eq!(theme, BoardTheme::Ocean);
        app.click("Playing");
        app.click("Always promote to a queen");
        assert!(app.state.settings.get_untracked().always_queen);
        app.click("Engine");
        app.click("Mujrim v60");
        assert!(app.find_all("Mujrim v60").len() > 1, "the list opens");
    }

    #[test]
    fn a_list_of_choices_lies_in_the_window_wherever_its_field_is() {
        for (size, over) in [
            (DEFAULT_SIZE, SIDEBAR),
            ((900.0, 600.0), Point::new(760.0, 300.0)),
            ((360.0, 640.0), Point::new(180.0, 480.0)),
        ] {
            let mut app = TestApp::open_with(size, |_, _| ());
            app.click("Play");
            let chosen = app.state.settings.get_untracked().play_time;
            app.scroll_to(over, "Time for each player");
            app.click(&chosen.to_string());
            let window = Rect::new(0.0, 0.0, size.0, size.1);
            let seen = |app: &TestApp| {
                let times = PlayTime::ALL.into_iter().map(|time| time.to_string());
                let rows = times.filter_map(|time| app.labels(&time).pop());
                let rects = rows.map(|row| row.visual_rect());
                rects.filter(|rect| is_visible(*rect)).collect::<Vec<_>>()
            };
            let rows = seen(&app);
            assert!(rows.len() > 3, "{} rows at {size:?}", rows.len());
            for row in &rows {
                assert!(window.contains_rect(*row), "{row:?} at {size:?}");
            }
            app.press(NamedKey::End, Code::End);
            app.press(NamedKey::Enter, Code::Enter);
            let last = PlayTime::ALL.last().copied();
            assert_eq!(
                Some(app.state.settings.get_untracked().play_time),
                last,
                "the keys choose at {size:?}"
            );
        }
    }

    #[test]
    fn the_tournament_setup_changes_the_event() {
        let mut app = TestApp::open();
        // With nothing to resume, the screen opens with the setup.
        app.click("Tournaments");
        assert!(app.shows("New event"));
        assert!(!app.shows("Swiss rounds"));
        app.click("Round robin");
        app.click("Swiss");
        assert!(app.shows("Swiss rounds"));
        let rounds = app.state.tournament_setup.get_untracked().swiss_rounds;
        let more = app.find_all("+")[0];
        app.click_at(more);
        assert_eq!(
            app.state.tournament_setup.get_untracked().swiss_rounds,
            rounds + 1
        );
        assert!(app.shows("Start event"), "the next step is always in sight");
        assert!(app.shows("Choose at least two engines."));
        let name = app.text_inputs()[0];
        app.click_at(name);
        app.window.type_text("x");
        assert!(app.state.tournament_event.get_untracked().contains('x'));
    }

    const NAVIGATION: [&str; 11] = [
        "Home",
        "Play",
        "Analysis",
        "Review",
        "Learn",
        "Repertoire",
        "Opponents",
        "Tools",
        "Tournaments",
        "Bots",
        "Develop",
    ];

    /// Starts a game between two people, so no engine has to be installed.
    fn start_game(app: &mut TestApp) {
        use crate::app_core::engine::PlayerConfig;
        app.state.next_player(false).set(PlayerConfig::Human);
        app.click("Start game");
    }

    /// Begins a game of a variant between two people.
    fn start_variant(app: &mut TestApp, name: &str) {
        let kind = crate::app_core::game_kind::GameKind::named(name).expect("a game");
        app.state.game_kind.set(kind);
        start_game(app);
        let board = app.board(Screen::Play);
        board.game.with_untracked(|game| {
            let game = game.as_ref().expect("a game");
            assert_eq!(game.board.variant().label(), name);
        });
    }

    #[test]
    fn a_captured_piece_is_dropped_out_of_the_hand() {
        let mut app = TestApp::open();
        start_variant(&mut app, "Crazyhouse");
        for uci in ["e2e4", "d7d5", "e4d5", "d8d5"] {
            app.play(uci);
        }
        let board = app.board(Screen::Play);
        let dropping = move || {
            board
                .game
                .with_untracked(|game| game.as_ref().and_then(|game| game.dropping))
        };
        // Black's hand is above the board and White's below. Each has the pawn it took.
        let hands = app.find_all("Drop a pawn");
        assert_eq!(hands.len(), 2);
        let (black, white) = if hands[0].y < hands[1].y {
            (0, 1)
        } else {
            (1, 0)
        };
        app.click_at(hands[black]);
        assert_eq!(dropping(), None, "it is White's move");
        app.click_at(hands[white]);
        assert_eq!(dropping(), Some(types::Piece::Pawn));
        let e4 = app.square("e4");
        app.click_at(e4);
        assert_eq!(
            board.move_log.with_untracked(|log| log.last().cloned()),
            Some("P@e4".to_owned())
        );
        assert!(app.shows("@e4"), "{:?}", app.texts());
    }

    #[test]
    fn a_variant_ends_by_its_own_rules_and_says_which() {
        let mut app = TestApp::open();
        start_variant(&mut app, "Three-check");
        for uci in ["e2e4", "e7e5", "f1c4", "a7a6", "c4f7", "e8f7"] {
            app.play(uci);
        }
        assert!(
            app.shows("White has given 1 check of 3"),
            "{:?}",
            app.texts()
        );
        for uci in ["d1h5", "f7f6", "h5f5"] {
            app.play(uci);
        }
        let over = app
            .board(Screen::Play)
            .game
            .with_untracked(|game| game.as_ref().is_some_and(|game| game.game_over));
        assert!(over, "{:?}", app.texts());
        let status = app.board(Screen::Play).status.get_untracked();
        assert!(
            status.starts_with("White wins by the third check"),
            "{status}"
        );
    }

    #[test]
    fn a_game_of_chess960_begins_where_it_is_told_to() {
        let mut app = TestApp::open();
        app.state.chess960_number.set("960".to_owned());
        let chess960 = crate::app_core::game_kind::GameKind::Chess960;
        app.state.game_kind.set(chess960);
        start_game(&mut app);
        assert!(app.board(Screen::Play).game.with_untracked(Option::is_none));
        assert!(app.shows("The positions of Chess960 have the numbers 0 to 959."));
        app.state.chess960_number.set("0".to_owned());
        app.click("Start game");
        let start = app.board(Screen::Play).initial_fen.get_untracked();
        assert!(start.starts_with("bbqnnrkr/pppppppp/"), "{start}");
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_without_the_variant_is_named_before_the_game() {
        use crate::app_core::storage::test_support::{KNIGHTS, engine};
        let mut app = TestApp::open();
        seat(&app, engine("plain", KNIGHTS));
        let atomic = crate::app_core::game_kind::GameKind::named("Atomic").expect("a game");
        app.state.game_kind.set(atomic);
        app.click("Start game");
        assert!(app.board(Screen::Play).game.with_untracked(Option::is_none));
        let problem = app.state.start_problem.get_untracked();
        assert!(problem.contains("it does not play atomic"), "{problem}");
    }

    fn event_with(moves: &[&str]) -> crate::app_core::tournament_live::LiveTournamentSnapshot {
        use crate::app_core::tournament_live::{LiveGameBoard, LiveTournamentSnapshot};
        LiveTournamentSnapshot {
            running: true,
            total_matches: 3,
            games_per_encounter: 1,
            engine_names: ["Ada", "Bo", "Cy"].map(str::to_owned).to_vec(),
            live_games: vec![LiveGameBoard {
                game_key: "first".to_owned(),
                white: "Ada".to_owned(),
                black: "Bo".to_owned(),
                initial_fen: mujrim_study::opening::START_FEN.to_owned(),
                moves: moves.iter().map(|uci| (*uci).to_owned()).collect(),
                ..LiveGameBoard::default()
            }],
            ..LiveTournamentSnapshot::default()
        }
    }

    fn show_event(app: &mut TestApp, moves: &[&str]) {
        let event = event_with(moves);
        app.state.tournament_snapshot.set(event.clone());
        events::sync_board(app.state.on(Screen::Tournaments), &app.handles, &event);
        app.settle();
    }

    /// White is a person; Black is an engine whose moves the test makes.
    fn play_an_engine(app: &mut TestApp) {
        use crate::app_core::engine::PlayerConfig;
        start_game(app);
        // An engine that already thinks is not started again.
        app.state.searching.set(true);
        app.state
            .board
            .black_player
            .set(PlayerConfig::BuiltIn { depth: 1 });
    }

    fn answer(app: &mut TestApp, uci: &str) {
        let reply = types::Move::from_uci(uci).expect("a move");
        actions::apply_engine_move(app.state, &app.handles, reply, None);
        app.state.searching.set(true);
        app.settle();
    }

    fn premoves(app: &TestApp) -> usize {
        app.board(Screen::Play)
            .game
            .with_untracked(|game| game.as_ref().map_or(0, |game| game.premove_queue.len()))
    }

    #[test]
    fn premoves_wait_in_line_and_are_played_one_after_each_answer() {
        let mut app = TestApp::open();
        play_an_engine(&mut app);
        let moves = |app: &TestApp| app.board(Screen::Play).move_log.get_untracked();
        app.play("e2e4");
        // The same knight twice, then a bishop.
        app.play("g1f3");
        app.play("f3g5");
        app.play("f1c4");
        assert_eq!(premoves(&app), 3);
        assert!(app.shows("3 premoves are waiting"));
        assert_eq!(moves(&app), ["e2e4"]);
        answer(&mut app, "e7e5");
        assert_eq!(moves(&app), ["e2e4", "e7e5", "g1f3"]);
        assert_eq!(premoves(&app), 2);
        answer(&mut app, "b8c6");
        answer(&mut app, "g8f6");
        assert_eq!(premoves(&app), 0);
        assert_eq!(moves(&app).last().map(String::as_str), Some("f1c4"));
    }

    #[test]
    fn a_premove_that_became_impossible_ends_the_line() {
        let mut app = TestApp::open();
        play_an_engine(&mut app);
        app.play("e2e4");
        app.play("e4e5");
        app.play("e5e6");
        answer(&mut app, "e7e5");
        assert_eq!(premoves(&app), 0);
        assert!(app.shows("no longer possible"));
        assert_eq!(app.board(Screen::Play).move_log.with_untracked(Vec::len), 2);
    }

    #[test]
    fn a_right_click_or_escape_takes_premoves_back() {
        let mut app = TestApp::open();
        play_an_engine(&mut app);
        app.play("e2e4");
        app.play("g1f3");
        app.play("f1c4");
        assert_eq!(premoves(&app), 2);
        let at = app.square("h5");
        app.window.secondary_click(at.x, at.y);
        app.settle();
        assert_eq!(premoves(&app), 0);
        app.play("g1f3");
        assert_eq!(premoves(&app), 1);
        app.press(NamedKey::Escape, Code::Escape);
        assert_eq!(premoves(&app), 0);
        answer(&mut app, "e7e5");
        assert_eq!(app.board(Screen::Play).move_log.with_untracked(Vec::len), 2);
    }

    #[test]
    fn a_piece_can_be_dragged_and_dropped() {
        let mut app = TestApp::open();
        start_game(&mut app);
        let (from, to) = (app.square("e2"), app.square("e4"));
        app.window.pointer_down(from.x, from.y);
        app.window.pointer_move(from.x, from.y - 30.0);
        app.window.pointer_move(to.x, to.y);
        app.window.pointer_up(to.x, to.y);
        app.settle();
        assert_eq!(app.board(Screen::Play).move_log.get_untracked(), ["e2e4"]);
    }

    #[test]
    fn a_pawn_at_the_end_asks_what_it_becomes() {
        let mut app = TestApp::open();
        start_game(&mut app);
        for uci in [
            "h2h4", "g7g5", "h4g5", "h7h6", "g5h6", "g8f6", "h6h7", "f6g8",
        ] {
            app.play(uci);
        }
        let moves = |app: &TestApp| app.board(Screen::Play).move_log.with_untracked(Vec::len);
        app.play("h7g8");
        assert_eq!(moves(&app), 8);
        // The knight is the second choice, under the queen.
        let knight = app.square("g7");
        app.click_at(knight);
        let last = app.board(Screen::Play).move_log.get_untracked().pop();
        assert_eq!(last.as_deref(), Some("h7g8n"));
    }

    #[test]
    fn a_game_survives_a_visit_to_every_screen() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, with_games);
        start_game(&mut app);
        app.play("e2e4");
        app.click("Analysis");
        app.play("d2d4");
        app.click("Review");
        app.click("Ada – Bo");
        app.click("Learn");
        app.click("Start");
        app.click("Tournaments");
        app.press(NamedKey::Escape, Code::Escape);
        app.click("Develop");
        app.click("Play");
        assert!(app.offers("Resign"));
        assert_eq!(app.board(Screen::Play).move_log.get_untracked(), ["e2e4"]);
        assert_eq!(
            app.board(Screen::Analysis).move_log.get_untracked(),
            ["d2d4"]
        );
        app.play("e7e5");
        assert_eq!(app.board(Screen::Play).move_log.with_untracked(Vec::len), 2);
    }

    #[test]
    fn an_event_leaves_the_other_boards_alone() {
        let mut app = TestApp::open();
        app.click("Analysis");
        app.play("d2d4");
        show_event(&mut app, &["e2e4"]);
        show_event(&mut app, &["e2e4", "e7e5"]);
        let moves = |app: &TestApp, screen| app.board(screen).move_log.get_untracked();
        assert_eq!(moves(&app, Screen::Analysis), ["d2d4"]);
        assert_eq!(moves(&app, Screen::Tournaments), ["e2e4", "e7e5"]);
        app.click("Event 0/6");
        assert_eq!(app.state.screen.get_untracked(), Screen::Tournaments);
        // People watch these games; they do not play in them.
        app.play("g1f3");
        assert_eq!(moves(&app, Screen::Tournaments), ["e2e4", "e7e5"]);
    }

    #[test]
    fn stepping_back_during_an_event_keeps_its_moves_in_order() {
        let mut app = TestApp::open();
        app.state.screen.set(Screen::Tournaments);
        show_event(&mut app, &["e2e4", "e7e5"]);
        let board = app.board(Screen::Tournaments);
        actions::view_ply(app.state.on(Screen::Tournaments), &app.handles, 1);
        show_event(&mut app, &["e2e4", "e7e5", "g1f3"]);
        assert_eq!(board.review_ply.get_untracked(), Some(1));
        assert_eq!(board.move_log.with_untracked(Vec::len), 3);
        actions::view_ply(app.state.on(Screen::Tournaments), &app.handles, 3);
        show_event(&mut app, &["e2e4", "e7e5", "g1f3", "b8c6"]);
        let shown = board
            .game
            .with_untracked(|game| game.as_ref().map(|game| game.board.to_fen()));
        assert!(
            shown.is_some_and(|fen| fen.starts_with("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/")),
            "the last position is on the board"
        );
    }

    #[test]
    fn an_engine_move_returns_a_player_who_stepped_back() {
        let mut app = TestApp::open();
        start_game(&mut app);
        app.play("e2e4");
        app.press(NamedKey::ArrowUp, Code::ArrowUp);
        let board = app.board(Screen::Play);
        assert_eq!(board.review_ply.get_untracked(), Some(0));
        let reply = types::Move::from_uci("e7e5").expect("a move");
        actions::apply_engine_move(app.state, &app.handles, reply, None);
        app.settle();
        assert_eq!(board.review_ply.get_untracked(), None);
        assert_eq!(board.move_log.get_untracked(), ["e2e4", "e7e5"]);
        app.play("g1f3");
        assert_eq!(board.move_log.with_untracked(Vec::len), 3);
    }

    #[test]
    fn a_finished_game_opens_in_review() {
        let mut app = TestApp::open();
        start_game(&mut app);
        app.play("e2e4");
        app.click("Resign");
        app.click("Resign now");
        app.scroll_to(SIDEBAR, "Review this game");
        app.click("Review this game");
        assert_eq!(app.state.screen.get_untracked(), Screen::Review);
        assert_eq!(app.board(Screen::Review).move_log.get_untracked(), ["e2e4"]);
        app.click("Analyse this position");
        assert_eq!(app.state.screen.get_untracked(), Screen::Analysis);
        app.play("e7e5");
        assert_eq!(app.board(Screen::Play).move_log.get_untracked(), ["e2e4"]);
        assert_eq!(app.board(Screen::Review).move_log.get_untracked(), ["e2e4"]);
    }

    #[test]
    fn an_engine_keeps_its_thoughts_to_itself_during_a_game() {
        let mut app = TestApp::open();
        app.start_unchecked();
        let play = app.state.on(Screen::Play);
        assert!(app.shows("You"));
        assert!(!actions::shows_engine_help(play));
        app.click("Show what the engine thinks");
        assert!(actions::shows_engine_help(play));
        app.click("Show what the engine thinks");
        app.click("Resign");
        app.click("Resign now");
        assert!(app.shows("0-1") && app.shows("Play again"));
        assert!(actions::shows_engine_help(play), "the game is over");
    }

    #[test]
    fn an_impossible_position_stays_in_the_editor() {
        let mut app = TestApp::open();
        app.click("Analysis");
        app.scroll_to(SIDEBAR, "Set up a position");
        app.click("Set up a position");
        app.scroll_to(SIDEBAR, "Empty board");
        app.click("Empty board");
        let analysis = app.state.on(Screen::Analysis);
        actions::finish_edit(analysis);
        app.settle();
        assert!(app.shows("Each side needs exactly one king."));
        assert!(analysis.board.editing.get_untracked());

        for (fen, reason) in [
            ("4k3/8/8/8/8/8/8/4K2p w - - 0 1", "Pawns cannot stand"),
            ("4k3/8/8/8/8/8/4R3/4K3 w - - 0 1", "stands in check"),
            ("nonsense", "This is not a position in FEN"),
        ] {
            analysis.board.edit_fen.set(fen.to_owned());
            actions::apply_edit_fen(analysis, &app.handles);
            app.settle();
            assert!(app.shows(reason), "{fen}: {:?}", app.texts());
            assert!(analysis.board.editing.get_untracked());
        }
        // Rights that the pieces do not allow are dropped.
        analysis
            .board
            .edit_fen
            .set("4k3/8/8/8/8/8/8/4K2R w KQkq - 0 1".to_owned());
        actions::apply_edit_fen(analysis, &app.handles);
        assert!(!analysis.board.editing.get_untracked());
        assert_eq!(
            analysis.board.initial_fen.get_untracked(),
            "4k3/8/8/8/8/8/8/4K2R w K - 0 1"
        );
    }

    #[test]
    fn a_game_can_go_on_from_before_its_last_move() {
        let mut app = TestApp::open();
        app.click("Analysis");
        for uci in ["f2f3", "e7e5", "g2g4", "d8h4"] {
            app.play(uci);
        }
        app.press(NamedKey::ArrowLeft, Code::ArrowLeft);
        assert!(app.shows("After 2. g4"));
        app.play("b8c6");
        let board = app.board(Screen::Analysis);
        assert_eq!(
            board.move_log.get_untracked(),
            ["f2f3", "e7e5", "g2g4", "b8c6"]
        );
        assert!(app.shows("2… Qh4#"), "{:?}", app.texts());
    }

    #[test]
    fn a_new_game_can_be_set_up_without_losing_the_old_one() {
        let mut app = TestApp::open();
        assert!(!app.shows("Back to the game"));
        start_game(&mut app);
        app.play("e2e4");
        app.click("New game");
        app.click("Back to the game");
        assert_eq!(app.board(Screen::Play).move_log.get_untracked(), ["e2e4"]);
        app.click("New game");
        app.click("Start game");
        assert!(app.shows("Give up the unfinished game?"));
        app.click("Keep it");
        assert_eq!(app.board(Screen::Play).move_log.get_untracked(), ["e2e4"]);
        app.click("Start game");
        app.click("Start the new game");
        assert!(
            app.board(Screen::Play)
                .move_log
                .with_untracked(Vec::is_empty)
        );
        assert!(app.offers("Resign"));
    }

    #[test]
    fn no_file_name_of_an_engine_is_shown() {
        use crate::app_core::engine::PlayerConfig;
        let mut app = TestApp::open();
        app.click("Play");
        app.state.next_player(false).set(PlayerConfig::engine(
            "/engines/mujrim/mujrim-v60".to_owned(),
            crate::app_core::uci_process::ExternalEngineProtocol::Uci,
        ));
        app.settle();
        let raw = |app: &TestApp| app.shows("mujrim-v60") || app.shows("UCI:");
        assert!(app.shows("Mujrim v60") && !raw(&app), "{:?}", app.texts());
        app.click("Options");
        app.click("Engine");
        assert!(app.shows("Mujrim v60") && !raw(&app), "{:?}", app.texts());
        app.press(NamedKey::Escape, Code::Escape);
        app.start_unchecked();
        assert!(app.shows("Mujrim v60") && !raw(&app), "{:?}", app.texts());
    }

    #[test]
    fn giving_up_is_asked_in_red_and_nothing_else_is() {
        use crate::app_core::palette::Tone;
        let mut app = TestApp::open();
        start_game(&mut app);
        app.play("e2e4");
        app.click("Resign");
        let danger = app.state.theme().gui_palette().tone(Tone::Failed).to_u8();
        assert_eq!(app.ink_of("Resign now"), danger);
        assert_ne!(app.ink_of("Keep playing"), danger);
    }

    #[test]
    fn my_own_name_is_in_the_game_and_its_file() {
        let mut app = TestApp::open();
        app.click("Options");
        app.click("You");
        let field = app.text_inputs()[0];
        app.click_at(field);
        app.type_text("Sam \"Fork\" Lee");
        app.click("Close");
        assert_eq!(app.saved_settings().player_name, "Sam \"Fork\" Lee");
        app.start_unchecked();
        app.play("e2e4");
        assert!(app.shows("Sam \"Fork\" Lee"), "{:?}", app.texts());
        let pgn = actions::pgn_text(app.state.on(Screen::Play));
        assert!(pgn.contains(r#"[White "Sam \"Fork\" Lee"]"#), "{pgn}");
    }

    #[test]
    fn the_app_opens_as_it_was_left() {
        use crate::app_core::choices::LastChoices;
        use crate::app_core::engine::{GameMode, PlayerConfig};
        use crate::app_core::openings::{Offered, Shown};
        use crate::app_core::settings::{CaptureAnimStyle, ReviewTab};
        let mut app = TestApp::open();
        app.click("Music is on");
        assert!(!app.state.bgm_on.get_untracked());
        app.click("Options");
        app.click("You");
        for (field, name) in [(1, "fork_lee"), (2, "ForkLee")] {
            let field = app.text_inputs()[field];
            app.click_at(field);
            app.type_text(name);
        }
        app.click("Look");
        app.click("Ocean");
        app.scroll_to(Point::new(720.0, 450.0), "Stars");
        app.click("Stars");
        app.click("Playing");
        app.scroll_to(Point::new(720.0, 450.0), "Fire");
        app.click("Fire");
        app.click("Close");
        actions::update_settings(app.state, |settings| settings.review_tab = ReviewTab::Moves);
        // None of these is an option, and nothing says to save them.
        let state = app.state;
        state.selected_mode.set(GameMode::HumanVsHuman);
        state.next_player(false).set(PlayerConfig::Human);
        state.tournament_event.set("Winter cup".to_owned());
        state
            .tournament_setup
            .update(|setup| setup.games_per_encounter = 6);
        state.explore.lines.set(5);
        let puzzles = crate::app_core::practice::Choice {
            theme: mujrim_study::puzzles::Theme::named("pin"),
            opening: Some(2),
            level: crate::app_core::practice::Level::Harder,
        };
        state.practice.choice.set(puzzles);
        state.openings.shown.set(Shown::Gambits);
        state.openings.offered.set(Offered::Black);
        state.explore_own.set(true);
        state.book.for_everyone.set(true);
        state
            .tools
            .time
            .set(crate::app_core::play_clock::PlayTime::TenMinutes);
        state.tools.own.set("1830".to_owned());
        state
            .tools
            .pace
            .set(crate::app_core::table_clock::Pace::Fast);
        state.players.site.set(updater::games::Site::ChessCom);
        state
            .players
            .amount
            .set(crate::app_core::players::Amount::All);
        let rivals = crate::app_core::player_lists::tests::club();
        crate::app_core::player_lists::save(&rivals, None).expect("a list");
        state.lists.chosen.set(rivals.name);
        let shared = crate::floem_ui::share::Choice {
            format: crate::app_core::share::Format::Video,
            tempo: crate::app_core::share::Tempo::Slow,
            pieces: false,
            music: Some(crate::app_core::music::Tune::March),
        };
        state.share.choice.set(shared);
        let chess960 = crate::app_core::game_kind::GameKind::Chess960;
        state.game_kind.set(chess960);
        state.chess960_number.set("518".to_owned());
        state.lichess.chosen.set("ada".to_owned());
        state.lichess.wish.update(|wish| wish.level = 7);
        state.servers.address.set("chess.example:5000".to_owned());
        state.servers.name.set("ada".to_owned());
        state.servers.password.set("secret".to_owned());
        state.servers.wish.update(|wish| wish.rated = true);
        state
            .lichess
            .change_plan("roboada", |plan| plan.at_once = 3);
        for _ in 0..8 {
            app.settle();
        }
        let saved = app.saved_settings();
        drop(app);

        assert_eq!(saved.capture_anim_style, CaptureAnimStyle::Fire);
        assert_eq!(
            saved.backdrop.scene,
            crate::app_core::backdrop::Scene::Stars
        );
        assert_eq!(saved.review_tab, ReviewTab::Moves);
        assert_eq!(saved.accounts.lichess, "fork_lee");
        assert_eq!(saved.accounts.chess_com, "ForkLee");
        let app = TestApp::open();
        assert!(!app.state.bgm_on.get_untracked());
        assert_eq!(
            app.state.settings.get_untracked().board_theme,
            saved.board_theme
        );
        let (_, last) = app.state.choices();
        assert_eq!(
            last,
            LastChoices {
                event_setup: last.event_setup.clone(),
                ..saved.last
            }
        );
        assert_eq!(
            app.state.selected_mode.get_untracked(),
            GameMode::HumanVsHuman
        );
        assert_eq!(app.state.tournament_event.get_untracked(), "Winter cup");
        let setup = app.state.tournament_setup.get_untracked();
        assert_eq!(setup.games_per_encounter, 6);
        assert_eq!(app.state.explore.lines.get_untracked(), 5);
        assert_eq!(app.state.practice.choice.get_untracked(), puzzles);
        assert_eq!(app.state.game_kind.get_untracked(), chess960);
        assert_eq!(app.state.chess960_number.get_untracked(), "518");
        let servers = app.state.servers;
        assert_eq!(servers.address.get_untracked(), "chess.example:5000");
        assert_eq!(servers.name.get_untracked(), "ada");
        assert!(servers.wish.with_untracked(|wish| wish.rated));
        let password = servers.password.get_untracked();
        assert!(password.is_empty(), "a password is never kept");
        let lichess = app.state.lichess;
        assert_eq!(lichess.chosen.get_untracked(), "ada");
        assert_eq!(lichess.wish.with_untracked(|wish| wish.level), 7);
        assert_eq!(lichess.plans.with_untracked(|plans| plans[0].at_once), 3);
    }

    #[test]
    fn an_interrupted_game_is_not_replaced_without_a_yes() {
        let mut app = TestApp::open();
        start_game(&mut app);
        app.play("e2e4");
        drop(app);

        let mut app = TestApp::open();
        app.click("Play");
        app.click("Start game");
        app.click("Keep it");
        app.click("Resume game");
        assert_eq!(app.board(Screen::Play).move_log.get_untracked(), ["e2e4"]);
        drop(app);

        let mut app = TestApp::open();
        app.click("Play");
        let black = app.state.next_player(false);
        black.set(crate::app_core::engine::PlayerConfig::Human);
        app.click("Start game");
        app.click("Start the new game");
        assert!(app.offers("Resign"));
        assert!(app.state.game_resume_prompt.with_untracked(Option::is_none));
        app.click("New game");
        app.click("Start game");
        assert!(
            app.offers("Resign"),
            "a game without moves needs no question"
        );
    }

    #[test]
    fn f_turns_the_board_in_front() {
        let mut app = TestApp::open();
        app.click("Analysis");
        app.play("e2e4");
        app.window
            .key_press(Key::Character("f".into()), Code::KeyF, Modifiers::empty());
        app.settle();
        let flipped = |screen| {
            app.board(screen)
                .game
                .with_untracked(|game| game.as_ref().is_some_and(|game| game.flipped))
        };
        assert!(flipped(Screen::Analysis));
        assert!(!flipped(Screen::Learn));
    }

    #[test]
    fn the_title_bar_has_room_for_everything() {
        for size in [
            (360.0, 640.0),
            (480.0, 520.0),
            (590.0, 800.0),
            (900.0, 600.0),
            (1000.0, 700.0),
            (1120.0, 700.0),
            DEFAULT_SIZE,
        ] {
            let mut app = TestApp::open_with(size, |_, _| ());
            show_event(&mut app, &[]);
            app.state.ateed.running.set(true);
            app.settle();
            // A phone has no room for keys to these, and Home leads there.
            use crate::app_core::layout;
            let few = layout::is_pocket(size.0) && !layout::pocket_bar_has_all(size.0);
            let screens = NAVIGATION.into_iter().filter(move |name| {
                !few || !["Repertoire", "Tools", "Tournaments", "Bots", "Develop"].contains(name)
            });
            let mut buttons = Vec::new();
            for name in screens.clone().chain([
                "Show the running event",
                "Show the running job",
                "Options",
                "Minimize",
                "Maximize",
                "Close",
            ]) {
                let button = app
                    .labels(name)
                    .into_iter()
                    .find(|view| view.debug_name().contains("Button: "))
                    .unwrap_or_else(|| panic!("no {name} at {size:?}"));
                let seen = app.window_rect(button);
                assert!(
                    seen.width() + 1.0 > button.visual_rect_no_clip().width() && seen.x0 >= 0.0,
                    "{name} is cut at {size:?}"
                );
                buttons.push((name, seen));
            }
            for (index, (name, rect)) in buttons.iter().enumerate() {
                for (other, covered) in &buttons[index + 1..] {
                    assert!(
                        rect.intersect(*covered).area() < 1.0,
                        "{name} covers {other} at {size:?}"
                    );
                }
            }
            for screen in screens {
                app.click(screen);
                app.press(NamedKey::Escape, Code::Escape);
                assert_eq!(app.state.screen.get_untracked().label(), screen);
            }
        }
    }

    #[test]
    fn a_small_window_keeps_a_usable_board() {
        let mut app = TestApp::open_with((480.0, 520.0), |_, _| ());
        app.click("Analysis");
        let square = app.board(Screen::Analysis).geom.get_untracked().square();
        assert!(square >= 22.0, "{square}");
        app.play("e2e4");
        assert_eq!(
            app.board(Screen::Analysis).move_log.get_untracked(),
            ["e2e4"]
        );
        app.scroll_to(Point::new(240.0, 460.0), "Save with my games");
        // The panel returns to the side when there is room again.
        app.window.set_size(DEFAULT_SIZE.0, DEFAULT_SIZE.1);
        app.settle();
        let square = app.board(Screen::Analysis).geom.get_untracked().square();
        assert!(square >= 80.0, "{square}");
    }

    #[test]
    fn a_phone_shows_a_whole_board_and_what_belongs_to_it() {
        for size in [(360.0, 640.0), (412.0, 860.0)] {
            let mut app = TestApp::open_with(size, |_, _| ());
            app.click("Play");
            start_game(&mut app);
            let board = app.board(Screen::Play).geom.get_untracked().side;
            assert!(board > size.0 * 0.8, "{board} at {size:?}");

            // The hands of Crazyhouse take their room from the board and not from the moves.
            let mut app = TestApp::open_with(size, |_, _| ());
            app.click("Play");
            start_variant(&mut app, "Crazyhouse");
            let _ = app.faint_text(1.0);
            let less = app.board(Screen::Play).geom.get_untracked().side;
            assert!(less <= board && less >= size.0 * 0.5, "{less} at {size:?}");
            app.scroll_to(Point::new(size.0 / 2.0, size.1 - 80.0), "Binpack");
            app.click("Analysis");
            app.play("e2e4");
            assert_eq!(
                app.board(Screen::Analysis).move_log.get_untracked(),
                ["e2e4"]
            );

            // The tables of an event take the place of its board.
            show_event(&mut app, &[]);
            app.state.screen.set(Screen::Tournaments);
            app.state.event_setup.set(false);
            app.state.dock_open.set(false);
            app.settle();
            let panel = Point::new(size.0 / 2.0, size.1 - 120.0);
            app.scroll_to(panel, "Standings");
            app.click("Games");
            assert!(!app.shows("Standings"));
            app.click("Games");
            assert!(app.shows("Standings"));
        }
    }

    #[test]
    fn home_leads_to_every_purpose() {
        for (button, screen) in [
            ("New game", Screen::Play),
            ("Engine tournament", Screen::Tournaments),
            ("Start practising", Screen::Learn),
            ("My repertoire", Screen::Repertoire),
            ("Analyse a position", Screen::Analysis),
            ("Review a game", Screen::Review),
            ("Open Develop", Screen::Ateed),
        ] {
            for size in [DEFAULT_SIZE, (900.0, 600.0)] {
                let mut app = TestApp::open_with(size, |_, _| ());
                app.click("Home");
                app.scroll_to(Point::new(size.0 / 2.0, size.1 / 2.0), button);
                app.click(button);
                assert_eq!(app.state.screen.get_untracked(), screen, "{button}");
            }
        }
    }

    #[test]
    fn what_is_switched_off_is_gone_and_comes_back() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, |state, _| {
            state
                .settings
                .update(|settings| settings.show(Feature::Develop, false));
        });
        app.click("Home");
        assert!(!app.shows("Develop") && !app.shows("Open Develop"));
        app.click("Options");
        app.click("Show and hide");
        app.click(Feature::Develop.label());
        app.click(Feature::Learn.label());
        app.click("Close");
        let there = |app: &TestApp, text: &str| !app.labels(text).is_empty();
        assert!(there(&app, "Develop") && there(&app, "Open Develop"));
        assert!(!there(&app, "Start practising") && there(&app, "My repertoire"));
        assert!(!app.shows("Solve 5 puzzles") && app.shows("Play a game"));
        for part in Feature::ALL {
            actions::update_settings(app.state, |settings| settings.show(part, false));
        }
        app.settle();
        for gone in ["Today", "From your games", "Beat your next opponent"] {
            assert!(!app.shows(gone), "{gone}");
        }
        for screen in Screen::ALL {
            let stays = Feature::of(screen).is_none();
            let entry = !app.labels(screen.label()).is_empty();
            assert_eq!(entry, stays, "{screen:?}");
        }
        app.state.screen.set(Screen::Analysis);
        app.settle();
        for gone in ["In plain words", "Import / Export"] {
            assert!(!app.shows(gone), "{gone}");
        }
    }

    #[test]
    fn a_page_of_learn_that_is_switched_off_gives_way_to_the_puzzles() {
        use crate::app_core::settings::StudyTab;
        let mut app = TestApp::open();
        app.click("Learn");
        app.click("Courses");
        assert!(app.shows("Write a course"));
        let switch = |app: &mut TestApp, part, shown| {
            actions::update_settings(app.state, |settings| settings.show(part, shown));
            app.settle();
        };
        switch(&mut app, Feature::Courses, false);
        assert!(!app.shows("Write a course") && app.shows("New puzzles"));
        assert!(app.labels("Courses").is_empty() && app.shows("Studies"));
        switch(&mut app, Feature::Endings, false);
        switch(&mut app, Feature::Studies, false);
        // One page alone has no tabs.
        assert!(
            app.labels(StudyTab::Learn.label()).len() < 2,
            "{:?}",
            app.texts()
        );
        switch(&mut app, Feature::Courses, true);
        assert!(app.shows("Write a course"));
    }

    #[test]
    fn the_plan_of_the_day_leads_to_each_step() {
        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| {
            library()
                .import_pgn_text("[White \"You\"]\n[Black \"Bo\"]\n\n1. e4 e5 *\n")
                .expect("imported");
        });
        app.click("Home");
        app.settle();
        assert!(app.shows("3 to go."), "{:?}", app.texts());
        app.click("Solve 5 puzzles");
        assert_eq!(app.state.screen.get_untracked(), Screen::Learn);
        let open = app.board(Screen::Learn).active_puzzle;
        assert!(open.with_untracked(Option::is_some));
        app.click("Home");
        app.click("Play a game");
        assert_eq!(app.state.screen.get_untracked(), Screen::Play);
        app.click("Home");
        app.click("Review your last game");
        app.settle();
        assert_eq!(app.state.screen.get_untracked(), Screen::Review);
        assert!(app.shows("You – Bo"));
    }

    #[test]
    fn home_returns_to_the_game_on_the_board() {
        let mut app = TestApp::open();
        app.click("Home");
        assert!(app.shows("No game is open."));
        assert!(!app.shows("Continue game"));
        app.click("Play");
        start_game(&mut app);
        app.play("e2e4");
        app.click("Home");
        assert!(app.shows("A game is on the board."));
        app.click("Continue game");
        assert_eq!(app.board(Screen::Play).move_log.get_untracked(), ["e2e4"]);
        assert!(app.offers("Resign"));
    }

    #[test]
    fn opening_learn_says_nothing_about_folders() {
        let mut app = TestApp::open();
        app.click("Learn");
        let status = app.board(Screen::Learn).status.get_untracked();
        assert!(!status.contains("Downloads"), "{status}");
    }
}
