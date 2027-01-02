//! Play before the first move: players, engine settings and Start.

use floem::prelude::*;
use floem::taffy::style::{Display, FlexWrap};

use crate::app_core::engine::{BundledEngineChoice, GameMode, PlayerConfig};
use crate::app_core::game_kind::GameKind;
use crate::app_core::hub::{self, CoinFlipState};
use crate::app_core::logic;
use crate::app_core::palette::Tone;
use crate::app_core::personality::Personality;
use crate::app_core::play_clock::PlayTime;
use crate::app_core::uci_process::ExternalEngineProtocol;

use super::super::actions;
use super::super::confirm::Confirm;
use super::super::likeness::{self, Likeness};
use super::super::modals;
use super::super::readiness::{self, Readiness};
use super::super::state::{AppHandles, AppState};
use super::super::theme;
use super::super::widgets;

pub fn play_setup(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let title = widgets::page_title(
        state,
        "New game",
        "Choose who plays and how long the engine may think.",
    )
    .style(move |s| s.max_width(state.page_width()));

    let panel = |view| {
        widgets::glass_card(state, view).style(move |s| {
            s.width(360.0)
                .min_width(280.0)
                .flex_grow(1.0f32)
                .max_width(state.page_width())
        })
    };
    let settings = Scroll::new(
        Stack::vertical()
            .children((
                title,
                game_resume_banner(state, handles.clone()),
                Stack::horizontal()
                    .children((
                        panel(game_setup(state, handles.clone()).into_any()),
                        widgets::only_when(
                            panel(engine_settings(state, handles.clone()).into_any()),
                            move || state.selected_mode.get() != GameMode::HumanVsHuman,
                        ),
                    ))
                    .style(move |s| {
                        s.width_full()
                            .max_width(state.page_width())
                            .column_gap(24.0)
                            .row_gap(16.0)
                            .flex_wrap(FlexWrap::Wrap)
                            .items_stretch()
                            .justify_start()
                    }),
            ))
            .style(move |s| {
                s.width_full()
                    .items_center()
                    .padding(state.page_margin())
                    .row_gap(24.0)
                    .min_width(0.0)
            }),
    )
    .style(|s| {
        widgets::scroll_gutter(s)
            .width_full()
            .flex_grow(1.0f32)
            .flex_basis(0.0)
            .min_height(0.0)
    });

    Stack::vertical()
        .children((settings, start_bar(state, handles)))
        .style(move |s| {
            s.size_full()
                .min_width(0.0)
                .min_height(0.0)
                .color(theme::rgba(pal().text_primary))
        })
}

/// Whether the engine of a side can play with the settings on this page.
fn readiness_line(state: AppState, white: bool) -> impl IntoView {
    let side = if white {
        types::Color::White
    } else {
        types::Color::Black
    };
    let found = move || readiness::of(state, side);
    Label::new(move || found().map_or_else(String::new, |found| found.text())).style(move |s| {
        let pal = theme::palette(state.theme());
        let found = found();
        let color = match &found {
            Some(Readiness::Failed(_)) => theme::tone(&pal, Tone::Failed),
            Some(Readiness::Ready(remarks)) if !remarks.is_empty() => {
                theme::tone(&pal, Tone::Paused)
            }
            _ => theme::rgba(pal.text_secondary),
        };
        s.font_size(12.0)
            .width_full()
            .min_width(0.0)
            .text_wrap()
            .color(color)
            .apply_if(found.is_none(), |s| s.display(Display::None))
    })
}

/// The next step stays in sight however long the settings above it are.
fn start_bar(state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::horizontal()
        .children((
            widgets::ghost_button(state, "Back to the game", move || {
                state.play_setup.set(false)
            })
            .style(move |s| {
                s.apply_if(state.board.game.with(Option::is_none), |s| {
                    s.display(Display::None)
                })
            }),
            widgets::primary_button(state, "Start game", move || {
                actions::ask_for_new_game(state, &handles)
            })
            .style(|s| s.min_width(220.0).height(48.0).font_size(16.0)),
            widgets::quiet(state, move || {
                if state.start_waits.get() {
                    "Checking the engines. The game starts by itself.".to_owned()
                } else {
                    state.start_problem.get()
                }
            })
            .style(move |s| {
                let silent = !state.start_waits.get() && state.start_problem.with(String::is_empty);
                s.max_width(420.0)
                    .apply_if(silent, |s| s.display(Display::None))
            }),
        ))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            s.width_full()
                .flex_shrink(0.0f32)
                .padding(12.0)
                .column_gap(12.0)
                .items_center()
                .justify_center()
                .background(theme::sheet(state.theme()))
                .border_top(1.0)
                .border_color(theme::rgba(pal.border))
        })
}

