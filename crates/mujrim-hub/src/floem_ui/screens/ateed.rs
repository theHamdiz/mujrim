//! The page for positions of one's own.

use std::path::PathBuf;

use floem::prelude::*;
use floem::taffy::style::{Display, FlexWrap};

use mujrim_study::database::StudyDatabase;

use crate::app_core::ateed_studio::{
    AteedCliCommand, AteedJobKind, AteedSourceKind, CliProcessSignal, catalog_draft, cli_args,
    datagen_batch_size, datagen_pause_ready, dataset_format_for_path, ensure_local_source,
    event_games, field_help, index_event_games, local_mix, migrate_legacy_datagen_files,
    monitor_from_progress, new_dataset_path, parse_count, plan_job, resolve_datagen_output,
    rewrite_datagen_command, run_mujrim_cli, signal_live_cli, validate_source,
    validate_weighted_source, writable_nnue_directory,
};
use crate::app_core::layout;
use crate::app_core::palette::Tone;
use crate::app_core::training::count_text;

use super::super::state::{AppHandles, AppState, refresh_ateed_cli};
use super::super::theme;
use super::super::widgets;

fn unfinished_step(state: AppState, handles: AppHandles) -> impl IntoView {
    let prompt = state.ateed.resume_prompt;
    offer(
        state,
        move || prompt.with(|job| job.as_ref().map(|job| job.summary.clone())),
        "It can go on where it stopped.",
        (
            widgets::ghost_button(state, "Drop it", move || discard_ateed_job(state)),
            widgets::ghost_button(state, "Go on", move || resume_ateed_job(state, &handles)),
        ),
    )
}

fn new_event_games(state: AppState, handles: AppHandles) -> impl IntoView {
    let prompt = state.ateed.index_prompt;
    offer(
        state,
        move || prompt.with(|found| found.as_ref().map(|found| found.summary.clone())),
        "Adding them keeps every position once.",
        (
            widgets::ghost_button(state, "Later", move || prompt.set(None)),
            widgets::ghost_button(state, "Add the games", move || {
                add_event_games(state, &handles)
            }),
        ),
    )
}

/// Something that can be done now, until it is done or put off.
fn offer(
    state: AppState,
    what: impl Fn() -> Option<String> + Copy + 'static,
    about: &'static str,
    buttons: impl IntoViewIter + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    widgets::card(
        state,
        Stack::vertical().children((
            Label::new(move || what().unwrap_or_default())
                .style(|s| s.font_size(14.0).font_bold().min_width(0.0).text_wrap()),
            widgets::body_copy(about, pal),
            Stack::horizontal()
                .children(buttons)
                .style(|s| s.column_gap(8.0).row_gap(8.0).flex_wrap(FlexWrap::Wrap)),
        )),
    )
    .style(move |s| {
        s.apply_if(what().is_none() || state.ateed.running.get(), |s| {
            s.display(Display::None)
        })
    })
}

fn resume_ateed_job(state: AppState, handles: &AppHandles) {
    let Some(job) = state.ateed.resume_prompt.get_untracked() else {
        return;
    };
    if state.ateed.running.get_untracked() {
        push_log(state, "Another step is still running.");
        return;
    }
    state.ateed.running.set(true);
    state.ateed.progress.set(0.0);
    forget_figures(state, None);
    push_log(state, &job.summary);
    spawn_cli(
        state,
        handles,
        rewrite_datagen_command(job.command),
        "Done.".to_owned(),
    );
}

fn discard_ateed_job(state: AppState) {
    state.ateed.resume_prompt.set(None);
    crate::app_core::ateed_resume::ActiveAteedJob::clear();
    push_log(state, "The unfinished step was dropped.");
}

fn add_event_games(state: AppState, handles: &AppHandles) {
    state.ateed.index_prompt.set(None);
    push_log(state, "Adding the games of your events…");
    let add = |library: &mut StudyDatabase| {
        index_event_games(&event_games(library)?, &writable_nnue_directory())
    };
    handles.library(add, move |added| match added {
        Ok((dataset, summary)) => {
            state
                .ateed
                .sources
                .update(|sources| ensure_local_source(sources, &dataset));
            push_log(state, &summary);
        }
        Err(error) => push_log(state, &error),
    });
}

