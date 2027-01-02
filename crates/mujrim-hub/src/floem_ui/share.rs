//! The dialog in which a game becomes a GIF, a video or a picture and is handed on.

use std::fmt::{Display, Formatter};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use floem::prelude::*;
use floem::taffy::style::FlexWrap;

use crate::app_core::background;
use crate::app_core::choices::LastChoices;
use crate::app_core::music::Tune;
use crate::app_core::palette::Tone;
use crate::app_core::settings::AppSettings;
use crate::app_core::share::studio::{Look, Studio};
use crate::app_core::share::{
    self, Film, Format, Order, Played, STOPPED, Sound, Tempo, give, sheet, video,
};

use super::state::{AppHandles, AppState};
use super::{theme, widgets};

/// What a file is made with. The same choices give the same file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    pub format: Format,
    pub tempo: Tempo,
    /// Whether the pieces are heard in a video.
    pub pieces: bool,
    pub music: Option<Tune>,
}

impl Choice {
    pub fn of(last: &LastChoices) -> Self {
        Self {
            format: last.share_format,
            tempo: last.share_tempo,
            pieces: last.share_pieces,
            music: last.share_music,
        }
    }
}

/// The game in the dialog. `shown` is the number of moves after which the board stands.
#[derive(Clone, Debug)]
struct Subject {
    played: Played,
    shown: usize,
    look: Look,
}

impl Subject {
    fn film(&self, format: Format) -> Result<Film, String> {
        let mut played = self.played.clone();
        if format == Format::Picture && self.shown < played.moves.len() {
            played.moves.truncate(self.shown);
            played.result.clear();
        }
        Film::new(played)
    }
}

/// What happens to the file when it is there.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Use {
    Copy,
    Sheet,
    Save(PathBuf),
}

#[derive(Clone, Copy)]
pub struct ShareState {
    pub open: RwSignal<bool>,
    pub choice: RwSignal<Choice>,
    subject: RwSignal<Option<Arc<Subject>>>,
    /// The file for the present game and the choices it was made with.
    made: RwSignal<Option<(Choice, PathBuf)>>,
    preview: RwSignal<Option<Arc<[u8]>>>,
    /// How much of the file is done, while it is made.
    pub working: RwSignal<Option<f32>>,
    stop: RwSignal<Arc<AtomicBool>>,
    pub message: RwSignal<String>,
    /// Whether videos can be made here. `None` until somebody asks.
    videos: RwSignal<Option<bool>>,
}

impl ShareState {
    pub fn new(last: &LastChoices) -> Self {
        Self {
            open: RwSignal::new(false),
            choice: RwSignal::new(Choice::of(last)),
            subject: RwSignal::new(None),
            made: RwSignal::new(None),
            preview: RwSignal::new(None),
            working: RwSignal::new(None),
            stop: RwSignal::new(Arc::default()),
            message: RwSignal::new(String::new()),
            videos: RwSignal::new(None),
        }
    }

    fn cancel(self) {
        self.stop
            .with_untracked(|stop| stop.store(true, Ordering::Relaxed));
        self.working.set(None);
    }

    /// Whether the work with this flag is still wanted, and not work that was begun after it.
    fn is_current(self, work: &Arc<AtomicBool>) -> bool {
        !work.load(Ordering::Relaxed) && self.stop.with_untracked(|stop| Arc::ptr_eq(stop, work))
    }
}

