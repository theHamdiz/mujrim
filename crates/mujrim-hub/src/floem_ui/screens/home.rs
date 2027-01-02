//! Home: the four things Mujrim is for, and what is going on in each.

use floem::kurbo::{Circle, Line, Point, Stroke};
use floem::prelude::*;
use floem::style::Style;
use floem::taffy::style::{Display, FlexWrap, Overflow};
use floem::view::IntoViewIter;

use crate::app_core::feature::Feature;
use crate::app_core::layout;
use crate::app_core::palette::Tone;
use crate::app_core::settings::{Screen, StudyTab};
use crate::app_core::today::{self as plan, Step, Task};
use crate::app_core::tournament_live::EventPhase;
use crate::app_core::training::Phase;
use crate::app_core::upkeep::Learned;

use super::super::actions;
use super::super::board_paint;
use super::super::chrome;
use super::super::holidays;
use super::super::icons;
use super::super::learn;
use super::super::passage;
use super::super::players::own_accounts;
use super::super::practice;
use super::super::state::{AppHandles, AppState};
use super::super::theme;
use super::super::upkeep;
use super::super::widgets::{self, Face};
use super::{players, welcome};

pub fn home(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let lead = |label, screen| {
        let handles = handles.clone();
        let button = widgets::ghost_button(state, label, move || {
            chrome::go_to(state, &handles, screen);
        });
        widgets::only_when(button, move || chrome::leads_to(state, screen))
    };
    let title = widgets::page_title(
        state,
        "What would you like to do?",
        "Play, learn, look closer, or make the engine stronger.",
    )
    .style(move |s| revealed(s, state, 0));
    let play = purpose(
        state,
        0,
        Stack::horizontal()
            .children((
                small_board(state, handles.clone(), move || {
                    let game = state.on(Screen::Play).board.game;
                    game.with(|game| game.as_ref().map(|game| game.board.to_fen()))
                        .unwrap_or_else(|| SPANISH.to_owned())
                }),
                small_board(state, handles.clone(), || OPERA.to_owned()),
            ))
            .style(|s| s.column_gap(24.0)),
        "Play",
        "Play an engine or a friend, or let engines play each other.",
        move || play_news(state),
        (
            widgets::primary_button(state, "New game", {
                let handles = handles.clone();
                move || {
                    state.play_setup.set(true);
                    chrome::go_to(state, &handles, Screen::Play);
                }
            }),
            widgets::ghost_button(state, "Continue game", {
                let handles = handles.clone();
                move || continue_game(state, &handles)
            })
            .style(move |s| s.apply_if(!has_open_game(state), |s| s.display(Display::None))),
            lead("Engine tournament", Screen::Tournaments),
            lead("Chess clock", Screen::Tools),
        ),
    );
    let learn = purpose(
        state,
        1,
        small_board(state, handles.clone(), move || {
            state
                .training_due
                .with(|due| due.first().map(|item| item.puzzle.fen.clone()))
                .unwrap_or_else(|| OPERA.to_owned())
        }),
        "Learn",
        "Solve puzzles, practise endings, and build the openings you play.",
        move || {
            let waiting = |due: &Vec<_>| practice::waiting(due, practice::Kind::All);
            match state.training_due.with(waiting) {
                (0, 0) => state.practice.standing.with(practice::Standing::text),
                waiting => practice::waiting_text(waiting),
            }
        },
        (
            lead("Start practising", Screen::Learn),
            lead("My repertoire", Screen::Repertoire),
        ),
    );
    let analyse = purpose(
        state,
        2,
        small_board(state, handles.clone(), move || {
            let game = state.on(Screen::Analysis).board.game;
            game.with(|game| game.as_ref().map(|game| game.board.to_fen()))
                .filter(|fen| *fen != types::Board::default().to_fen())
                .unwrap_or_else(|| FISCHER.to_owned())
        }),
        "Analyse",
        "Study any position with engines, or find the mistakes in a finished game.",
        move || {
            // A search in Review may find nothing among many games.
            let searched = state.study_query.with(|query| !query.trim().is_empty());
            if state.study_results.with(|games| games.is_empty()) && !searched {
                "No saved games yet.".to_owned()
            } else {
                "Your saved games are ready to review.".to_owned()
            }
        },
        (
            lead("Analyse a position", Screen::Analysis),
            lead("Review a game", Screen::Review),
        ),
    );
    let develop = purpose(
        state,
        3,
        network_picture(state),
        "Develop and train",
        "Train the Ateed network, measure what it gained, and check every installed engine.",
        move || {
            chrome::job_progress(state).unwrap_or_else(|| {
                let stopped = state.develop.runs.with(|runs| {
                    runs.iter()
                        .find(|run| run.phase() == Phase::Stopped)
                        .map(|run| run.name.clone())
                });
                match stopped {
                    Some(name) => format!("The run “{name}” can go on."),
                    None => "Nothing is running.".to_owned(),
                }
            })
        },
        (lead("Open Develop", Screen::Ateed),),
    );
    let when = |view: floem::AnyView, parts: &'static [Feature]| {
        widgets::only_when(view, move || parts.iter().any(|part| state.shows(*part)))
    };
    let today = when(today(state, handles.clone()).into_any(), &[Feature::Today]);
    let own = when(
        own_games(state, handles.clone()).into_any(),
        &[Feature::OwnGames],
    );
    let opponent = when(
        opponent(state, handles).into_any(),
        &[Feature::NextOpponent],
    );
    let greeting = holidays::greeting(state);
    let purposes = Stack::horizontal()
        .children((
            play.style(wide),
            when(
                learn.style(narrow).into_any(),
                &[Feature::Learn, Feature::Repertoire],
            ),
            when(
                analyse.style(narrow).into_any(),
                &[Feature::Analysis, Feature::Review],
            ),
            when(develop.style(wide).into_any(), &[Feature::Develop]),
        ))
        .style(|s| {
            s.width_full()
                .column_gap(20.0)
                .row_gap(20.0)
                .flex_wrap(FlexWrap::Wrap)
                .items_stretch()
        });
    // The frame stays as high as the window, whatever is in it.
    Stack::new()
        .children((Scroll::new(
            Stack::vertical()
                .children((Stack::vertical()
                    .children((title, greeting, today, own, opponent, purposes))
                    .style(move |s| {
                        s.width_full()
                            .max_width(state.page_width())
                            .min_width(0.0)
                            .row_gap(24.0)
                    }),))
                .style(move |s| {
                    let margin = if state.is_pocket() {
                        state.page_margin()
                    } else {
                        32.0
                    };
                    s.width_full()
                        .min_height_full()
                        // It keeps its height in a low window, so that it can be scrolled.
                        .flex_shrink(0.0f32)
                        .items_center()
                        .justify_center()
                        .padding(margin)
                }),
        )
        .style(move |s| {
            widgets::scroll_gutter(s)
                .size_full()
                .color(theme::rgba(pal().text_primary))
        }),))
        .style(|s| s.size_full().min_width(0.0).min_height(0.0))
}