/// Collects, converts, mixes and plays positions with the `mujrim train` program.
pub fn own_positions(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let half = |s: floem::style::Style| s.flex_grow(1.0f32).flex_basis(320.0).min_width(0.0);
    super::develop::page(
        state,
        Stack::vertical().children((
            widgets::card(
                state,
                Stack::vertical()
                    .children((
                        widgets::heading("Positions of your own", 20.0),
                        widgets::body_copy(
                            "Collect positions from files, from the internet, from your events \
                             and from self-play. They are kept as text with a score and a result. \
                             Training runs read the downloaded stages under Training data, not \
                             these files.",
                            pal,
                        ),
                        Label::new(move || {
                            if state.ateed.cli_available.get() {
                                format!("Uses {}", state.ateed.cli_path.get())
                            } else {
                                "These steps need the program mujrim, which was not found. Put \
                                 it into engines/mujrim beside the app, then look again."
                                    .to_owned()
                            }
                        })
                        .style(move |s| {
                            s.font_size(12.0)
                                .min_width(0.0)
                                .width_full()
                                .text_wrap()
                                .color(theme::rgba(pal().text_secondary))
                        }),
                        widgets::ghost_button(state, "Look again", move || {
                            refresh_ateed_cli(state);
                        })
                        .style(move |s| {
                            s.apply_if(state.ateed.cli_available.get(), |s| {
                                s.display(Display::None)
                            })
                        }),
                    ))
                    .style(|s| s.items_start()),
            ),
            unfinished_step(state, handles.clone()),
            new_event_games(state, handles.clone()),
            widgets::card(state, status_panel(state)),
            Stack::horizontal()
                .children((
                    widgets::card(state, sources_panel(state, handles.clone())).style(half),
                    widgets::card(state, datagen_panel(state, handles)).style(half),
                ))
                .style(|s| {
                    s.width_full()
                        .column_gap(16.0)
                        .row_gap(16.0)
                        .items_start()
                        .flex_wrap(FlexWrap::Wrap)
                }),
        )),
    )
}

