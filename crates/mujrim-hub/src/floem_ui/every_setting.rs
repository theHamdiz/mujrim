//! Every setting has to change something that a person can see, hear or play with.

use std::fmt::Display;
use std::time::Duration;

use floem::paint::PaintEntry;
use floem::prelude::*;

use super::actions;
use super::harness::TestApp;
use crate::app_core::arrows::{ArrowColor, ArrowShape, ArrowSize, user_arrow};
use crate::app_core::board_look::{
    BoardFrame, CheckMark, Ground, Hue, Material, MoveHints, MoveMark, PiecesShown, Shade,
    SquareColors,
};
use crate::app_core::engine::PlayerConfig;
use crate::app_core::motion::AnimPace;
use crate::app_core::palette::BoardTheme;
use crate::app_core::pieces::PieceSet;
use crate::app_core::settings::{
    AppSettings, Appearance, CaptureAnimStyle, CoordPosition, InterfaceSize, PieceAnimStyle, Screen,
};

type Picture = Vec<PaintEntry>;

fn picture(app: &mut TestApp) -> Picture {
    app.settle();
    app.window.paint_record().entries().to_vec()
}

/// Sets each of `values` and wants a picture of its own for every one.
fn all_look_different<T: Copy + Display>(
    app: &mut TestApp,
    setting: &str,
    values: &[T],
    set: fn(&mut AppSettings, T),
) {
    let before = app.state.settings.get_untracked();
    let mut seen: Vec<(String, Picture)> = Vec::new();
    for value in values {
        app.state.settings.update(|settings| set(settings, *value));
        let now = picture(app);
        for (other, earlier) in &seen {
            assert!(
                *earlier != now,
                "{setting}: {value} looks the same as {other}"
            );
        }
        seen.push((value.to_string(), now));
    }
    app.state.settings.set(before);
}

/// A check is on the board, the piece that can answer it is chosen and an arrow is drawn.
fn busy_board() -> TestApp {
    let mut app = TestApp::open();
    app.click("Analysis");
    for uci in ["e2e4", "f7f6", "d1h5"] {
        app.play(uci);
    }
    let at = app.square("g7");
    app.click_at(at);
    app.state.on(Screen::Analysis).board.game.update(|game| {
        let game = game.as_mut().expect("a board");
        let (from, to) = (types::Square::B1, types::Square::C3);
        game.arrows.push(user_arrow(from, to, ArrowColor::Green));
    });
    app
}

#[test]
fn every_choice_for_the_board_shows() {
    let mut app = busy_board();
    let (one, two) = (picture(&mut app), picture(&mut app));
    assert!(one == two, "the picture stays as it is by itself");
    let app = &mut app;
    all_look_different(app, "Theme", &BoardTheme::ALL, |s, v| s.board_theme = v);
    all_look_different(app, "Pieces", &PieceSet::ALL, |s, v| s.piece_set = v);
    all_look_different(app, "Squares", SquareColors::ALL, |s, v| s.board.colors = v);
    all_look_different(app, "Material", Material::ALL, |s, v| s.board.material = v);
    all_look_different(app, "Frame", BoardFrame::ALL, |s, v| s.board.frame = v);
    all_look_different(app, "Blindfold", PiecesShown::ALL, |s, v| {
        s.board.pieces = v
    });
    all_look_different(app, "Last move", MoveMark::ALL, |s, v| {
        s.board.last_move = v
    });
    all_look_different(app, "Its colour", Hue::ALL, |s, v| {
        s.board.last_move_hue = v
    });
    all_look_different(app, "Hints", MoveHints::ALL, |s, v| s.board.hints = v);
    all_look_different(app, "Check", CheckMark::ALL, |s, v| s.board.check = v);
    all_look_different(app, "Letters", &CoordPosition::ALL, |s, v| {
        s.coord_position = v
    });
    all_look_different(app, "Arrows", &ArrowShape::ALL, |s, v| s.arrow_shape = v);
    all_look_different(app, "Their width", &ArrowSize::ALL, |s, v| s.arrow_size = v);
    all_look_different(app, "Size of the board", &[80, 90, 100], |s, v| {
        s.board.board_percent = v;
    });
    all_look_different(app, "Size of the pieces", &[85, 100], |s, v| {
        s.board.piece_percent = v;
    });
    all_look_different(app, "Own colours", &[40, 200], |s, v| {
        s.board.colors = SquareColors::Own;
        s.board.own_light = Shade([v, 90, 90]);
    });
    all_look_different(app, "Own colours", &[40, 200], |s, v| {
        s.board.colors = SquareColors::Own;
        s.board.own_dark = Shade([v, 90, 90]);
    });
    let both = [false, true];
    all_look_different(app, "Round corners", &both, |s, v| {
        s.board.round_corners = v
    });
    all_look_different(app, "Letters", &both, |s, v| s.show_coords = v);
    all_look_different(app, "The last move", &both, |s, v| s.show_last_move = v);
    all_look_different(app, "Where a piece can go", &both, |s, v| {
        s.show_legal_moves = v;
    });
    all_look_different(app, "Threats", &both, |s, v| s.show_threats = v);
    all_look_different(
        app,
        "See-through squares",
        &[Ground::Solid, Ground::App],
        |s, v| {
            s.board.ground = v;
        },
    );
    all_look_different(app, "How much of it", &[10, 60], |s, v| {
        s.board.ground = Ground::App;
        s.board.ground_percent = v;
    });
}