/// Positions for cards that have none of their own yet: the Spanish opening, the end of
/// Morphy's game at the opera, and Fischer's queen sacrifice against Byrne.
const SPANISH: &str = "r1bqkbnr/pppp1ppp/2n5/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3";
const OPERA: &str = "4kb1r/p2n1ppp/4q3/4p1B1/4P3/1Q6/PPP2PPP/2KR4 w k - 1 16";
const FISCHER: &str = "r3r1k1/pp3pbp/1qp1b1p1/2B5/2BP4/Q1n2N2/P4PPP/3R1K1R w - - 4 18";

/// The height of the picture of a card.
fn stage_px(state: AppState) -> f64 {
    layout::home_picture(state.window_size.get().height)
}

const CARD_MIN_PX: f64 = 300.0;

/// Two cards share a row, a wide one and a narrow one, where the window has room for both.
fn wide(s: Style) -> Style {
    s.flex_basis(55.0.pct())
        .min_width(CARD_MIN_PX)
        .flex_grow(1.0f32)
}

fn narrow(s: Style) -> Style {
    s.flex_basis(38.0.pct())
        .min_width(CARD_MIN_PX)
        .flex_grow(1.0f32)
}

/// Rises into place after the page opens, one part after the other.
fn revealed(s: Style, state: AppState, place: usize) -> Style {
    let there = passage::in_turn(state.home_opens.part(), place);
    s.translate_y((28.0 * (1.0 - there)).round())
}