fn sources_panel(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            widgets::section_label("Files and downloads", pal),
            widgets::body_copy(field_help("source"), pal),
            explained_field(state, "Collected in", "dataset", state.ateed.data_path),
            Stack::horizontal()
                .children((
                    catalog_chip(state, "stockfish-plain", "Stockfish"),
                    catalog_chip(state, "lc0-training", "Lc0"),
                    catalog_chip(state, "selfplay-gz", "Self-play"),
                ))
                .style(|s| s.column_gap(8.0).flex_wrap(FlexWrap::Wrap)),
            Stack::horizontal()
                .children((
                    source_kind_chip(state, "http", "Download"),
                    source_kind_chip(state, "local", "File here"),
                ))
                .style(|s| s.column_gap(8.0).flex_wrap(FlexWrap::Wrap)),
            source_value_field(state),
            explained_field(state, "Share in the mix", "mix", state.ateed.source_weight),
            Stack::horizontal()
                .children((
                    widgets::ghost_button(state, "Add source", move || add_source(state)),
                    widgets::ghost_button_when(state, "Fetch", move || cli_ready(state), {
                        let handles = handles.clone();
                        move || start_fetch(state, &handles)
                    }),
                    widgets::ghost_button_when(state, "Convert", move || cli_ready(state), {
                        let handles = handles.clone();
                        move || start_decode(state, &handles)
                    }),
                    widgets::ghost_button_when(state, "Mix", move || cli_ready(state), {
                        let handles = handles.clone();
                        move || start_merge(state, &handles)
                    }),
                    widgets::ghost_button(state, "Clear", move || {
                        state.ateed.sources.set(Vec::new());
                        push_log(state, "The list is empty.");
                    }),
                ))
                .style(|s| s.column_gap(8.0).flex_wrap(FlexWrap::Wrap)),
            widgets::capped_scroll(
                Label::new(move || {
                    let sources = state.ateed.sources.get();
                    if sources.is_empty() {
                        "Nothing added yet.".to_owned()
                    } else {
                        sources
                            .iter()
                            .map(|source| {
                                format!(
                                    "{} · {} · share {}",
                                    source.kind.label(),
                                    source.value,
                                    source.weight
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                })
                .style(move |s| {
                    s.font_size(12.0)
                        .color(theme::rgba(pal().text_secondary))
                        .min_width(0.0)
                        .width_full()
                        .text_wrap()
                }),
                layout::LIST_SCROLL_PX,
            ),
        ))
        .style(|s| s.row_gap(10.0).width_full())
}

fn status_panel(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            widgets::section_label("Messages", pal),
            Label::new(move || {
                let lines = state.ateed.log.get();
                if lines.is_empty() {
                    "Nothing has been done yet.".to_owned()
                } else {
                    lines
                        .iter()
                        .rev()
                        .take(8)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            })
            .style(move |s| {
                s.font_size(12.0)
                    .font_family(state.numbers_font())
                    .color(theme::rgba(pal().text_secondary))
                    .min_width(0.0)
                    .width_full()
                    .text_wrap()
            }),
        ))
        .style(|s| s.row_gap(10.0).width_full())
}

fn datagen_panel(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            widgets::section_label("Self-play", pal),
            widgets::body_copy(field_help("datagen_when"), pal),
            explained_field(
                state,
                "Positions to add",
                "positions",
                state.ateed.batch_positions,
            ),
            explained_field(state, "Search depth", "depth", state.ateed.batch_depth),
            Stack::horizontal()
                .children((
                    Stack::new()
                        .children((
                            widgets::primary_button_when(
                                state,
                                "Play",
                                move || datagen_can_play(state),
                                {
                                    let handles = handles.clone();
                                    move || play_or_resume_datagen(state, &handles)
                                },
                            )
                            .style(move |s| {
                                if datagen_can_pause(state) {
                                    s.display(Display::None)
                                } else {
                                    s
                                }
                            }),
                            widgets::primary_button_when(
                                state,
                                "Pause",
                                move || datagen_can_pause(state),
                                move || pause_datagen(state),
                            )
                            .style(move |s| {
                                if datagen_can_pause(state) {
                                    s
                                } else {
                                    s.display(Display::None)
                                }
                            }),
                        ))
                        .style(|s| s.min_width(88.0)),
                    widgets::ghost_button_when(state, "Stop", move || datagen_can_stop(state), {
                        move || stop_datagen(state)
                    }),
                ))
                .style(|s| s.column_gap(8.0)),
            progress_bar(state),
            Label::new(move || {
                let studio = state.ateed;
                if studio.positions.get() == 0 {
                    return String::new();
                }
                let (white, draw, black) = studio.wdl.get();
                let share = |part: u64| part as f64 * 100.0 / (white + draw + black).max(1) as f64;
                format!(
                    "{} positions from {} games · {} positions a second\nWhite won {:.0} %, \
                     {:.0} % drawn, Black won {:.0} %",
                    count_text(studio.positions.get()),
                    count_text(studio.games.get()),
                    count_text(studio.nps.get()),
                    share(white),
                    share(draw),
                    share(black),
                )
            })
            .style(move |s| {
                s.font_size(12.0)
                    .min_width(0.0)
                    .width_full()
                    .text_wrap()
                    .color(theme::rgba(pal().text_secondary))
                    .apply_if(state.ateed.positions.get() == 0, |s| {
                        s.display(Display::None)
                    })
            }),
        ))
        .style(|s| s.row_gap(10.0).width_full())
}

fn catalog_chip(state: AppState, id: &'static str, label: &'static str) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Button::new()
        .children(label)
        .on_click(move |_| apply_catalog(state, id))
        .style(move |s| {
            s.padding_horiz(12.0)
                .padding_vert(8.0)
                .border_radius(10.0)
                .border(1.0)
                .border_color(theme::rgba(pal().border))
                .font_size(12.0)
                .background(theme::rgba(pal().panel))
                .color(theme::rgba(pal().text_primary))
        })
}