fn game_resume_banner(state: AppState, handles: AppHandles) -> impl IntoView {
    let name = move |player| {
        state.installed.with(|installed| {
            logic::player_name(&player, state.settings.get().own_name(), &installed.bundled)
        })
    };
    let words = Stack::vertical()
        .children((
            Label::new(move || {
                state
                    .game_resume_prompt
                    .get()
                    .map_or_else(String::new, |checkpoint| {
                        format!(
                            "Interrupted game · {} vs {} · {}",
                            name(checkpoint.parsed_white()),
                            name(checkpoint.parsed_black()),
                            logic::counted(checkpoint.moves.len(), "half-move")
                        )
                    })
            })
            .style(move |s| {
                s.font_size(14.0)
                    .font_bold()
                    .min_width(0.0)
                    .width_full()
                    .text_wrap()
            }),
            Label::new("Restore the saved position. The side to move will think again.").style(
                move |s| {
                    s.font_size(12.0)
                        .min_width(0.0)
                        .width_full()
                        .text_wrap()
                        .color(theme::rgba(theme::palette(state.theme()).text_secondary))
                },
            ),
        ))
        .style(|s| {
            s.row_gap(4.0)
                .min_width(240.0)
                .flex_basis(0.0)
                .flex_grow(1.0f32)
        });
    Stack::horizontal()
        .children((
            words,
            Stack::horizontal()
                .children((
                    widgets::ghost_button(state, "Resume game", {
                        let handles = handles.clone();
                        move || actions::resume_paused_game(state, &handles)
                    }),
                    widgets::ghost_button(state, "Discard", move || {
                        let played = state.game_resume_prompt.with_untracked(|game| {
                            game.as_ref().is_some_and(|game| !game.moves.is_empty())
                        });
                        if played {
                            state.confirm.set(Some(Confirm::DiscardGame));
                        } else {
                            actions::discard_paused_game(state);
                        }
                    }),
                ))
                .style(|s| s.column_gap(8.0).flex_wrap(FlexWrap::Wrap)),
        ))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let s = s
                .width_full()
                .max_width(state.page_width())
                .gap(16.0)
                .flex_wrap(FlexWrap::Wrap)
                .items_center()
                .padding_horiz(18.0)
                .padding_vert(14.0)
                .border_radius(12.0)
                .border(1.0)
                .border_color(theme::rgba(pal.tone(Tone::Paused)))
                .background(theme::rgba(pal.panel));
            if state.game_resume_prompt.get().is_some() {
                s
            } else {
                s.display(Display::None)
            }
        })
}

fn game_setup(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            widgets::section_label("Players", pal),
            mode_keys(state),
            player_column(state, &handles, true),
            player_column(state, &handles, false),
            coin_flip_row(state),
            game_rows(state),
            widgets::picker_row(
                state,
                "Time for each player",
                move || state.settings.with(|settings| settings.play_time),
                PlayTime::ALL,
                move |time| actions::update_settings(state, |settings| settings.play_time = time),
            ),
        ))
        .style(|s| s.width_full().row_gap(10.0).min_width(0.0))
}

/// The rules of the game, with what is different from chess.
fn game_rows(state: AppState) -> impl IntoView {
    let kind = move || state.game_kind.get();
    let number = state.chess960_number;
    Stack::vertical()
        .children((
            widgets::picker_row(state, "Game", kind, GameKind::ALL, move |kind| {
                state.game_kind.set(kind);
            }),
            widgets::only_when(
                widgets::quiet(state, move || kind().about().to_owned()),
                move || kind() != GameKind::default(),
            ),
            widgets::only_when(
                Stack::vertical()
                    .children((
                        widgets::text_row(state, "Position", number),
                        widgets::quiet(state, || {
                            "A number from 0 to 959, or nothing for any of them.".to_owned()
                        }),
                    ))
                    .style(|s| s.width_full().row_gap(6.0)),
                move || kind() == GameKind::Chess960,
            ),
        ))
        .style(|s| s.width_full().row_gap(6.0).min_width(0.0))
}

/// Who sits at the board, as three keys side by side.
fn mode_keys(state: AppState) -> impl IntoView {
    let keys = GameMode::ALL.map(|mode| {
        Button::new()
            .children(Label::new(mode.to_string()))
            .on_click(move |_| actions::select_mode(state, mode))
            .style(move |s| {
                let pal = theme::palette(state.theme());
                widgets::tab(s, pal, state.selected_mode.get() == mode)
                    .height(34.0)
                    .flex_shrink(0.0f32)
                    .flex_grow(1.0f32)
            })
    });
    Stack::horizontal().children(keys).style(|s| {
        s.width_full()
            .min_width(0.0)
            .gap(6.0)
            .flex_wrap(FlexWrap::Wrap)
    })
}

