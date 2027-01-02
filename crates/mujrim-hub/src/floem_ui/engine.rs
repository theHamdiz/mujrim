//! Live engine search that streams SearchInfo into ArcRwSignal telemetry.

use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use floem::prelude::{SignalGet, SignalUpdate, SignalWith, Timer};
use floem::reactive::ArcRwSignal;
use mujrim_protocols::SearchInfo;
use types::Move;

use crate::app_core::audio::SfxKind;
use crate::app_core::engine::{EngineConfig, PlayerConfig, TelemetrySnapshot};
use crate::app_core::game::GameState;
use crate::app_core::match_controller::{self, FinishOutcome, MatchAction, MatchSnapshot};
use crate::app_core::motion::{Motion, MoveSlide, Running};
use crate::app_core::settings::Screen;
use crate::app_core::tournament_live::now_unix_ms;
use crate::app_core::uci_process::{self, Allowance, MoveQuery};

use super::actions;
use super::frames;
use super::music;
use super::state::{AppHandles, AppState};

type EngineSearchOutcome =
    Result<(Move, String, Option<(types::Square, types::Square)>, bool), String>;

pub fn maybe_start_engine_turn(state: AppState, handles: &AppHandles) {
    if state.board.screen != Screen::Play {
        return;
    }
    actions::return_to_end(state);
    let Some(game) = state.board.game.get_untracked() else {
        return;
    };
    let snap = MatchSnapshot::from_game(
        state.game_generation.get_untracked(),
        state.searching.get_untracked(),
        state.engine_retries.get_untracked(),
        &game,
        &state.board.white_player.get_untracked(),
        &state.board.black_player.get_untracked(),
    );
    if match_controller::next_action(&snap) != MatchAction::Think {
        return;
    }
    let player = match game.board.side_to_move {
        types::Color::White => state.board.white_player.get_untracked(),
        types::Color::Black => state.board.black_player.get_untracked(),
    };
    start_search(state, handles, player, game);
}

fn schedule_next_turn(state: AppState, handles: AppHandles) {
    Timer::after(Duration::from_millis(0), move || {
        maybe_start_engine_turn(state, &handles);
    });
}

fn start_search(state: AppState, handles: &AppHandles, player: PlayerConfig, game: GameState) {
    let mut searching = state.searching.get_untracked();
    match_controller::begin_search(&mut searching);
    state.searching.set(searching);
    let generation = state.game_generation.get_untracked();
    let cfg = state.engine_cfg.get_untracked();
    actions::run_clock(state);
    let telemetry = handles.telemetry(state).clone();
    telemetry.set(TelemetrySnapshot::from_label("searching…"));

    #[cfg(feature = "book")]
    if cfg.use_book
        && let Some(book) = handles.book.as_ref()
        && let Some(book_move) = book.probe(&game.board)
    {
        let legal = game.board.clone().generate_legal_moves();
        if legal
            .iter()
            .any(|mv| mv.from == book_move.from && mv.to == book_move.to)
        {
            finish_move(
                state,
                handles.clone(),
                generation,
                Ok((book_move, "Book move".to_owned(), None, false)),
            );
            return;
        }
    }

    let handles_done = handles.clone();
    let on_done = handles
        .ui_scope
        .create_sender(move |result| finish_move(state, handles_done, generation, result));
    let board = game.board.clone();
    let played = game_so_far(state, &board);
    let found = Arc::<Mutex<Option<TelemetrySnapshot>>>::default();
    follow_search(telemetry, Arc::downgrade(&found));
    let clock = state.play_clock.get_untracked();
    let time = clock.map_or_else(
        || Allowance::Move(Duration::from_secs(cfg.time_per_move.max(1) as u64)),
        |clock| Allowance::Clock(clock.limit(board.side_to_move, now_unix_ms())),
    );
    std::thread::Builder::new()
        .name("mujrim-hub-engine".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            types::init();
            let end = search_side(&board, &player, &cfg, &played, time, &found);
            // The window shows the end of the search from here on.
            drop(found);
            on_done(end);
        })
        .expect("engine thread");
}

/// Where the game began and what was played since. Just the position if the two do not fit.
fn game_so_far(state: AppState, board: &types::Board) -> (String, Vec<String>) {
    let begin = state.board.initial_fen.get_untracked();
    let moves = state.board.move_log.get_untracked();
    let now = board.to_fen();
    let fits = crate::app_core::logic::replay_study_game(&begin, &moves)
        .is_ok_and(|game| game.board.to_fen() == now);
    if fits {
        (begin, moves)
    } else {
        (now, Vec::new())
    }
}