fn source_value_caption(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "local" => ("File path", field_help("source_path")),
        _ => ("Download URL", field_help("source_url")),
    }
}

fn source_value_field(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            Label::new(move || {
                source_value_caption(&state.ateed.source_kind.get())
                    .0
                    .to_owned()
            })
            .style(move |s| s.font_size(11.0).color(theme::rgba(pal().text_secondary))),
            widgets::text_field(state.ateed.source_value),
            Label::new(move || {
                source_value_caption(&state.ateed.source_kind.get())
                    .1
                    .to_owned()
            })
            .style(move |s| {
                s.font_size(11.0)
                    .color(theme::rgba(pal().text_secondary))
                    .min_width(0.0)
                    .width_full()
                    .text_wrap()
            }),
        ))
        .style(move |s| {
            let hide = state.ateed.source_kind.get() == "datagen";
            let s = s.row_gap(4.0).width_full();
            if hide { s.display(Display::None) } else { s }
        })
}

fn source_kind_chip(state: AppState, kind: &'static str, label: &'static str) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Button::new()
        .children(label)
        .on_click(move |_| state.ateed.source_kind.set(kind.to_owned()))
        .style(move |s| {
            let active = state.ateed.source_kind.get() == kind;
            widgets::tab(s, pal(), active)
        })
}

fn explained_field(
    state: AppState,
    label: &'static str,
    help_id: &'static str,
    value: RwSignal<String>,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Stack::vertical()
        .children((
            Label::new(label)
                .style(move |s| s.font_size(11.0).color(theme::rgba(pal().text_secondary))),
            widgets::text_field(value),
            Label::new(field_help(help_id)).style(move |s| {
                s.font_size(11.0)
                    .color(theme::rgba(pal().text_secondary))
                    .min_width(0.0)
                    .width_full()
                    .text_wrap()
            }),
        ))
        .style(|s| s.row_gap(4.0).width_full())
}

fn progress_bar(state: AppState) -> impl IntoView {
    widgets::progress_bar(state, || Tone::Running, move || state.ateed.progress.get())
}

fn cli_ready(state: AppState) -> bool {
    state.ateed.cli_available.get() && !state.ateed.running.get()
}

fn datagen_job_active(state: AppState) -> bool {
    state.ateed.running.get()
        && !state.ateed.stopping.get()
        && state.ateed.telemetry_kind.get() == Some(updater::progress::JobKind::Datagen)
}

fn datagen_can_play(state: AppState) -> bool {
    if state.ateed.datagen_paused.get() {
        return true;
    }
    cli_ready(state)
}

fn datagen_can_pause(state: AppState) -> bool {
    datagen_job_active(state)
        && !state.ateed.datagen_paused.get()
        && datagen_pause_ready(
            state.ateed.datagen_started_ms.get(),
            state.clock_now_ms.get(),
        )
}

fn datagen_can_stop(state: AppState) -> bool {
    datagen_job_active(state) || state.ateed.datagen_paused.get()
}

fn play_or_resume_datagen(state: AppState, handles: &AppHandles) {
    if state.ateed.datagen_paused.get_untracked() {
        resume_datagen(state);
    } else {
        start_datagen(state, handles);
    }
}

fn pause_datagen(state: AppState) {
    if !datagen_pause_ready(
        state.ateed.datagen_started_ms.get_untracked(),
        crate::app_core::tournament_live::now_unix_ms(),
    ) {
        return;
    }
    match signal_live_cli(CliProcessSignal::Pause) {
        Ok(()) => {
            state.ateed.datagen_paused.set(true);
            push_log(state, "Self-play is paused.");
        }
        Err(error) => push_log(state, &error),
    }
}

fn resume_datagen(state: AppState) {
    match signal_live_cli(CliProcessSignal::Resume) {
        Ok(()) => {
            state.ateed.datagen_paused.set(false);
            push_log(state, "Self-play goes on.");
        }
        Err(error) => push_log(state, &error),
    }
}