/// Opens the dialog with the game on this board.
pub fn open(state: AppState, handles: &AppHandles) {
    let board = state.board;
    let Some(turned) = board
        .game
        .with_untracked(|game| game.as_ref().map(|game| game.flipped))
    else {
        board
            .status
            .set("There is no game on the board to share.".to_owned());
        return;
    };
    let info = board.info.get_untracked().unwrap_or_default();
    let name = |name: String, side: &str| {
        if name.is_empty() {
            side.to_owned()
        } else {
            name
        }
    };
    let moves = board.move_log.get_untracked();
    let page = theme::palette(state.theme());
    let subject = Subject {
        shown: board.review_ply.get_untracked().unwrap_or(moves.len()),
        look: state
            .settings
            .with_untracked(|settings| Look::of(settings, page, turned)),
        played: Played {
            start: board.initial_fen.get_untracked(),
            moves,
            verdicts: board.move_annotations.get_untracked(),
            white: name(info.white, "White"),
            black: name(info.black, "Black"),
            result: info.result,
        },
    };
    let here = state.share;
    here.cancel();
    here.subject.set(Some(Arc::new(subject)));
    here.made.set(None);
    here.message.set(String::new());
    here.open.set(true);
    show_preview(state, handles);
    if here.videos.get_untracked().is_none() {
        let told = handles
            .ui_scope
            .create_sender(move |possible| here.videos.set(Some(possible)));
        background::beside("mujrim-ffmpeg", move || told(video::is_possible()));
    }
}

/// The side of a square in the small picture of the dialog, twice as fine as it is shown.
const SMALL: u32 = 52;

/// Draws the small picture for the present choice.
fn show_preview(state: AppState, handles: &AppHandles) {
    let here = state.share;
    let Some(subject) = here.subject.get_untracked() else {
        return;
    };
    let format = here.choice.get_untracked().format;
    let told = {
        let subject = subject.clone();
        handles
            .ui_scope
            .create_sender(move |drawn: Result<Vec<u8>, String>| {
                let still = here.subject.with_untracked(|now| {
                    now.as_ref().is_some_and(|now| Arc::ptr_eq(now, &subject))
                });
                if !still {
                    return;
                }
                match drawn {
                    Ok(picture) => here.preview.set(Some(picture.into())),
                    Err(error) => here.message.set(error),
                }
            })
    };
    background::beside("mujrim-preview", move || {
        let drawn = subject
            .film(format)
            .and_then(|film| Studio::new(&film, subject.look.clone(), SMALL)?.portrait());
        told(drawn);
    });
}

fn order(choice: Choice, subject: &Subject, settings: &AppSettings) -> Order {
    Order {
        format: choice.format,
        tempo: choice.tempo,
        sound: Sound {
            moves: choice.pieces.then_some(settings.sound_theme),
            music: choice.music,
        },
        look: subject.look.clone(),
    }
}

/// Hands the file on, and makes it first if it is not there yet.
fn hand_on(state: AppState, handles: &AppHandles, choice: Choice, to: Use) {
    let here = state.share;
    let Some(subject) = here.subject.get_untracked() else {
        return;
    };
    if here.working.get_untracked().is_some() {
        return;
    }
    let ready = here
        .made
        .get_untracked()
        .filter(|(with, path)| *with == choice && path.is_file());
    if let Some((_, path)) = ready {
        return deliver(state, handles, path, choice.format, to);
    }
    let stop = Arc::<AtomicBool>::default();
    here.stop.set(stop.clone());
    here.working.set(Some(0.0));
    here.message.set(String::new());
    let part = Arc::<AtomicU32>::default();
    follow(state, stop.clone(), part.clone());
    let order = state
        .settings
        .with_untracked(|settings| order(choice, &subject, settings));
    let shown = handles.clone();
    let told = {
        let stop = stop.clone();
        handles
            .ui_scope
            .create_sender(move |made: Result<PathBuf, String>| {
                if !here.is_current(&stop) {
                    return;
                }
                here.working.set(None);
                match made {
                    Ok(path) => {
                        here.made.set(Some((choice, path.clone())));
                        deliver(state, &shown, path, choice.format, to.clone());
                    }
                    Err(error) => here.message.set(error),
                }
            })
    };
    background::beside("mujrim-share", move || {
        let made = subject.film(choice.format).and_then(|film| {
            let path = give::place(&film, choice.format)?;
            share::make(&film, &order, &path, &mut |done| {
                part.store(done.to_bits(), Ordering::Relaxed);
                !stop.load(Ordering::Relaxed)
            })?;
            Ok(path)
        });
        told(made);
    });
}