/// How often the window shows what an engine in a game has found.
const LOOK_EVERY: Duration = Duration::from_millis(150);

/// Shows the newest line of a search again and again, until the search lets go of it.
fn follow_search(
    shown: ArcRwSignal<TelemetrySnapshot>,
    found: Weak<Mutex<Option<TelemetrySnapshot>>>,
) {
    Timer::after(LOOK_EVERY, move || {
        let Some(newest) = found.upgrade() else {
            return;
        };
        let newest = newest.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(newest) = newest {
            shown.set(newest);
        }
        follow_search(shown, found);
    });
}

fn search_side(
    board: &types::Board,
    player: &PlayerConfig,
    cfg: &EngineConfig,
    (fen, moves): &(String, Vec<String>),
    time: Allowance,
    found: &Mutex<Option<TelemetrySnapshot>>,
) -> EngineSearchOutcome {
    let setup = cfg.setup_for(player, board.side_to_move)?;
    let query = MoveQuery {
        fen: fen.clone(),
        moves: moves.clone(),
        depth: cfg.depth_limit(),
        time,
        ponder: cfg.ponder,
    };
    let protocol = setup.protocol;
    let info = uci_process::query_best_move(&setup, &query, |snapshot: &SearchInfo| {
        let now = TelemetrySnapshot::from_search_info(snapshot, &protocol.to_string());
        *found.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
    })?;
    let find = |board: &types::Board, uci: &str| {
        let moves = board.clone().generate_legal_moves();
        moves.iter().find(|mv| mv.to_uci() == uci).copied()
    };
    let mv = find(board, &info.best_move)
        .ok_or_else(|| format!("{protocol} returned illegal move '{}'", info.best_move))?;
    let ponder = info.ponder_move.as_deref().and_then(|uci| {
        let mut predicted = board.clone();
        predicted.make_move(mv);
        find(&predicted, uci).map(|mv| (mv.from, mv.to))
    });
    Ok((
        mv,
        format!("{protocol} {}", info.telemetry()),
        ponder,
        info.ponder_hit,
    ))
}

fn played(state: AppState, mv: Move) -> String {
    let san = state.board.game.with_untracked(|game| {
        game.as_ref().map_or_else(
            || mv.to_uci(),
            |game| mujrim_study::pgn::uci_to_san(&game.board, &mv.to_uci()),
        )
    });
    let white = state.board.game.with_untracked(|game| {
        game.as_ref()
            .is_some_and(|game| game.board.side_to_move == types::Color::White)
    });
    let name = state.board.info.with_untracked(|info| {
        info.as_ref()
            .map(|info| if white { &info.white } else { &info.black }.clone())
    });
    format!("{} played {san}.", name.as_deref().unwrap_or("The engine"))
}

fn finish_move(state: AppState, handles: AppHandles, generation: u64, result: EngineSearchOutcome) {
    let mut searching = state.searching.get_untracked();
    let mut retries = state.engine_retries.get_untracked();
    let live = state.game_generation.get_untracked();
    let ok = result.is_ok();
    let outcome =
        match_controller::finish_search(generation, live, &mut searching, &mut retries, ok);
    state.searching.set(searching);
    state.engine_retries.set(retries);
    match (outcome, result) {
        (FinishOutcome::Stale, _) => {}
        (FinishOutcome::Applied, Ok((mv, info, ponder, hit))) => {
            handles
                .telemetry(state)
                .set(TelemetrySnapshot::from_label(info));
            // The status line stands under every board, so it says nothing about the score.
            state.board.status.set(played(state, mv));
            let captured = state.board.game.with_untracked(|game| {
                game.as_ref()
                    .is_some_and(|gs| crate::app_core::logic::takes(&gs.board, mv))
            });
            let (gives_check, is_mate) = {
                let mut predicted = state
                    .board
                    .game
                    .with_untracked(|game| game.as_ref().map(|gs| gs.board.clone()));
                if let Some(board) = predicted.as_mut() {
                    board.make_move(mv);
                    (
                        board.is_in_check(board.side_to_move),
                        crate::app_core::logic::is_won(board),
                    )
                } else {
                    (false, false)
                }
            };
            let kind = if is_mate {
                SfxKind::Checkmate
            } else {
                SfxKind::from_move(mv, captured, gives_check)
            };
            music::play_sound(state, &handles, kind);
            actions::apply_engine_move(state, &handles, mv, ponder);
            if match_controller::should_cancel_ponder(state.engine_cfg.get_untracked().ponder, hit)
            {
                uci_process::cancel_all_pondering();
            }
            schedule_next_turn(state, handles);
        }
        (FinishOutcome::Retry, Err(error)) => {
            state
                .board
                .status
                .set(format!("Engine failed: {error} — retrying…"));
            schedule_next_turn(state, handles);
        }
        (FinishOutcome::Failed, Err(error)) => state.board.status.set(error),
        _ => {}
    }
}