fn engine_settings(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            widgets::section_label("Engine settings", pal),
            modals::engine_rows(state),
            Label::new(move || {
                state
                    .engine_cfg
                    .get()
                    .eval_file
                    .as_ref()
                    .and_then(|path| std::path::Path::new(path).file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "The network that the engine comes with".to_owned())
            })
            .style(move |s| s.font_size(12.0).color(theme::rgba(pal().text_secondary))),
            Stack::horizontal()
                .children((
                    widgets::ghost_button(state, "Choose a network…", {
                        let handles = handles.clone();
                        move || actions::pick_eval_file(state, &handles)
                    }),
                    widgets::ghost_button(state, "Use the engine’s own", move || {
                        actions::clear_eval_file(state)
                    }),
                ))
                .style(|s| s.column_gap(8.0).flex_wrap(FlexWrap::Wrap)),
        ))
        .style(|s| s.width_full().row_gap(8.0).min_width(0.0))
}

fn coin_flip_row(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::new().children(move || {
        if !matches!(state.selected_mode.get(), GameMode::HumanVsEngine) {
            return Empty::new().into_any();
        }
        match state.coin_flip.get() {
            CoinFlipState::Idle => {
                widgets::ghost_button(state, "Toss a coin for the colour", move || {
                    actions::start_coin_flip(state)
                })
                .into_any()
            }
            CoinFlipState::Flipping => Label::new("Flipping…")
                .style(move |s| s.font_size(13.0).color(theme::rgba(pal().text_secondary)))
                .into_any(),
            CoinFlipState::Done { heads } => {
                let text = if heads {
                    "You play White."
                } else {
                    "You play Black."
                };
                Label::new(text)
                    .style(move |s| {
                        s.font_size(14.0)
                            .font_bold()
                            .color(theme::rgba(pal().text_primary))
                    })
                    .into_any()
            }
        }
    })
}

/// The ways Ateed can play, for a side that it plays.
fn personality_keys(state: AppState, white: bool) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let player = state.next_player(white);
    let chosen = move || player.with(PlayerConfig::personality);
    let keys = Personality::ALL.map(|one| {
        let about = Label::new(one.about()).style(move |s| {
            s.font_size(11.0)
                .text_ellipsis()
                .min_width(0.0)
                .color(theme::rgba(pal().text_secondary))
        });
        let name = Label::new(one.name()).style(|s| s.font_size(13.0));
        Button::new()
            .children(
                Stack::horizontal()
                    .children((
                        widgets::avatar(move || Some(Likeness::Personality(one)), 40.0),
                        Stack::vertical()
                            .children((name, about))
                            .style(|s| s.row_gap(2.0).items_start().min_width(0.0)),
                    ))
                    .style(|s| {
                        s.column_gap(10.0)
                            .items_center()
                            .min_width(0.0)
                            .width_full()
                    }),
            )
            .on_click(move |_| {
                player.update(|player| {
                    if let PlayerConfig::External { personality, .. } = player {
                        *personality = one;
                    }
                });
            })
            .style(move |s| {
                widgets::tab(s, pal(), chosen() == Some(one))
                    .height(58.0)
                    .padding_horiz(8.0)
                    .min_width(216.0)
                    .flex_basis(0.0)
                    .flex_grow(1.0f32)
                    .justify_start()
            })
    });
    Stack::horizontal().children(keys).style(move |s| {
        s.width_full()
            .min_width(0.0)
            .gap(8.0)
            .flex_wrap(FlexWrap::Wrap)
            .apply_if(chosen().is_none(), |s| s.display(Display::None))
    })
}