/// A board that only shows a position. The stage it stands on cuts it off below.
fn small_board(
    state: AppState,
    handles: AppHandles,
    position: impl Fn() -> String + 'static,
) -> impl IntoView {
    let position = Memo::new(move |_| position());
    Canvas::new(move |cx, size| {
        position.with(|fen| {
            state.settings.with(|settings| {
                let board = types::Board::from_fen(fen).ok();
                let board = board.as_ref().map(|board| (board, &[][..]));
                board_paint::paint_position(cx, size, settings, &handles, board);
            });
        });
    })
    .style(move |s| {
        // The stage cuts a board off below. Its squares are whole pixels.
        let side = (stage_px(state) * 1.3 / 8.0).round() * 8.0;
        s.size(side, side).flex_shrink(0.0f32).border_radius(8.0)
    })
}

/// Positions go in on the left, one number comes out on the right.
fn network_picture(state: AppState) -> impl IntoView {
    const LAYERS: [usize; 4] = [7, 5, 3, 1];
    Canvas::new(move |cx, size| {
        let pal = theme::palette(state.theme());
        let place = |layer: usize, index: usize| {
            let step = size.width / LAYERS.len() as f64;
            let gap = size.height / LAYERS[0] as f64;
            let above = (index as f64 - (LAYERS[layer] as f64 - 1.0) * 0.5) * gap;
            Point::new(step * (layer as f64 + 0.5), size.height * 0.5 + above)
        };
        for layer in 0..LAYERS.len() - 1 {
            for from in 0..LAYERS[layer] {
                for to in 0..LAYERS[layer + 1] {
                    let strong = (from * 3 + to * 5 + layer) % 7 == 0;
                    let color = if strong { pal.accent } else { pal.edge() };
                    cx.stroke(
                        &Line::new(place(layer, from), place(layer + 1, to)),
                        theme::rgba(color).multiply_alpha(if strong { 0.7 } else { 0.6 }),
                        &Stroke::new(if strong { 1.5 } else { 1.0 }),
                    );
                }
            }
        }
        for (layer, &count) in LAYERS.iter().enumerate() {
            for index in 0..count {
                let last = layer == LAYERS.len() - 1;
                let dot = Circle::new(place(layer, index), if last { 9.0 } else { 6.0 });
                let color = if last { pal.accent } else { pal.text_secondary };
                cx.fill(&dot, theme::rgba(color), 0.0);
            }
        }
    })
    .style(move |s| {
        let height = stage_px(state) - 48.0;
        s.width(height * 3.0).max_width_full().height(height)
    })
}