#[test]
fn every_choice_for_the_window_shows() {
    let mut app = busy_board();
    let app = &mut app;
    all_look_different(
        app,
        "Light or dark",
        &[Appearance::Dark, Appearance::Light],
        |s, v| {
            s.appearance = v;
        },
    );
    all_look_different(app, "Size", &InterfaceSize::ALL[1..], |s, v| {
        s.interface_size = v;
    });
    // Two fonts that are always here.
    let fonts = ["Onest", "JetBrains Mono"];
    all_look_different(app, "Text", &fonts, |s, v| s.ui_font = v.to_owned());
    all_look_different(app, "Numbers", &fonts, |s, v| s.mono_font = v.to_owned());
}

/// Everything a move shows from its first moment to its last.
fn film(set: impl FnOnce(&mut AppSettings)) -> Vec<Picture> {
    let mut app = TestApp::open();
    app.click("Analysis");
    for uci in ["e2e4", "d7d5"] {
        app.play(uci);
    }
    app.window.advance_clock(Duration::from_secs(5));
    app.state.settings.update(set);
    app.settle();
    app.play("e4d5");
    (0..45)
        .map(|_| {
            app.window.advance_clock(Duration::from_millis(20));
            app.window.paint_record().entries().to_vec()
        })
        .collect()
}

#[test]
fn every_choice_for_motion_shows() {
    fn all_differ<T: Copy + Display>(name: &str, values: &[T], set: fn(&mut AppSettings, T)) {
        let films: Vec<_> = values
            .iter()
            .map(|value| (value, film(|settings| set(settings, *value))))
            .collect();
        for (index, (value, now)) in films.iter().enumerate() {
            for (other, earlier) in &films[..index] {
                assert!(now != earlier, "{name}: {value} moves like {other}");
            }
        }
    }
    all_differ("Glide", &[false, true], |s, v| s.piece_slide = v);
    all_differ("Speed", &AnimPace::ALL, |s, v| {
        s.anim_speed = v.to_setting()
    });
    all_differ("Way of moving", &PieceAnimStyle::ALL, |s, v| {
        s.piece_anim_style = v;
    });
    all_differ("Captures", &CaptureAnimStyle::ALL, |s, v| {
        s.capture_anim_style = v;
    });
    all_differ("Shaking", &[false, true], |s, v| s.board_shake = v);
}

fn arrows_of(app: &mut TestApp, set: fn(&mut AppSettings, bool)) {
    all_look_different(app, "Arrows", &[false, true], set);
}