fn player_column(state: AppState, handles: &AppHandles, white: bool) -> impl IntoView + use<> {
    let pal = move || theme::palette(state.theme());
    // The personalities of Ateed stand below with their pictures.
    let face = Memo::new(move |_| {
        let PlayerConfig::External { path, .. } = state.next_player(white).get() else {
            return None;
        };
        let name = std::path::Path::new(&path).file_stem()?.to_string_lossy();
        likeness::face(state, &name).filter(|face| !matches!(face, Likeness::Personality(_)))
    });
    // How a bot will play, which the clock of the game decides.
    let manner = Memo::new(move |_| {
        let PlayerConfig::External { path, .. } = state.next_player(white).get() else {
            return None;
        };
        let speed = state.settings.with(|settings| settings.play_time).speed()?;
        state.likeness.known.with(|all| {
            let bot = all
                .iter()
                .find(|bot| bot.path() == std::path::Path::new(&path))?;
            Some(bot.in_a_game_of(speed))
        })
    });
    Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    widgets::side_stone(state, white),
                    widgets::avatar(move || face.get(), 40.0),
                    Stack::vertical()
                        .children((
                            Label::new(if white { "White" } else { "Black" }).style(move |s| {
                                s.font_size(11.0).color(theme::rgba(pal().text_secondary))
                            }),
                            Label::new(move || {
                                let settings = state.settings.get();
                                let person = match state.selected_mode.get() {
                                    GameMode::HumanVsHuman => "A person at this computer",
                                    _ => settings.own_name(),
                                };
                                let player = state.next_player(white);
                                state.installed.with(|installed| {
                                    logic::player_name(&player.get(), person, &installed.bundled)
                                })
                            })
                            .style(move |s| {
                                s.font_size(13.0).color(theme::rgba(pal().text_primary))
                            }),
                        ))
                        .style(|s| s.row_gap(2.0).min_width(0.0)),
                ))
                .style(|s| s.column_gap(10.0).items_center().width_full()),
            Stack::new().children({
                let handles = handles.clone();
                move || {
                    if !hub::engine_picker_visible(state.selected_mode.get(), white) {
                        return Empty::new().into_any();
                    }
                    let installed = state.installed.get();
                    let choices: Vec<BundledEngineChoice> = installed
                        .engines
                        .iter()
                        .enumerate()
                        .map(|(index, engine)| BundledEngineChoice {
                            index,
                            label: engine.name.clone(),
                        })
                        .collect();
                    if choices.is_empty() {
                        return Label::new("No chess engines were found on this computer.")
                            .style(move |s| {
                                s.font_size(12.0)
                                    .min_width(0.0)
                                    .text_wrap()
                                    .color(theme::rgba(pal().text_secondary))
                            })
                            .into_any();
                    }
                    let list = choices.clone();
                    let handles = handles.clone();
                    Stack::vertical()
                        .children((
                            widgets::picker(
                                state,
                                {
                                    let installed = installed.clone();
                                    move || {
                                        let player = state.next_player(white).get();
                                        let PlayerConfig::External { path, .. } = &player else {
                                            return choices.first().cloned().unwrap_or(
                                                BundledEngineChoice {
                                                    index: 0,
                                                    label: "Engine".into(),
                                                },
                                            );
                                        };
                                        installed
                                            .engines
                                            .iter()
                                            .position(|engine| engine.path == *path)
                                            .and_then(|index| choices.get(index).cloned())
                                            .unwrap_or_else(|| BundledEngineChoice {
                                                index: choices.len(),
                                                label: logic::player_name(&player, "", &[]),
                                            })
                                    }
                                },
                                list,
                                {
                                    let installed = installed.clone();
                                    move |choice: BundledEngineChoice| {
                                        if let Some(engine) = installed.engines.get(choice.index) {
                                            let player = PlayerConfig::engine(
                                                engine.path.to_string_lossy().into_owned(),
                                                ExternalEngineProtocol::Uci,
                                            );
                                            state.next_player(white).set(player);
                                        }
                                    }
                                },
                            ),
                            readiness_line(state, white),
                            widgets::only_when(
                                widgets::quiet(state, move || manner.get().unwrap_or_default()),
                                move || manner.with(Option::is_some),
                            ),
                            personality_keys(state, white),
                            Stack::horizontal()
                                .children((
                                    widgets::ghost_button(state, "Add a UCI engine…", {
                                        let handles = handles.clone();
                                        move || {
                                            actions::pick_external_engine(
                                                state,
                                                &handles,
                                                white,
                                                ExternalEngineProtocol::Uci,
                                            );
                                        }
                                    }),
                                    widgets::ghost_button(state, "Add an XBoard engine…", {
                                        let handles = handles.clone();
                                        move || {
                                            actions::pick_external_engine(
                                                state,
                                                &handles,
                                                white,
                                                ExternalEngineProtocol::Xboard,
                                            );
                                        }
                                    }),
                                ))
                                .style(|s| s.column_gap(8.0).flex_wrap(FlexWrap::Wrap)),
                        ))
                        .style(|s| s.width_full().row_gap(8.0))
                        .into_any()
                }
            }),
        ))
        .style(|s| s.width_full().row_gap(8.0).min_width(0.0))
}