fn stop_datagen(state: AppState) {
    match signal_live_cli(CliProcessSignal::Stop) {
        Ok(()) => {
            // The next one can begin once this process has ended.
            state.ateed.datagen_paused.set(false);
            state.ateed.stopping.set(true);
            push_log(state, "Self-play is stopping.");
        }
        Err(error) => push_log(state, &error),
    }
}

fn apply_catalog(state: AppState, id: &'static str) {
    match catalog_draft(id) {
        Ok((kind, value)) => {
            state.ateed.source_kind.set(match kind {
                AteedSourceKind::Http => "http".to_owned(),
                AteedSourceKind::LocalFile => "local".to_owned(),
                AteedSourceKind::Datagen => "datagen".to_owned(),
            });
            state.ateed.source_value.set(value.to_owned());
            push_log(
                state,
                &format!(
                    "This is where {id} is. Add the name of one file to the address, then add it."
                ),
            );
        }
        Err(error) => push_log(state, &error),
    }
}

fn add_source(state: AppState) {
    let kind = match AteedSourceKind::parse(&state.ateed.source_kind.get_untracked()) {
        Ok(kind) => kind,
        Err(error) => {
            push_log(state, &error);
            return;
        }
    };
    let weight = state
        .ateed
        .source_weight
        .get_untracked()
        .parse::<u32>()
        .unwrap_or(0);
    match validate_weighted_source(kind, &state.ateed.source_value.get_untracked(), weight) {
        Ok(source) => {
            state
                .ateed
                .sources
                .update(|sources| sources.push(source.clone()));
            state.ateed.source_value.set(String::new());
            push_log(
                state,
                &format!(
                    "Added: {} · {} · share {}",
                    source.kind.label(),
                    source.value,
                    source.weight
                ),
            );
        }
        Err(error) => push_log(state, &error),
    }
}

fn start_fetch(state: AppState, handles: &AppHandles) {
    let sources = state.ateed.sources.get_untracked();
    if !begin_job(state, AteedJobKind::Fetch) {
        return;
    }
    let Some(url) = sources
        .iter()
        .find(|source| source.kind == AteedSourceKind::Http)
        .map(|source| source.value.clone())
    else {
        state.ateed.running.set(false);
        push_log(state, "Add a download first.");
        return;
    };
    let output = new_dataset_path(&state.ateed.data_path.get_untracked(), &url);
    let done = format!("Downloaded to {output}");
    spawn_cli(
        state,
        handles,
        AteedCliCommand::Fetch {
            id: None,
            url,
            output,
        },
        done,
    );
}

fn start_decode(state: AppState, handles: &AppHandles) {
    let sources = state.ateed.sources.get_untracked();
    if !begin_job(state, AteedJobKind::Decode) {
        return;
    }
    let input = sources
        .iter()
        .find(|source| source.kind == AteedSourceKind::LocalFile)
        .map(|source| source.value.clone())
        .unwrap_or_else(|| state.ateed.data_path.get_untracked());
    let output = new_dataset_path(&state.ateed.data_path.get_untracked(), &input);
    let done = format!("Converted to {output}");
    spawn_cli(
        state,
        handles,
        AteedCliCommand::Decode {
            format: dataset_format_for_path(&output).to_owned(),
            input,
            output,
        },
        done,
    );
}

fn start_merge(state: AppState, handles: &AppHandles) {
    let sources = state.ateed.sources.get_untracked();
    if !begin_job(state, AteedJobKind::Merge) {
        return;
    }
    let (data, mix) = local_mix(&sources);
    let output = new_dataset_path(&state.ateed.data_path.get_untracked(), "mix");
    let done = format!("Mixed into {output}");
    spawn_cli(
        state,
        handles,
        AteedCliCommand::Merge {
            data,
            mix,
            format: dataset_format_for_path(&output).to_owned(),
            output,
        },
        done,
    );
}