/// Shows a move that was made, and says how long that takes.
pub fn begin_slide(state: AppState, slide: Option<MoveSlide>) -> Duration {
    match slide {
        Some(slide) => begin_motion(state, Motion::Move(slide)),
        None => {
            state.board.motion_number.update(|number| *number += 1);
            state.board.motions.update(Vec::clear);
            Duration::ZERO
        }
    }
}

/// Shows something that moves on the board, and says how long that takes.
pub fn begin_motion(state: AppState, motion: Motion) -> Duration {
    let board = state.board;
    let manner = state.manner();
    let lasts = motion.lasts(manner);
    let beside = motion.is_beside();
    let kind = std::mem::discriminant(&motion);
    let stood_still = board.motions.with_untracked(Vec::is_empty);
    board.motion_number.update(|number| *number += 1);
    board.motions.update(|all| {
        all.retain_mut(|running| match &running.motion {
            other if other.is_beside() => beside && std::mem::discriminant(other) != kind,
            _ if beside => true,
            // A captured piece goes on falling while the next one moves.
            Motion::Move(slide) if slide.taken.is_some() => {
                running.past = true;
                slide.moment(manner, running.millis).gone < 1.0
            }
            _ => false,
        });
        if lasts > 0.0 {
            all.push(Running {
                motion,
                millis: 0.0,
                past: false,
            });
        }
    });
    if stood_still && lasts > 0.0 {
        // The frames of motions that were ended early stops when it sees another number.
        let ticker = board.motion_number.get_untracked();
        board.motion_ticker.set(ticker);
        run_motions(state, ticker);
    }
    Duration::from_millis(lasts as u64)
}