#[test]
fn every_switch_for_arrows_shows_at_once() {
    use mujrim_study::board_marks::{ArrowRole, BoardArrow, MarkColor};
    let mut app = busy_board();
    let (from, to) = (types::Square::G7, types::Square::G6);
    let best = BoardArrow::new(from, to, MarkColor::Green, ArrowRole::EngineBest);
    let board = app.state.on(Screen::Analysis).board;
    let show = |answer| {
        board.game.update(|game| {
            let game = game.as_mut().expect("a board");
            game.refresh_move_overlays(answer, std::slice::from_ref(&best));
        });
    };
    show(None);
    arrows_of(&mut app, |settings, on| settings.draw_arrows = on);
    arrows_of(&mut app, |settings, on| settings.last_move_arrow = on);
    show(Some((from, to)));
    arrows_of(&mut app, |settings, on| {
        settings.draw_arrows = false;
        settings.ponder_arrow = on;
    });
}

/// A game in which a person plays one side.
fn game(app: &mut TestApp, person: types::Color) {
    let engine = PlayerConfig::BuiltIn { depth: 1 };
    let (white, black) = match person {
        types::Color::White => (PlayerConfig::Human, engine),
        types::Color::Black => (engine, PlayerConfig::Human),
    };
    app.state.next_player(true).set(white);
    app.state.next_player(false).set(black);
    // The engine is never asked.
    app.state.searching.set(true);
    app.start_unchecked();
    app.state.searching.set(true);
    app.settle();
}

fn is_turned(app: &TestApp) -> bool {
    let board = app.board(Screen::Play);
    let game = board.game.get_untracked();
    game.is_some_and(|game| game.flipped)
}

#[test]
fn the_board_turns_for_black_if_it_should_and_stays_as_it_is_put() {
    let mut app = TestApp::open();
    game(&mut app, types::Color::Black);
    assert!(!is_turned(&app));
    actions::update_settings(app.state, |settings| settings.auto_flip_black = true);
    assert!(is_turned(&app), "at once");
    actions::flip_board(app.state.on(Screen::Play));
    actions::update_settings(app.state, |settings| settings.bgm_volume = 20);
    assert!(!is_turned(&app), "the volume turned the board");
    game(&mut app, types::Color::Black);
    assert!(is_turned(&app), "in a new game");
}

#[test]
fn premoves_follow_their_switches() {
    let mut app = TestApp::open();
    game(&mut app, types::Color::White);
    let waiting = |app: &TestApp| {
        let board = app.board(Screen::Play);
        board
            .game
            .with_untracked(|game| game.as_ref().map_or(0, |game| game.premove_queue.len()))
    };
    app.play("e2e4");
    app.play("g1f3");
    app.play("f1c4");
    assert_eq!(waiting(&app), 2);
    actions::update_settings(app.state, |settings| settings.multi_premoves = false);
    app.play("d2d4");
    assert_eq!(waiting(&app), 1, "only the newest");
    actions::update_settings(app.state, |settings| settings.premoves_enabled = false);
    assert_eq!(waiting(&app), 0);
    app.play("b1c3");
    assert_eq!(waiting(&app), 0);
}

#[test]
fn a_pawn_becomes_a_queen_without_asking_if_it_should() {
    for always in [false, true] {
        let mut app = TestApp::open();
        actions::update_settings(app.state, |settings| settings.always_queen = always);
        app.click("Analysis");
        for uci in [
            "h2h4", "g7g5", "h4g5", "h7h6", "g5h6", "g8f6", "h6h7", "f6g8",
        ] {
            app.play(uci);
        }
        app.play("h7g8");
        let moves = app
            .board(Screen::Analysis)
            .move_log
            .with_untracked(Vec::len);
        assert_eq!(moves, if always { 9 } else { 8 });
    }
}