const LOOK_EVERY: Duration = Duration::from_millis(80);

/// Shows how far the work is for as long as it goes on.
fn follow(state: AppState, stop: Arc<AtomicBool>, part: Arc<AtomicU32>) {
    Timer::after(LOOK_EVERY, move || {
        let here = state.share;
        if !here.is_current(&stop) || here.working.get_untracked().is_none() {
            return;
        }
        here.working
            .set(Some(f32::from_bits(part.load(Ordering::Relaxed))));
        follow(state, stop, part);
    });
}

fn deliver(state: AppState, handles: &AppHandles, path: PathBuf, format: Format, to: Use) {
    let here = state.share;
    if to == Use::Sheet {
        here.message
            .set(sheet::open(&path).err().unwrap_or_default());
        return;
    }
    let told = handles
        .ui_scope
        .create_sender(move |message| here.message.set(message));
    background::beside("mujrim-give", move || {
        let done = match &to {
            Use::Save(target) => {
                give::save(&path, target).map(|()| format!("Saved to {}.", target.display()))
            }
            Use::Copy | Use::Sheet => {
                give::copy(&path, format).map(|()| "Copied. Paste it where you want it.".to_owned())
            }
        };
        told(done.unwrap_or_else(|error| error));
    });
}

/// Asks for a place first, and makes the file once it is known where it goes.
fn save(state: AppState, handles: &AppHandles) {
    let here = state.share;
    let Some(subject) = here.subject.get_untracked() else {
        return;
    };
    // The name of the file follows from what is chosen now.
    let choice = here.choice.get_untracked();
    let format = choice.format;
    let shown = handles.clone();
    let told = handles
        .ui_scope
        .create_sender(move |place: Option<PathBuf>| {
            if let Some(place) = place {
                hand_on(state, &shown, choice, Use::Save(place));
            }
        });
    background::beside("mujrim-file", move || {
        let name = subject
            .film(format)
            .map(|film| give::file_name(&film, format))
            .unwrap_or_default();
        let place = rfd::FileDialog::new()
            .add_filter(format.to_string(), &[format.extension()])
            .set_file_name(&name)
            .save_file()
            .map(|place| {
                if place.extension().is_some() {
                    place
                } else {
                    place.with_extension(format.extension())
                }
            });
        told(place);
    });
}

/// A kind of music as the list of the dialog names it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Music(Option<Tune>);

impl Display for Music {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(tune) => tune.fmt(f),
            None => f.write_str("None"),
        }
    }
}

fn choices(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.share;
    let format = move || here.choice.get().format;
    let missing = move || format() == Format::Video && here.videos.get() == Some(false);
    let change = move |change: &dyn Fn(&mut Choice)| {
        here.choice.update(change);
        here.message.set(String::new());
    };
    Stack::vertical()
        .children((
            widgets::segments_row(state, "Make", format, Format::ALL, move |format| {
                change(&|choice| choice.format = format);
                show_preview(state, &handles);
            }),
            widgets::only_when(
                widgets::segments_row(
                    state,
                    "Pace",
                    move || here.choice.get().tempo,
                    Tempo::ALL,
                    move |tempo| change(&|choice| choice.tempo = tempo),
                ),
                move || format() != Format::Picture,
            ),
            widgets::only_when(
                Stack::vertical()
                    .children((
                        widgets::toggle_row(
                            state,
                            "Sounds of the pieces",
                            move || here.choice.get().pieces,
                            move |pieces| change(&|choice| choice.pieces = pieces),
                        ),
                        widgets::picker_row(
                            state,
                            "Music",
                            move || Music(here.choice.get().music),
                            std::iter::once(Music(None))
                                .chain(Tune::ALL.map(|tune| Music(Some(tune)))),
                            move |Music(music)| change(&|choice| choice.music = music),
                        ),
                    ))
                    .style(|s| s.width_full().min_width(0.0).row_gap(12.0)),
                move || format() == Format::Video,
            ),
            widgets::only_when(widgets::quiet(state, || video::MISSING.to_owned()), missing),
            widgets::only_when(
                widgets::quiet(state, move || here.message.get()),
                move || here.message.with(|message| !message.is_empty()),
            ),
        ))
        .style(|s| {
            s.flex_grow(1.0f32)
                .flex_basis(260.0)
                .min_width(0.0)
                .row_gap(12.0)
        })
}