fn run_motions(state: AppState, ticker: u64) {
    let motions = state.board.motions;
    frames::each(move |passed| {
        let replaced = state.board.motion_ticker.get_untracked() != ticker;
        if replaced || motions.with_untracked(Vec::is_empty) {
            return false;
        }
        let manner = state.manner();
        let passed = passed.as_secs_f64() * 1_000.0;
        motions.update(|all| {
            all.retain_mut(|running| {
                running.millis += passed;
                running.millis < running.motion.lasts(manner)
            });
        });
        !motions.with_untracked(Vec::is_empty)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use mujrim_protocols::SearchInfo;

    #[test]
    fn a_reply_names_the_move_and_not_the_score() {
        use crate::floem_ui::harness::TestApp;
        let mut app = TestApp::open();
        app.start_unchecked();
        app.play("e2e4");
        let play = app.state.on(Screen::Play);
        let name = play
            .board
            .info
            .with_untracked(|info| info.as_ref().map(|info| info.black.clone()))
            .expect("the players");
        // What the engine that is not there has to say comes at any time, and is no longer asked for.
        play.game_generation.update(|number| *number += 1);
        play.searching.set(true);
        let reply = Move::from_uci("g8f6").expect("a move");
        let info = "UCI depth 9/12 | score 31 cp".to_owned();
        finish_move(
            play,
            app.handles.clone(),
            play.game_generation.get_untracked(),
            Ok((reply, info.clone(), None, false)),
        );
        app.settle();
        assert_eq!(play.board.move_log.get_untracked(), ["e2e4", "g8f6"]);
        assert!(app.shows(&format!("{name} played Nf6.")));
        assert!(!app.shows(&info));
        app.click("Show what the engine thinks");
        assert!(app.shows(&info));
    }

    #[test]
    fn streaming_reducer_keeps_pv_and_hashfull() {
        let info = SearchInfo {
            depth: 9,
            hashfull: 400,
            best_move: "g1f3".into(),
            pv: vec!["g1f3".into(), "b8c6".into()],
            ..SearchInfo::default()
        };
        let snap = TelemetrySnapshot::from_search_info(&info, "UCI");
        assert_eq!(snap.hashfull, 400);
        assert_eq!(snap.pv.len(), 2);
        assert!(snap.label.contains("g1f3"));
    }

    #[test]
    fn the_newest_line_is_shown_until_the_search_ends() {
        use crate::floem_ui::harness::TestApp;
        let mut app = TestApp::open();
        let shown = ArcRwSignal::new(TelemetrySnapshot::default());
        let found = Arc::<Mutex<Option<TelemetrySnapshot>>>::default();
        follow_search(shown.clone(), Arc::downgrade(&found));
        for depth in 1..=5 {
            let line = TelemetrySnapshot {
                depth,
                ..TelemetrySnapshot::default()
            };
            *found.lock().expect("a line") = Some(line);
        }
        assert_eq!(shown.get_untracked().depth, 0);
        app.window.advance_clock(LOOK_EVERY);
        assert_eq!(shown.get_untracked().depth, 5);
        assert!(found.lock().expect("a line").is_none());
        drop(found);
        app.window.advance_clock(LOOK_EVERY);
        assert_eq!(shown.get_untracked().depth, 5);
    }

    #[cfg(unix)]
    #[test]
    fn two_engines_answer_each_other_until_the_game_ends() {
        use crate::app_core::engine::GameMode;
        use crate::app_core::storage::test_support::{KNIGHTS, engine};
        use crate::app_core::uci_process::ExternalEngineProtocol;
        use crate::floem_ui::harness::TestApp;
        let path = engine("knights", KNIGHTS).to_string_lossy().into_owned();
        let mut app = TestApp::open();
        let state = app.state.on(Screen::Play);
        let player = PlayerConfig::engine(path, ExternalEngineProtocol::Uci);
        state.selected_mode.set(GameMode::EngineVsEngine);
        state.next_player(true).set(player.clone());
        state.next_player(false).set(player);
        app.click("Start game");
        for _ in 0..1_000 {
            app.settle();
            let over = |game: &Option<GameState>| game.as_ref().is_some_and(|game| game.game_over);
            if state.board.game.with_untracked(over) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let moves = state.board.move_log.get_untracked();
        assert!(
            moves.starts_with(&["g1f3", "g8f6", "f3g1", "f6g8"].map(str::to_owned)),
            "{moves:?}"
        );
        assert!(app.shows("1/2-1/2"), "{:?}", app.texts());
    }

    #[cfg(unix)]
    #[test]
    fn two_personalities_of_ateed_meet_and_each_is_told_its_own() {
        use crate::app_core::engine::GameMode;
        use crate::app_core::storage::{data_dir, test_support::engine};
        use crate::app_core::uci_process::ExternalEngineProtocol;
        use crate::floem_ui::harness::TestApp;
        let heard = data_dir().join("heard");
        let knights = format!(
            r#"n=0
while read -r line; do case "$line" in
uci) echo "id name Ateed"
echo "option name Personality type combo default Ateed var Ateed var Jinn var Salam"; echo uciok;;
setoption*Personality*) echo "$line" >> "{}";;
isready) echo readyok;; quit) exit;;
position*moves*) set -- ${{line#*moves }}; n=$#;; position*) n=0;;
go*) case $((n % 4)) in 0) m=g1f3;; 1) m=g8f6;; 2) m=f3g1;; *) m=f6g8;; esac
echo "info depth 3 score cp 12 nodes 9 nps 900 pv $m"; echo "bestmove $m";;
esac; done"#,
            heard.display()
        );
        let path = engine("mujrim-ateed", &knights);
        let mut app = TestApp::open();
        let state = app.state.on(Screen::Play);
        state.selected_mode.set(GameMode::EngineVsEngine);
        let player = PlayerConfig::engine(path.to_string_lossy(), ExternalEngineProtocol::Uci);
        state.next_player(true).set(PlayerConfig::Human);
        state.next_player(false).set(player.clone());
        app.settle();
        app.click("Jinn");
        assert!(app.shows("Jinn (Mujrim Ateed)"), "{:?}", app.texts());
        state.next_player(true).set(player);
        app.settle();
        let first = app.find_all("Salam")[0];
        app.click_at(first);
        assert!(app.shows("Salam (Mujrim Ateed)"), "{:?}", app.texts());
        app.click("Start game");
        for _ in 0..1_000 {
            app.settle();
            if state.board.move_log.with_untracked(Vec::len) >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let heard = std::fs::read_to_string(heard).expect("options were sent");
        for name in ["Salam", "Jinn"] {
            let line = format!("setoption name Personality value {name}");
            assert!(heard.contains(&line), "{heard}");
        }
    }
}