#[test]
fn another_engine_scores_the_position_again() {
    let mut app = busy_board();
    let board = app.board(Screen::Analysis);
    app.window.advance_clock(Duration::from_secs(1));
    let asked = board.eval_bar_gen.get_untracked();
    app.window.advance_clock(Duration::from_secs(1));
    assert_eq!(board.eval_bar_gen.get_untracked(), asked);
    actions::update_settings(app.state, |settings| {
        settings.eval_bar_engine = "stockfish".to_owned();
    });
    app.window.advance_clock(Duration::from_secs(1));
    assert!(board.eval_bar_gen.get_untracked() > asked);
}

/// A new setting does not compile here until somebody has written down what shows that it works.
#[test]
fn no_setting_is_forgotten() {
    let AppSettings {
        // Seen on the board or in the window, above.
        board_theme: _,
        // In `holidays`.
        festive: _,
        worn: _,
        appearance: _,
        piece_set: _,
        board: _,
        show_coords: _,
        coord_position: _,
        show_legal_moves: _,
        show_last_move: _,
        show_threats: _,
        draw_arrows: _,
        arrow_shape: _,
        arrow_color: _,
        arrow_size: _,
        last_move_arrow: _,
        ponder_arrow: _,
        interface_size: _,
        ui_font: _,
        mono_font: _,
        // Seen while something moves, above; `ui_motion` in `passage`, `celebrate` in `actions`.
        anim_speed: _,
        piece_slide: _,
        piece_anim_style: _,
        capture_anim_style: _,
        board_shake: _,
        ui_motion: _,
        celebrate: _,
        // What a game does, above; the last two in `verdicts` and `second_thoughts`.
        auto_flip_black: _,
        premoves_enabled: _,
        multi_premoves: _,
        always_queen: _,
        eval_bar_engine: _,
        engine_help_in_games: _,
        judge_games: _,
        warn_of_blunders: _,
        // `practice`.
        after_miss: _,
        puzzle_tries: _,
        // `backdrop`, `fonts`, `audio`, `music`, `radio` and `speech`.
        backdrop: _,
        custom_font_paths: _,
        sfx_on: _,
        bgm_on: _,
        bgm_volume: _,
        tune: _,
        radio: _,
        stations: _,
        sound_theme: _,
        explain_speak: _,
        // `engine` and `uci_process`; names, clocks and upkeep in `harness`, `today` and `upkeep`.
        engine: _,
        analysis_engines: _,
        training_folder: _,
        play_time: _,
        player_name: _,
        accounts: _,
        upkeep: _,
        // Where the app was left: `the_app_opens_as_it_was_left`.
        look: _,
        hidden: _,
        sidebar_width_px: _,
        nav_open: _,
        dock_height_px: _,
        study_tab: _,
        repertoire_tab: _,
        review_tab: _,
        welcomed: _,
        last: _,
    } = AppSettings::default();
}

#[test]
fn help_from_an_engine_in_a_game_follows_its_switch() {
    let mut app = TestApp::open();
    game(&mut app, types::Color::White);
    let play = app.state.on(Screen::Play);
    for help in [false, true] {
        actions::update_settings(app.state, |settings| settings.engine_help_in_games = help);
        assert_eq!(actions::shows_engine_help(play), help);
    }
}

#[test]
fn added_fonts_are_offered_by_their_real_name() {
    let app = TestApp::open();
    let bytes = include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf");
    let family = super::take_font(bytes.to_vec()).expect("a font");
    assert_eq!(family, "JetBrains Mono");
    assert_eq!(super::take_font(b"no font".to_vec()), None);
    app.state.own_fonts.set(vec!["A font of mine".to_owned()]);
    let mut app = app;
    app.state.show_options.set(true);
    app.settle();
    let middle = floem::kurbo::Point::new(720.0, 450.0);
    app.scroll_to(middle, "Numbers and engine lines");
    app.click("JetBrains Mono");
    app.click("A font of mine");
    let chosen = app
        .state
        .settings
        .with_untracked(|settings| settings.mono_font.clone());
    assert_eq!(chosen, "A font of mine");
}
