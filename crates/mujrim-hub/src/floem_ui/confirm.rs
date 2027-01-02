//! Asks before something is lost.

use std::borrow::Cow;
use std::path::PathBuf;

use floem::prelude::*;
use floem::taffy::style::FlexWrap;
use mujrim_lichess::Stopping;
use updater::engines::Engine;
use updater::syzygy::SyzygyPieceSet;

use crate::app_core::players::Account;
use crate::app_core::settings::Screen;
use crate::app_core::training;

use super::state::{AppHandles, AppState};
use super::{
    actions, coursebook, develop, downloads, engine, events, lichess, likeness, player_lists,
    players, practice, readiness, second_thoughts, servers, theme, widgets,
};

/// An account of Lichess, by its id and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub id: String,
    pub name: String,
}

/// A step that cannot be taken back.
#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    StopEvent,
    StopGame(String),
    DeleteEvent {
        id: String,
        name: String,
    },
    Resign,
    /// Gives up the game on the board of Lichess or of a server.
    ResignOn(Screen),
    /// Takes an account of Lichess from this computer.
    SignOut(Named),
    /// Makes a bot of an account of Lichess.
    BecomeBot(Named),
    /// Stops a bot in the middle of its games.
    StopBot(Named),
    /// Starts a new game in the place of one that has not ended.
    ReplaceGame,
    /// Forgets the game that was interrupted.
    DiscardGame,
    /// Ends the training of this run without saving.
    AbortTraining(String),
    DownloadStage {
        stage: usize,
        bytes: u64,
    },
    UseNetwork(PathBuf),
    /// A strength test, by the time it was started.
    DeleteTest(i64),
    DownloadTables(SyzygyPieceSet),
    DownloadNetworks,
    DownloadEngine(&'static Engine),
    RemoveEngine(&'static Engine),
    DeleteLine {
        id: String,
        name: String,
    },
    DeleteStudy {
        id: String,
        name: String,
    },
    /// Puts the line on the board in the place of this chapter's variations and comments.
    ReplaceChapter(String),
    /// A course, by its file on the shelf and its title.
    DeleteCourse {
        key: String,
        name: String,
    },
    /// Takes the step that is shown out of the course, by its title.
    RemoveStep(String),
    RemoveChapter(String),
    /// Gives this computer the key that belongs to a recovery code.
    RestoreKey(String),
    ForgetPlayer(Account),
    /// Deletes a bot that plays like a person.
    DeleteBot {
        file: String,
        name: String,
    },
    /// A list of players, by its name.
    DeleteList(String),
    /// Takes back a move that lowered the winning chance from `before` to `after`.
    KeepMove {
        before: f64,
        after: f64,
    },
    /// Takes other puzzles to repeat, so many.
    NewSet(usize),
}

impl Confirm {
    /// Whether something is lost, rather than fetched or switched.
    const fn gives_up(&self) -> bool {
        !matches!(
            self,
            Self::DownloadStage { .. }
                | Self::DownloadTables(_)
                | Self::DownloadNetworks
                | Self::DownloadEngine(_)
                | Self::UseNetwork(_)
                | Self::KeepMove { .. }
        )
    }

    fn title(&self) -> String {
        match self {
            Self::StopEvent => "Stop the event?".to_owned(),
            Self::StopGame(_) => "Stop this game?".to_owned(),
            Self::DeleteEvent { name, .. }
            | Self::DeleteLine { name, .. }
            | Self::DeleteStudy { name, .. }
            | Self::DeleteCourse { name, .. }
            | Self::DeleteBot { name, .. }
            | Self::DeleteList(name) => format!("Delete “{name}”?"),
            Self::RemoveStep(name) | Self::RemoveChapter(name) => format!("Remove “{name}”?"),
            Self::ReplaceChapter(name) => format!("Replace the moves of “{name}”?"),
            Self::RestoreKey(_) => "Use this recovery code?".to_owned(),
            Self::ForgetPlayer(account) => format!("Remove {}?", account.name),
            Self::Resign | Self::ResignOn(_) => "Resign the game?".to_owned(),
            Self::SignOut(account) => format!("Sign {} out?", account.name),
            Self::BecomeBot(account) => format!("Make {} a bot?", account.name),
            Self::StopBot(account) => format!("Stop {} now?", account.name),
            Self::ReplaceGame => "Give up the unfinished game?".to_owned(),
            Self::DiscardGame => "Discard the interrupted game?".to_owned(),
            Self::AbortTraining(run) => format!("Stop “{run}” without saving?"),
            Self::DownloadStage { stage, .. } => format!("Download the data of stage {stage}?"),
            Self::UseNetwork(_) => "Use this network?".to_owned(),
            Self::DeleteTest(_) => "Delete this result?".to_owned(),
            Self::DownloadTables(_) => "Download endgame tables?".to_owned(),
            Self::DownloadNetworks => "Download the networks?".to_owned(),
            Self::DownloadEngine(engine) => format!("Download {}?", engine.name),
            Self::RemoveEngine(engine) => format!("Remove {}?", engine.name),
            Self::NewSet(_) => "Take new puzzles?".to_owned(),
            Self::KeepMove { .. } => "Are you sure of this move?".to_owned(),
        }
    }

    fn consequence(&self) -> Cow<'static, str> {
        let text = match self {
            Self::StopEvent => {
                "The running games are given up. Finished games stay, but the event cannot be \
                 resumed. Choose Pause to go on later."
            }
            Self::StopGame(_) => "It gets no result. The other games go on.",
            Self::DeleteEvent { .. } => "Its results and games are removed from this computer.",
            Self::Resign | Self::ResignOn(_) => "Your opponent wins.",
            Self::SignOut(_) => {
                "The app forgets the account and gives its key back to Lichess. You can sign in \
                 again at any time."
            }
            Self::BecomeBot(_) => {
                "Lichess does this only for accounts that have never played a game, and it cannot \
                 be undone. The account can then play with an engine, and never again as a person."
            }
            Self::StopBot(_) => {
                "Its games go on without it, and it loses them on time unless it is started again \
                 soon."
            }
            Self::ReplaceGame => {
                "The new game takes its place, and it cannot be continued afterwards. Games that \
                 have ended stay in Review."
            }
            Self::DiscardGame => "It cannot be continued afterwards.",
            Self::AbortTraining(_) => {
                "Everything since the last saved network is lost and has to be trained again."
            }
            Self::DownloadStage { bytes, .. } => {
                return format!(
                    "{} are fetched from huggingface.co. It can be paused at any time.",
                    training::gigabytes(*bytes)
                )
                .into();
            }
            Self::UseNetwork(_) => {
                "Mujrim Ateed plays with it from now on, in games, events and analysis. The \
                 network before it is kept, and you can go back to it."
            }
            Self::DeleteTest(_) => "Its games are not kept elsewhere.",
            Self::DownloadTables(pieces) => {
                return format!(
                    "{pieces} are fetched from tablebase.lichess.ovh. The download goes on until \
                     the app is closed, and later takes up where it was."
                )
                .into();
            }
            Self::DownloadNetworks => {
                let bytes = updater::nnue::NETWORKS
                    .iter()
                    .map(|network| network.approx_size)
                    .sum();
                return format!(
                    "Up to {} are fetched from the pages of the engines. Networks that are here \
                     already are left alone.",
                    training::gigabytes(bytes)
                )
                .into();
            }
            Self::DownloadEngine(engine) => {
                return format!(
                    "The newest release comes from github.com/{}, where its authors publish it \
                     ({}, about {} MB). It is used only if its checksum is right.",
                    engine.repository, engine.licence, engine.megabytes
                )
                .into();
            }
            Self::RemoveEngine(_) => "It can be downloaded again.",
            Self::DeleteLine { .. } => "The line and its notes are removed from this computer.",
            Self::DeleteBot { .. } => "It can be made again from the games.",
            Self::ForgetPlayer(_) => "The fetched games are removed from this computer.",
            Self::KeepMove { before, after } => {
                return format!(
                    "Your winning chance falls from {:.0} % to {:.0} %.",
                    before * 100.0,
                    after * 100.0
                )
                .into();
            }
            Self::NewSet(_) => "The set you have now and its times are forgotten.",
            Self::DeleteList(_) => "The games of its players stay on this computer.",
            Self::DeleteCourse { .. } => {
                "The course and what was done in it are removed from this computer. Files that \
                 were given to students stay as they are."
            }
            Self::RemoveStep(_) => "Its words and moves are gone.",
            Self::RemoveChapter(_) => "All its steps are gone.",
            Self::RestoreKey(_) => {
                "This computer gets the key of the code in place of its own. Courses made for the \
                 key it has now can only be opened again with the recovery code of that one, so \
                 write it down first."
            }
            Self::ReplaceChapter(_) => {
                "Only the line on the board stays. The variations, comments and signs of the \
                 chapter are removed."
            }
            Self::DeleteStudy { .. } => {
                "All its chapters, variations and comments are removed from this computer."
            }
        };
        text.into()
    }

    const fn action(&self) -> &'static str {
        match self {
            Self::StopEvent => "Stop the event",
            Self::StopGame(_) => "Stop the game",
            Self::DeleteEvent { .. } => "Delete",
            Self::Resign | Self::ResignOn(_) => "Resign now",
            Self::SignOut(_) => "Sign out",
            Self::BecomeBot(_) => "Make it a bot",
            Self::StopBot(_) => "Stop now",
            Self::ReplaceGame => "Start the new game",
            Self::DiscardGame => "Discard it",
            Self::AbortTraining(_) => "Stop at once",
            Self::DownloadStage { .. }
            | Self::DownloadTables(_)
            | Self::DownloadEngine(_)
            | Self::DownloadNetworks => "Download",
            Self::UseNetwork(_) => "Use it",
            Self::NewSet(_) => "Take new ones",
            Self::KeepMove { .. } => "Take it back",
            Self::ForgetPlayer(_)
            | Self::RemoveEngine(_)
            | Self::RemoveStep(_)
            | Self::RemoveChapter(_) => "Remove",
            Self::ReplaceChapter(_) => "Replace them",
            Self::RestoreKey(_) => "Use the code",
            Self::DeleteTest(_)
            | Self::DeleteLine { .. }
            | Self::DeleteStudy { .. }
            | Self::DeleteCourse { .. }
            | Self::DeleteBot { .. }
            | Self::DeleteList(_) => "Delete",
        }
    }

    const fn way_back(&self) -> &'static str {
        match self {
            Self::StopEvent
            | Self::StopGame(_)
            | Self::Resign
            | Self::ResignOn(_)
            | Self::StopBot(_) => "Keep playing",
            Self::SignOut(_) | Self::BecomeBot(_) => "Leave it",
            Self::DeleteEvent { .. }
            | Self::DeleteTest(_)
            | Self::DeleteLine { .. }
            | Self::DeleteStudy { .. }
            | Self::DeleteCourse { .. }
            | Self::RemoveStep(_)
            | Self::RemoveChapter(_)
            | Self::ReplaceChapter(_)
            | Self::RestoreKey(_)
            | Self::ForgetPlayer(_)
            | Self::DeleteBot { .. }
            | Self::RemoveEngine(_)
            | Self::DeleteList(_)
            | Self::NewSet(_)
            | Self::ReplaceGame
            | Self::DiscardGame => "Keep it",
            Self::AbortTraining(_) => "Let it save",
            Self::KeepMove { .. } => "Play it",
            Self::DownloadStage { .. }
            | Self::DownloadTables(_)
            | Self::DownloadNetworks
            | Self::DownloadEngine(_)
            | Self::UseNetwork(_) => "Not now",
        }
    }

    fn act(self, state: AppState, handles: &AppHandles) {
        let event = state.on(Screen::Tournaments);
        match self {
            Self::StopEvent => events::stop(event, handles),
            Self::StopGame(key) => events::stop_game(event, handles, &key),
            Self::DeleteEvent { id, .. } => events::delete_event(event, handles, &id),
            Self::Resign => actions::resign(state.on(Screen::Play), handles),
            Self::ResignOn(Screen::Servers) => servers::act(state, handles, servers::Act::Resign),
            Self::ResignOn(_) => lichess::act(state, handles, lichess::Act::Resign),
            Self::SignOut(account) => lichess::sign_out(state, handles, &account.id),
            Self::BecomeBot(account) => lichess::become_bot(state, handles, &account.id),
            Self::StopBot(account) => {
                lichess::end_bot(state, handles, &account.id, Stopping::Now);
            }
            Self::ReplaceGame => readiness::start(state, handles),
            Self::DiscardGame => actions::discard_paused_game(state),
            Self::AbortTraining(run) => develop::stop_run(state, &run),
            Self::DownloadStage { stage, .. } => develop::download_stage(state, handles, stage),
            Self::UseNetwork(network) => develop::use_network(state, handles, &network),
            Self::DeleteTest(started) => develop::delete_test(state, started),
            Self::DownloadTables(pieces) => downloads::tables(state, pieces),
            Self::DownloadNetworks => downloads::networks(state),
            Self::DownloadEngine(engine) => downloads::engine(state, handles, engine),
            Self::RemoveEngine(engine) => downloads::remove_engine(state, handles, engine),
            Self::DeleteBot { file, .. } => likeness::delete(state, handles, file),
            Self::ForgetPlayer(account) => players::forget(state, handles, account),
            Self::KeepMove { .. } => second_thoughts::take_back(state, handles),
            Self::NewSet(size) => practice::new_set(state.on(Screen::Learn), handles, size),
            Self::DeleteList(name) => player_lists::delete(state, handles, name),
            Self::DeleteLine { id, .. } => {
                actions::delete_preparation(state.on(Screen::Repertoire), handles, id);
            }
            Self::DeleteCourse { key, .. } => coursebook::delete(state, handles, key),
            Self::RemoveStep(_) => coursebook::remove_step(state.on(Screen::Learn), handles),
            Self::RemoveChapter(_) => {
                coursebook::remove_chapter(state.on(Screen::Learn), handles);
            }
            Self::RestoreKey(code) => coursebook::restore(state, handles, code),
            Self::ReplaceChapter(_) => {
                actions::save_chapter_from_board(state.on(Screen::Learn), handles);
            }
            Self::DeleteStudy { id, .. } => {
                actions::delete_study(state.on(Screen::Learn), handles, id);
            }
        }
    }
}