/// A card with a picture of what is behind it, its name, its news and its buttons.
fn purpose(
    state: AppState,
    place: usize,
    picture: impl IntoView + 'static,
    title: &'static str,
    about: &'static str,
    news: impl Fn() -> String + 'static,
    steps: impl IntoViewIter + 'static,
) -> Stack {
    let pal = move || theme::palette(state.theme());
    let quiet = move |s: Style| {
        s.min_width(0.0)
            .width_full()
            .text_wrap()
            .color(theme::rgba(pal().text_secondary))
    };
    let stage = Stack::horizontal().children((picture,)).style(move |s| {
        s.width_full()
            .min_width(0.0)
            .height(stage_px(state))
            .flex_shrink(0.0f32)
            .padding_top(24.0)
            .justify_center()
            .items_start()
            .border_radius(theme::RADIUS_KEY)
            .background(theme::rgba(pal().well))
            .overflow_x(Overflow::Clip)
            .overflow_y(Overflow::Clip)
    });
    let words = Stack::vertical()
        .children((
            Label::new(title).style(|s| widgets::title_face(s).font_size(20.0)),
            Label::new(about).style(move |s| quiet(s).font_size(14.0)),
            Label::new(news).style(move |s| quiet(s).font_size(13.0).flex_grow(1.0f32)),
            Stack::horizontal().children(steps).style(|s| {
                s.width_full()
                    .margin_top(6.0)
                    .column_gap(8.0)
                    .row_gap(8.0)
                    .items_center()
                    .flex_wrap(FlexWrap::Wrap)
            }),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .flex_grow(1.0f32)
                .padding_horiz(10.0)
                .padding_top(16.0)
                .padding_bottom(10.0)
                .row_gap(6.0)
        });
    Stack::vertical().children((stage, words)).style(move |s| {
        let pal = pal();
        revealed(s, state, place + 1)
            .padding(8.0)
            .border(1.0)
            .border_radius(theme::RADIUS_CARD)
            .border_color(theme::rgba(pal.border))
            .background(theme::rgba(pal.panel))
    })
}

/// The plan of the day, one key for each step.
fn today(state: AppState, handles: AppHandles) -> impl IntoView {
    {
        let handles = handles.clone();
        Effect::new(move |_| {
            state.study_results.track();
            if state.screen.get() == Screen::Home {
                actions::refresh_own_games(state, &handles);
                practice::refresh_standing(state, &handles);
                actions::refresh_training_due(state, &handles);
            }
        });
    }
    let steps = Memo::new(move |_| {
        let (again, _) = state
            .training_due
            .with(|due| practice::waiting(due, practice::Kind::All));
        let standing = state.practice.standing.get();
        state
            .own_games
            .with(|games| plan::steps(again, &standing, games))
            .into_iter()
            .filter(|step| match step.task {
                Task::Repeat | Task::Solve => state.shows(Feature::Learn),
                Task::Review => state.shows(Feature::Review),
                Task::Play => true,
            })
            .collect::<Vec<_>>()
    });
    let left = move || steps.with(|steps| steps.iter().filter(|step| !step.done).count());
    let heading = Stack::horizontal()
        .children((
            Label::new("Today").style(|s| widgets::title_face(s).font_size(18.0)),
            widgets::quiet(state, move || match left() {
                0 => "All done.".to_owned(),
                left => format!("{left} to go."),
            }),
        ))
        .style(|s| s.items_center().column_gap(10.0));
    let keys = Stack::horizontal()
        .children(move || {
            steps.with(|steps| {
                steps
                    .iter()
                    .map(|step| step_key(state, handles.clone(), step))
                    .collect::<Vec<_>>()
            })
        })
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(10.0)
                .row_gap(10.0)
                .flex_wrap(FlexWrap::Wrap)
        });
    Stack::vertical().children((heading, keys)).style(move |s| {
        let pal = theme::palette(state.theme());
        revealed(s, state, 1)
            .width_full()
            .min_width(0.0)
            .padding_horiz(18.0)
            .padding_vert(14.0)
            .row_gap(12.0)
            .border(1.0)
            .border_radius(theme::RADIUS_CARD)
            .border_color(theme::rgba(pal.border))
            .background(theme::rgba(pal.panel))
    })
}