fn buttons(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.share;
    let busy = move || here.working.get().is_some();
    let (copy, sheet, keep) = (handles.clone(), handles.clone(), handles);
    let mut all = vec![
        widgets::primary_button(state, "Copy", move || {
            hand_on(state, &copy, here.choice.get_untracked(), Use::Copy);
        })
        .into_any(),
    ];
    if sheet::EXISTS {
        all.push(
            widgets::ghost_button(state, "Share…", move || {
                hand_on(state, &sheet, here.choice.get_untracked(), Use::Sheet);
            })
            .into_any(),
        );
    }
    all.push(widgets::ghost_button(state, "Save…", move || save(state, &keep)).into_any());
    let idle = widgets::only_when(widgets::button_row(all), move || !busy());
    let work = widgets::only_when(
        Stack::horizontal()
            .children((
                widgets::progress_bar(
                    state,
                    || Tone::Running,
                    move || here.working.get().unwrap_or(0.0),
                )
                .style(|s| s.flex_grow(1.0f32).flex_basis(0.0).min_width(0.0)),
                widgets::ghost_button(state, "Cancel", move || {
                    here.cancel();
                    here.message.set(STOPPED.to_owned());
                }),
            ))
            .style(|s| {
                s.width_full()
                    .min_width(0.0)
                    .column_gap(12.0)
                    .items_center()
            }),
        busy,
    );
    Stack::vertical()
        .children((idle, work))
        .style(|s| s.width_full().min_width(0.0))
}