fn answer(state: AppState, confirm: &Confirm, act: impl Fn() + 'static) -> floem::AnyView {
    if confirm.gives_up() {
        widgets::danger_button(state, confirm.action(), act).into_any()
    } else {
        widgets::primary_button(state, confirm.action(), act).into_any()
    }
}

pub fn dialog(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let open = RwSignal::new(false);
    Effect::new(move |_| {
        let asked = state.confirm.with(Option::is_some);
        if open.get_untracked() != asked {
            open.set(asked);
        }
    });
    let asker = handles.clone();
    let close = move || {
        let asked = state.confirm.get_untracked();
        state.confirm.set(None);
        if matches!(asked, Some(Confirm::KeepMove { .. })) {
            engine::maybe_start_engine_turn(state.on(Screen::Play), &asker);
        }
    };
    let refuse = close.clone();
    let question = Stack::new()
        .children(move || {
            let Some(confirm) = state.confirm.get() else {
                return Empty::new().into_any();
            };
            let handles = handles.clone();
            let step = confirm.clone();
            Stack::vertical()
                .children((
                    widgets::heading(confirm.title(), 20.0),
                    widgets::body_copy(confirm.consequence(), pal),
                    Stack::horizontal()
                        .children((
                            widgets::ghost_button(state, confirm.way_back(), refuse.clone()),
                            answer(state, &confirm, move || {
                                state.confirm.set(None);
                                step.clone().act(state, &handles);
                            }),
                        ))
                        .style(|s| {
                            s.width_full()
                                .column_gap(8.0)
                                .row_gap(8.0)
                                .justify_end()
                                .flex_wrap(FlexWrap::Wrap)
                        }),
                ))
                .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
                .into_any()
        })
        .style(|s| s.width_full().min_width(0.0));
    widgets::overlay_frame(state, open, close, question, 440.0)
}