fn start_datagen(state: AppState, handles: &AppHandles) {
    for line in migrate_legacy_datagen_files() {
        push_log(state, &line);
    }
    let output = resolve_datagen_output(&state.ateed.data_path.get_untracked());
    state.ateed.data_path.set(output.clone());
    if let Some(parent) = std::path::Path::new(&output).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if !begin_job(state, AteedJobKind::Datagen) {
        return;
    }
    let positions = datagen_batch_size(&state.ateed.sources.get_untracked())
        .max(parse_count(&state.ateed.batch_positions.get_untracked()));
    let depth = state.ateed.batch_depth.get_untracked().parse().unwrap_or(6);
    spawn_cli(
        state,
        handles,
        AteedCliCommand::Datagen {
            games: positions.max(1),
            positions: Some(positions),
            depth,
            output,
            format: dataset_format_for_path(&state.ateed.data_path.get_untracked()).to_owned(),
        },
        "The positions were added.".to_owned(),
    );
}

fn spawn_cli(state: AppState, _handles: &AppHandles, command: AteedCliCommand, done: String) {
    let job = crate::app_core::ateed_resume::ActiveAteedJob::from_command(command.clone());
    job.save();
    state.ateed.resume_prompt.set(Some(job));
    let cli = PathBuf::from(state.ateed.cli_path.get_untracked());
    let args = cli_args(&command);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let send = |event: StudioEvent| {
            let _ = tx.send(event);
        };
        match run_mujrim_cli(&cli, &args, |line| {
            send(StudioEvent::Line(line.to_owned()));
        }) {
            Ok(0) => send(StudioEvent::Done(Ok(()))),
            Ok(code) => send(StudioEvent::Done(Err(format!(
                "The step failed (code {code}). The messages above say why."
            )))),
            Err(error) => send(StudioEvent::Done(Err(error))),
        }
    });
    pump_cli_events(state, rx, done);
}

fn pump_cli_events(state: AppState, rx: std::sync::mpsc::Receiver<StudioEvent>, done: String) {
    let mut finished = false;
    while !finished {
        match rx.try_recv() {
            Ok(StudioEvent::Line(line)) => {
                if let Some(progress) = updater::progress::parse_progress_line(&line) {
                    let tick = monitor_from_progress(&progress);
                    state.ateed.telemetry_kind.set(Some(tick.kind));
                    state.ateed.progress.set(tick.progress);
                    state.ateed.nps.set(tick.nps);
                    state.ateed.games.set(tick.games);
                    state.ateed.positions.set(tick.positions);
                    state.ateed.wdl.set(tick.wdl);
                } else {
                    push_log(state, &line);
                }
            }
            Ok(StudioEvent::Done(result)) => {
                let stopped = state.ateed.stopping.get_untracked();
                end_job(state);
                match result {
                    // What was written stays, and so does the offer to go on.
                    Ok(()) if stopped => {
                        push_log(state, "Self-play has stopped. It can go on from here.");
                    }
                    Ok(()) => {
                        state.ateed.progress.set(1.0);
                        state.ateed.resume_prompt.set(None);
                        crate::app_core::ateed_resume::ActiveAteedJob::clear();
                        push_log(state, &done);
                    }
                    Err(error) => {
                        let said = state.ateed.log.with_untracked(|log| log.last().cloned());
                        state
                            .develop
                            .notice
                            .set(format!("{error}\n{}", said.unwrap_or_default()));
                        push_log(state, &error);
                    }
                }
                finished = true;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => break,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                end_job(state);
                push_log(state, "The step ended early.");
                finished = true;
            }
        }
    }
    if !finished {
        Timer::after(std::time::Duration::from_millis(250), move || {
            pump_cli_events(state, rx, done);
        });
    }
}

/// The process of a step is gone, and the next one can begin.
fn end_job(state: AppState) {
    let here = state.ateed;
    here.running.set(false);
    here.stopping.set(false);
    here.datagen_paused.set(false);
    here.datagen_started_ms.set(0);
    here.telemetry_kind.set(None);
}

#[derive(Clone)]
enum StudioEvent {
    Line(String),
    Done(Result<(), String>),
}