fn step_key(state: AppState, handles: AppHandles, step: &Step) -> impl IntoView + use<> {
    let (task, done) = (step.task, step.done);
    let (title, detail) = (step.title.clone(), step.detail.clone());
    let tick = Svg::new(if done { icons::CHECK } else { task_icon(task) }).style(move |s| {
        let pal = theme::palette(state.theme());
        let color = if done { Tone::Done } else { Tone::Running };
        s.size(18.0, 18.0)
            .flex_shrink(0.0f32)
            .color(theme::rgba(pal.tone(color)))
    });
    let words = Stack::vertical()
        .children((
            Label::new(title.clone()).style(|s| s.font_size(14.0).font_bold()),
            widgets::quiet(state, {
                let detail = detail.clone();
                move || detail.clone()
            }),
        ))
        .style(|s| {
            s.min_width(0.0)
                .flex_grow(1.0f32)
                .flex_basis(0.0)
                .row_gap(2.0)
        });
    Button::new()
        .children(Stack::horizontal().children((tick, words)).style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(12.0)
                .items_center()
        }))
        .on_click(move |_| open_step(state, &handles, task))
        .accessible_label(format!("{title}. {detail}"))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let face = if done { Face::Resting } else { Face::Plain };
            widgets::key(s, pal, face)
                .flex_grow(1.0f32)
                .flex_basis(200.0)
                .min_width(0.0)
                .padding_horiz(14.0)
                .padding_vert(10.0)
                .justify_start()
        })
}

const fn task_icon(task: Task) -> &'static str {
    match task {
        Task::Repeat => icons::FLAME,
        Task::Solve => icons::GRADUATION_CAP,
        Task::Play => icons::PLAY,
        Task::Review => icons::LIST_CHECKS,
    }
}

fn open_step(state: AppState, handles: &AppHandles, task: Task) {
    let solve = |source| {
        chrome::go_to(state, handles, Screen::Learn);
        learn::enter(state, handles, StudyTab::Learn);
        practice::begin(state.on(Screen::Learn), handles, source);
    };
    match task {
        Task::Repeat => {
            state.practice.kind.set(practice::Kind::All);
            solve(practice::Source::Again);
        }
        Task::Solve => solve(practice::Source::New),
        Task::Play if has_open_game(state) => continue_game(state, handles),
        Task::Play => {
            state.play_setup.set(true);
            chrome::go_to(state, handles, Screen::Play);
        }
        Task::Review => {
            let game = state
                .own_games
                .with_untracked(|games| games.to_review.as_ref().map(|game| game.id.clone()));
            match game {
                Some(id) => actions::load_library_game(state, handles, id),
                None => chrome::go_to(state, handles, Screen::Review),
            }
        }
    }
}

/// What the games of the person here teach, kept up to date by itself.
fn own_games(state: AppState, handles: AppHandles) -> impl IntoView {
    /// For each account.
    const LESSONS: usize = 3;
    let here = state.upkeep;
    let named = Memo::new(move |_| own_accounts(state));
    let nobody = move || named.with(Vec::is_empty);
    let busy = move || here.doing.with(Option::is_some);
    let look = handles.clone();
    let heading = Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    Label::new("From your games").style(|s| widgets::title_face(s).font_size(18.0)),
                    widgets::only_when(
                        widgets::quiet(state, || {
                            "Say where you play, and see what to work on.".to_owned()
                        }),
                        nobody,
                    ),
                ))
                .style(|s| s.flex_grow(1.0f32).min_width(0.0).row_gap(4.0)),
            widgets::only_when(
                widgets::ghost_button(state, "Enter your names", move || {
                    state.upkeep.welcome.set(true);
                }),
                nobody,
            ),
            widgets::only_when(
                widgets::ghost_button(state, "Look for new games", move || {
                    upkeep::look_at_own(state, &look);
                }),
                move || !nobody() && !busy(),
            ),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .items_center()
                .column_gap(12.0)
                .row_gap(8.0)
                .flex_wrap(FlexWrap::Wrap)
        });
    let lessons = Stack::vertical()
        .children(move || {
            let learned = here.learned.get();
            named.with(|named| {
                let own = |one: &&Learned| named.iter().any(|own| own.is(&one.account));
                let parts = learned.iter().filter(own);
                parts
                    .map(|one| welcome::lessons(state, &handles, one, LESSONS).into_any())
                    .collect::<Vec<_>>()
            })
        })
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0));
    Stack::vertical()
        .children((
            heading,
            widgets::only_when(welcome::working(state), busy),
            widgets::only_when(
                widgets::quiet(state, move || here.notice.get()),
                move || here.notice.with(|text| !text.is_empty()),
            ),
            lessons,
        ))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            revealed(s, state, 2)
                .width_full()
                .min_width(0.0)
                .padding_horiz(18.0)
                .padding_vert(14.0)
                .row_gap(12.0)
                .border(1.0)
                .border_radius(theme::RADIUS_CARD)
                .border_color(theme::rgba(pal.border))
                .background(theme::rgba(pal.panel))
        })
}