pub fn dialog(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.share;
    let close = move || {
        here.cancel();
        here.open.set(false);
    };
    let picture = Stack::new()
        .children(move || {
            here.preview.get().map_or_else(
                || Empty::new().into_any(),
                |picture| {
                    Img::new(move || picture.to_vec())
                        .style(|s| s.size(208.0, 260.0))
                        .into_any()
                },
            )
        })
        .style(move |s| {
            let pal = theme::palette(state.theme());
            s.size(210.0, 262.0)
                .flex_shrink(0.0f32)
                .border(1.0)
                .border_color(theme::rgba(pal.border))
                .background(theme::rgba(pal.well))
        });
    let body = Stack::vertical()
        .children((
            widgets::heading("Share this game", 20.0),
            Stack::horizontal()
                .children((picture, choices(state, handles.clone())))
                .style(|s| {
                    s.width_full()
                        .min_width(0.0)
                        .column_gap(20.0)
                        .row_gap(16.0)
                        .items_start()
                        .flex_wrap(FlexWrap::Wrap)
                }),
            buttons(state, handles),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0));
    widgets::overlay_frame(state, here.open, close, body, 580.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::settings::Screen;
    use crate::app_core::storage;
    use crate::floem_ui::harness::TestApp;
    use std::time::Instant;

    const MATE: [&str; 4] = ["f2f3", "e7e5", "g2g4", "d8h4"];

    fn with_a_game() -> TestApp {
        let mut app = TestApp::open();
        let state = app.state.open(Screen::Analysis);
        let moves: Vec<String> = MATE.map(str::to_owned).into();
        let start = mujrim_study::opening::START_FEN.to_owned();
        state.board.show_line(start, moves, 4).expect("a game");
        app.settle();
        app
    }

    fn until(app: &mut TestApp, done: impl Fn(ShareState) -> bool) {
        let from = Instant::now();
        while !done(app.state.share) {
            assert!(
                from.elapsed() < Duration::from_secs(30),
                "it takes too long"
            );
            app.settle();
            std::thread::sleep(Duration::from_millis(5));
        }
        app.settle();
    }

    fn said(share: ShareState) -> bool {
        share.message.with_untracked(|message| !message.is_empty())
    }

    #[test]
    fn a_game_is_made_once_and_copied() {
        let mut app = with_a_game();
        app.click("Share");
        assert!(app.shows("Share this game"));
        until(&mut app, |share| {
            share.preview.with_untracked(Option::is_some)
        });
        app.click("Copy");
        until(&mut app, said);
        let share = app.state.share;
        assert!(share.message.get_untracked().starts_with("Copied"));
        let (_, path) = share.made.get_untracked().expect("a file");
        let first = std::fs::metadata(&path).expect("the file").modified();
        share.message.set(String::new());
        app.click("Copy");
        until(&mut app, said);
        let (_, again) = share.made.get_untracked().expect("a file");
        assert_eq!(again, path);
        let second = std::fs::metadata(&path).expect("the file").modified();
        assert_eq!(first.ok(), second.ok());
    }

    #[test]
    fn a_picture_shows_the_position_on_the_board() {
        let app = with_a_game();
        open(app.state.on(Screen::Analysis), &app.handles);
        let subject = app.state.share.subject.get_untracked().expect("a game");
        let film = |shown, format| {
            let subject = Subject {
                shown,
                ..(*subject).clone()
            };
            subject.film(format).expect("a game").steps.len()
        };
        assert_eq!(film(2, Format::Picture), 2);
        assert_eq!(film(2, Format::Gif), 4);
        assert_eq!(film(4, Format::Picture), 4);
    }

    #[test]
    fn a_file_is_saved_where_it_is_wanted() {
        let mut app = with_a_game();
        let state = app.state.on(Screen::Analysis);
        state
            .share
            .choice
            .update(|choice| choice.format = Format::Picture);
        open(state, &app.handles);
        let target = storage::data_dir().join("mine.png");
        let choice = state.share.choice.get_untracked();
        hand_on(state, &app.handles, choice, Use::Save(target.clone()));
        until(&mut app, said);
        assert!(state.share.message.get_untracked().starts_with("Saved to"));
        assert!(
            std::fs::read(target)
                .expect("the file")
                .starts_with(b"\x89PNG")
        );
    }

    #[test]
    fn closing_the_dialog_stops_the_work() {
        let mut app = with_a_game();
        let state = app.state.on(Screen::Analysis);
        open(state, &app.handles);
        let choice = state.share.choice.get_untracked();
        hand_on(state, &app.handles, choice, Use::Copy);
        assert!(state.share.working.get_untracked().is_some());
        state.share.cancel();
        until(&mut app, |share| {
            share.working.with_untracked(Option::is_none)
        });
        assert!(state.share.made.get_untracked().is_none());
    }

    #[test]
    fn an_empty_board_has_nothing_to_share() {
        let app = TestApp::open();
        let state = app.state.on(Screen::Play);
        open(state, &app.handles);
        assert!(!state.share.open.get_untracked());
        assert!(state.board.status.get_untracked().contains("no game"));
    }

    #[test]
    fn work_that_was_called_off_does_not_speak_for_the_next() {
        let mut app = with_a_game();
        let state = app.state.on(Screen::Analysis);
        open(state, &app.handles);
        let film = state.share.choice.get_untracked();
        hand_on(state, &app.handles, film, Use::Copy);
        let first = state.share.stop.get_untracked();
        assert!(state.share.is_current(&first));
        state.share.cancel();
        assert!(state.share.working.with_untracked(Option::is_none));
        let picture = Choice {
            format: Format::Picture,
            ..film
        };
        let target = storage::data_dir().join("second.png");
        hand_on(state, &app.handles, picture, Use::Save(target.clone()));
        assert!(!state.share.is_current(&first));
        until(&mut app, said);
        assert!(state.share.message.get_untracked().starts_with("Saved to"));
        assert!(target.is_file());
    }
}