fn begin_job(state: AppState, kind: AteedJobKind) -> bool {
    if state.ateed.running.get_untracked() {
        push_log(state, "Another step is still running.");
        return false;
    }
    refresh_ateed_cli(state);
    let mut sources = state.ateed.sources.get_untracked();
    if kind == AteedJobKind::Decode
        && sources
            .iter()
            .all(|source| source.kind != AteedSourceKind::LocalFile)
    {
        let data = state.ateed.data_path.get_untracked();
        if let Ok(source) = validate_source(AteedSourceKind::LocalFile, &data) {
            sources.push(source);
        }
    }
    if kind == AteedJobKind::Datagen
        && sources
            .iter()
            .all(|source| source.kind != AteedSourceKind::Datagen)
    {
        let batch = state.ateed.batch_positions.get_untracked();
        if let Ok(source) = validate_source(AteedSourceKind::Datagen, &batch) {
            sources.push(source);
        }
    }
    match plan_job(kind, &sources, state.ateed.cli_available.get_untracked()) {
        Ok(plan) => {
            state.ateed.running.set(true);
            state.ateed.datagen_paused.set(false);
            state
                .ateed
                .datagen_started_ms
                .set(crate::app_core::tournament_live::now_unix_ms());
            state.ateed.progress.set(0.0);
            forget_figures(
                state,
                match kind {
                    AteedJobKind::Fetch => Some(updater::progress::JobKind::Fetch),
                    AteedJobKind::Datagen => Some(updater::progress::JobKind::Datagen),
                    AteedJobKind::Decode | AteedJobKind::Merge => None,
                },
            );
            push_log(state, &plan.summary);
            true
        }
        Err(error) => {
            push_log(state, &error);
            false
        }
    }
}

fn forget_figures(state: AppState, kind: Option<updater::progress::JobKind>) {
    state.ateed.telemetry_kind.set(kind);
    state.ateed.nps.set(0);
    state.ateed.games.set(0);
    state.ateed.positions.set(0);
    state.ateed.wdl.set((0, 0, 0));
}

fn push_log(state: AppState, line: &str) {
    state.ateed.log.update(|lines| {
        lines.push(line.to_owned());
        if lines.len() > 48 {
            let drop = lines.len() - 48;
            lines.drain(..drop);
        }
    });
    state.board.status.set(line.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floem_ui::develop::Tab;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn a_step_that_cannot_start_says_why() {
        let mut app = TestApp::open();
        app.state.develop.tab.set(Tab::Positions);
        app.click("Develop");
        app.state.ateed.source_kind.set("http".to_owned());
        app.state.ateed.source_value.set("ftp://x".to_owned());
        app.scroll_to(floem::kurbo::Point::new(700.0, 400.0), "Add source");
        app.click("Add source");
        assert!(app.state.ateed.sources.with_untracked(Vec::is_empty));
        assert!(app.state.ateed.log.with_untracked(|log| !log.is_empty()));
        assert!(!begin_job(app.state, AteedJobKind::Merge));
        assert!(!app.state.ateed.running.get_untracked());
    }

    #[test]
    fn self_play_that_stops_ends_before_the_next_step() {
        use crate::app_core::ateed_resume::ActiveAteedJob;
        let app = TestApp::open();
        let here = app.state.ateed;
        here.cli_available.set(true);
        here.running.set(true);
        here.telemetry_kind
            .set(Some(updater::progress::JobKind::Datagen));
        assert!(datagen_can_stop(app.state));
        let job = AteedCliCommand::Merge {
            data: String::new(),
            mix: String::new(),
            format: String::new(),
            output: String::new(),
        };
        here.resume_prompt
            .set(Some(ActiveAteedJob::from_command(job)));
        // What `stop_datagen` leaves behind once the process has the signal.
        here.stopping.set(true);
        assert!(!datagen_can_stop(app.state) && !datagen_can_play(app.state));
        assert!(!begin_job(app.state, AteedJobKind::Merge));
        let (tell, heard) = std::sync::mpsc::channel();
        tell.send(StudioEvent::Done(Ok(()))).expect("a listener");
        pump_cli_events(app.state, heard, String::new());
        assert!(!here.running.get_untracked() && !here.stopping.get_untracked());
        assert!(here.resume_prompt.with_untracked(Option::is_some));
        assert!(datagen_can_play(app.state));
    }
}