/// A name is enough to prepare for somebody.
fn opponent(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let open = {
        let handles = handles.clone();
        move || chrome::go_to(state, &handles, Screen::Players)
    };
    let (enter, fetch) = (open.clone(), handles.clone());
    Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    Label::new("Beat your next opponent")
                        .style(|s| widgets::title_face(s).font_size(18.0)),
                    widgets::quiet(state, || {
                        "Enter their name to see their weak spots and what to play.".to_owned()
                    }),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(260.0)
                        .min_width(0.0)
                        .row_gap(4.0)
                }),
            players::site_keys(state),
            players::name_field(state, handles, enter)
                .accessible_label("Name of your opponent")
                .style(|s| s.flex_basis(180.0).flex_grow(0.6f32)),
            widgets::primary_button(state, "Prepare", move || {
                // Without a name this is the way to those who are there already.
                if !state
                    .players
                    .name
                    .with_untracked(|name| name.trim().is_empty())
                {
                    super::super::players::fetch_typed(state, &fetch);
                }
                open();
            }),
        ))
        .style(move |s| {
            let pal = pal();
            revealed(s, state, 2)
                .width_full()
                .min_width(0.0)
                .padding_horiz(18.0)
                .padding_vert(14.0)
                .column_gap(14.0)
                .row_gap(12.0)
                .items_center()
                .flex_wrap(FlexWrap::Wrap)
                .border(1.0)
                .border_radius(theme::RADIUS_CARD)
                .border_color(theme::rgba(pal.border))
                .background(theme::rgba(pal.panel))
        })
}

fn has_open_game(state: AppState) -> bool {
    state.game_resume_prompt.get().is_some()
        || state.on(Screen::Play).board.game.with(Option::is_some)
}

fn continue_game(state: AppState, handles: &AppHandles) {
    if state.game_resume_prompt.get_untracked().is_some() {
        actions::resume_paused_game(state, handles);
    } else {
        state.play_setup.set(false);
        chrome::go_to(state, handles, Screen::Play);
    }
}

fn play_news(state: AppState) -> String {
    let mut news = Vec::new();
    if let Some(event) = chrome::event_progress(state) {
        news.push(format!("{event} games played."));
    }
    if state.game_resume_prompt.get().is_some() {
        news.push("Your last game was interrupted.".to_owned());
    } else if has_open_game(state) {
        news.push("A game is on the board.".to_owned());
    }
    if state
        .tournament_snapshot
        .with(|snap| snap.phase() == EventPhase::Interrupted)
    {
        news.push("A tournament can be continued.".to_owned());
    }
    if news.is_empty() {
        news.push("No game is open.".to_owned());
    }
    news.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_positions_on_the_cards_can_be_read() {
        for fen in [SPANISH, OPERA, FISCHER] {
            assert_eq!(types::Board::from_fen(fen).expect(fen).to_fen(), fen);
        }
    }
}
