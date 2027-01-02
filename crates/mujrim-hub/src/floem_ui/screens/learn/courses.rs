//! Courses: the shelf, a course in the hands of a student, and the key of this computer.

use floem::prelude::*;
use mujrim_study::coursebook::{Place, Step, Task};
use mujrim_study::reading;

use crate::app_core::course_shelf::{Entry, Maker, Opened};
use crate::app_core::logic::{self, counted};
use crate::app_core::palette::Tone;

use super::super::super::confirm::Confirm;
use super::super::super::coursebook;
use super::super::super::state::{AppHandles, AppState};
use super::super::super::widgets::{self, only_when};
use super::super::super::{files, icons, theme};
use super::super::workspace;
use super::builder;

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    let book = state.book;
    let open = Memo::new(move |_| {
        let key = book
            .open
            .with(|open| open.as_ref().map(|it| it.key.clone()));
        key.map(|key| (key, book.building.get()))
    });
    Stack::new()
        .children(move || match open.get() {
            Some((_, true)) => builder::page(state, handles.clone()).into_any(),
            Some((_, false)) => student(state, handles.clone()).into_any(),
            None => shelf(state, handles.clone()).into_any(),
        })
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32))
}

pub(super) fn message(state: AppState) -> impl IntoView {
    let text = state.book.message;
    only_when(
        widgets::wrapping_label(move || text.get(), move || theme::palette(state.theme())),
        move || text.with(|text| !text.is_empty()),
    )
}

fn shelf(state: AppState, handles: AppHandles) -> impl IntoView {
    let book = state.book;
    let (list, create, read) = (handles.clone(), handles.clone(), handles.clone());
    let title = RwSignal::new(String::new());
    let studies = RwSignal::new(false);
    let key = RwSignal::new(false);
    super::column(vec![
        super::title(|| "Courses".to_owned()).into_any(),
        widgets::quiet(state, || {
            "Write a course for your students, or open one that was made for you.".to_owned()
        })
        .into_any(),
        message(state).into_any(),
        Stack::new()
            .children(move || {
                let shelf = book.shelf.get();
                let courses = shelf
                    .courses
                    .into_iter()
                    .map(|one| entry(state, &list, one).into_any());
                let troubles = shelf
                    .troubles
                    .into_iter()
                    .map(|text| widgets::quiet(state, move || text.clone()).into_any());
                Stack::vertical()
                    .children(courses.chain(troubles).collect::<Vec<_>>())
                    .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
            })
            .style(|s| s.width_full().min_width(0.0))
            .into_any(),
        widgets::button_row(vec![
            widgets::ghost_button(state, "Open a course file…", move || {
                files::open_course(state, &read);
            })
            .into_any(),
        ])
        .into_any(),
        super::field(state, "Title of a new course", title, "Attack on the king").into_any(),
        widgets::button_row(vec![
            widgets::primary_button(state, "Write a course", move || {
                coursebook::create(state, &create, &title.get_untracked());
                title.set(String::new());
            })
            .into_any(),
        ])
        .into_any(),
        widgets::disclosure(
            state,
            "Make a course of a study",
            studies,
            from_studies(state, handles.clone()),
        )
        .into_any(),
        widgets::disclosure(state, "My key", key, own_key(state, handles)).into_any(),
    ])
}

fn made_by(maker: &Maker) -> String {
    match &maker.student {
        Some(student) => format!("By {} · made for {student}", maker.name),
        None => format!("By {} · for everyone", maker.name),
    }
}

fn entry(state: AppState, handles: &AppHandles, one: Entry) -> impl IntoView + use<> {
    let mut detail = vec![match &one.made_by {
        Some(maker) => made_by(maker),
        None => "Your own course".to_owned(),
    }];
    if !one.level.is_empty() {
        detail.push(one.level.clone());
    }
    detail.push(if one.done == 0 {
        counted(one.steps, "step")
    } else {
        format!("{} of {} steps done", one.done, one.steps)
    });
    if one.due > 0 {
        detail.push(format!("{} to repeat today", one.due));
    }
    let open = |label: &'static str, building: bool| {
        let (handles, key) = (handles.clone(), one.key.clone());
        widgets::ghost_button(state, label, move || {
            coursebook::open(state, &handles, &key, building);
        })
        .into_any()
    };
    let mut buttons = if one.made_by.is_some() {
        vec![open("Study", false)]
    } else {
        vec![open("Edit", true), open("Try it", false)]
    };
    let (key, name) = (one.key.clone(), one.title.clone());
    buttons.push(
        widgets::ghost_button(state, "Delete…", move || {
            state.confirm.set(Some(Confirm::DeleteCourse {
                key: key.clone(),
                name: name.clone(),
            }));
        })
        .into_any(),
    );
    let title = match one.title.trim() {
        "" => "Course without a title".to_owned(),
        title => title.to_owned(),
    };
    super::entry(state, title, detail.join(" · "), buttons)
}

fn from_studies(state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::new()
        .children(move || {
            let studies = state.studies.get();
            if studies.is_empty() {
                return widgets::quiet(state, || {
                    "There is no study yet. Studies have their own page, and those of Lichess can \
                     be imported there."
                        .to_owned()
                })
                .into_any();
            }
            let keys = studies.into_iter().map(|study| {
                let handles = handles.clone();
                widgets::ghost_button(state, study.title.clone(), move || {
                    coursebook::create_from(state, &handles, &study);
                })
                .style(|s| s.max_width_full().flex_shrink(1.0f32))
                .into_any()
            });
            widgets::button_row(keys.collect()).into_any()
        })
        .style(|s| s.width_full().min_width(0.0))
}

/// The key that a student sends to an author, and the code that brings it back.
fn own_key(state: AppState, handles: AppHandles) -> impl IntoView {
    let book = state.book;
    let typed = RwSignal::new(String::new());
    let of = move |read: fn(&crate::app_core::course_shelf::Computer) -> &String| {
        book.computer
            .with(|computer| computer.as_ref().map(|it| read(it).clone()))
            .unwrap_or_default()
    };
    let copy = move |text: String, what: &'static str| {
        book.message
            .set(match floem::Clipboard::set_contents(text) {
                Ok(()) => format!("{what} is on the clipboard."),
                Err(_) => "The clipboard could not be reached.".to_owned(),
            });
    };
    let shown = move || book.code.with(Option::is_some);
    Stack::vertical()
        .children((
            widgets::quiet(state, || {
                "Send this key to the author of a course. The file you get back opens on this \
                 computer only."
                    .to_owned()
            }),
            widgets::button_row(vec![
                widgets::primary_button(state, "Copy my key", move || {
                    copy(of(|it| &it.address), "Your key");
                })
                .into_any(),
            ]),
            widgets::quiet(state, move || {
                format!(
                    "Its fingerprint is {}. As an author you are {}. Tell people these in another \
                     way than the file, so that they can compare.",
                    of(|it| &it.fingerprint),
                    of(|it| &it.author)
                )
            }),
            widgets::quiet(state, || {
                "The recovery code gives this computer the same key after a new installation or \
                 with another system. Write it down and show it to nobody."
                    .to_owned()
            }),
            only_when(
                widgets::wrapping_label(
                    move || book.code.get().unwrap_or_default(),
                    move || theme::palette(state.theme()),
                )
                .style(move |s| s.font_family(state.numbers_font()).font_size(15.0)),
                shown,
            ),
            widgets::button_row(vec![
                only_when(
                    widgets::ghost_button(state, "Show the recovery code", {
                        let handles = handles.clone();
                        move || coursebook::show_code(state, &handles)
                    }),
                    move || !shown(),
                )
                .into_any(),
                only_when(
                    widgets::ghost_button(state, "Copy it", move || {
                        copy(book.code.get_untracked().unwrap_or_default(), "The code");
                    }),
                    shown,
                )
                .into_any(),
                only_when(
                    widgets::ghost_button(state, "Hide it", move || book.code.set(None)),
                    shown,
                )
                .into_any(),
            ]),
            super::field(state, "I have a recovery code", typed, "0000 0000 0000 …"),
            widgets::button_row(vec![
                widgets::ghost_button_when(
                    state,
                    "Bring my key back…",
                    move || typed.with(|code| !code.trim().is_empty()),
                    move || {
                        state
                            .confirm
                            .set(Some(Confirm::RestoreKey(typed.get_untracked())));
                    },
                )
                .into_any(),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn student(state: AppState, handles: AppHandles) -> impl IntoView {
    let book = state.book;
    let share = move || {
        book.open
            .with(|open| open.as_ref().map(|it| it.progress.share(&it.course)))
            .unwrap_or_default()
    };
    let due = move || {
        let today = logic::today_day();
        book.open.with(|open| {
            open.as_ref()
                .map_or(0, |it| it.progress.due(&it.course, today).len())
        })
    };
    let maker = book
        .open
        .with_untracked(|open| open.as_ref().and_then(|it| it.made_by.clone()));
    let own = maker.is_none();
    let contents = RwSignal::new(false);
    let id = Memo::new(move |_| book.step(|step| step.id));
    let (step, leave) = (handles.clone(), handles.clone());
    let (repeat, write) = (handles.clone(), handles.clone());
    super::column(vec![
        super::title(move || book.of(|course| course.title.clone()).unwrap_or_default()).into_any(),
        // Who a file was made for stands over every page of it.
        widgets::quiet(state, move || match &maker {
            Some(maker) => format!("{}\n{}", made_by(maker), maker.fingerprint),
            None => "This is what a student sees.".to_owned(),
        })
        .into_any(),
        widgets::progress_bar(
            state,
            || Tone::Done,
            move || {
                let (done, all) = share();
                done as f32 / all.max(1) as f32
            },
        )
        .into_any(),
        widgets::quiet(state, move || {
            let (done, all) = share();
            format!("{done} of {} done.", counted(all, "step"))
        })
        .into_any(),
        message(state).into_any(),
        Stack::new()
            .children(move || {
                let shown = id
                    .get()
                    .and_then(|_| Effect::untrack(|| book.step(Step::clone)));
                match shown {
                    Some(shown) => step_card(state, &step, &shown).into_any(),
                    None => widgets::quiet(state, || "This course is empty.".to_owned()).into_any(),
                }
            })
            .style(|s| s.width_full().min_width(0.0))
            .into_any(),
        widgets::button_row(vec![
            only_when(
                widgets::ghost_button(state, "Repeat what is due", move || {
                    coursebook::repeat(state, &repeat);
                }),
                move || due() > 0 && book.queue.with(Vec::is_empty),
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Back to writing", move || {
                    book.building.set(true);
                    coursebook::show(state, &write);
                }),
                move || own,
            )
            .into_any(),
            widgets::ghost_button(state, "All courses", move || {
                coursebook::close(state, &leave);
            })
            .into_any(),
        ])
        .into_any(),
        widgets::disclosure(
            state,
            "Contents",
            contents,
            table_of_contents(state, handles, false),
        )
        .into_any(),
    ])
}

/// The chapters with their steps. An author sees what each one is, a student what is done.
pub(super) fn table_of_contents(
    state: AppState,
    handles: AppHandles,
    building: bool,
) -> impl IntoView {
    let book = state.book;
    let parts = Memo::new(move |_| {
        book.of(|course| {
            let chapters = course.chapters.iter().enumerate();
            chapters
                .map(|(chapter, part)| {
                    let steps = part.steps.iter().enumerate().map(|(step, what)| {
                        let title = match what.title.trim() {
                            "" => what.task.name().to_owned(),
                            title => title.to_owned(),
                        };
                        (Place { chapter, step }, what.id, title, what.task.name())
                    });
                    (part.title.clone(), steps.collect::<Vec<_>>())
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    });
    Stack::new()
        .children(move || {
            let mut rows = Vec::new();
            for (chapter, (title, steps)) in parts.get().into_iter().enumerate() {
                rows.push(if building {
                    let here = Place { chapter, step: 0 };
                    let empty = steps.is_empty();
                    let handles = handles.clone();
                    let name = format!("{}. {title}", chapter + 1);
                    row(
                        state,
                        name,
                        String::new(),
                        false,
                        move || empty && book.at.get().chapter == chapter,
                        move || coursebook::go_to(state, &handles, here),
                    )
                    .style(|s| s.font_bold())
                    .into_any()
                } else {
                    widgets::quiet(state, move || format!("{}. {title}", chapter + 1)).into_any()
                });
                for (place, id, title, kind) in steps {
                    let handles = handles.clone();
                    let done = move || {
                        book.open.with(|open| {
                            open.as_ref()
                                .and_then(|open| open.progress.steps.get(&id))
                                .is_some_and(|done| done.solved)
                        })
                    };
                    let detail = if building && title != kind { kind } else { "" };
                    rows.push(
                        row(
                            state,
                            title,
                            detail.to_owned(),
                            !building && done(),
                            move || book.at.get() == place,
                            move || {
                                if building {
                                    coursebook::work_on(state, &handles, place);
                                } else {
                                    coursebook::go_to(state, &handles, place);
                                }
                            },
                        )
                        .into_any(),
                    );
                }
            }
            Stack::vertical()
                .children(rows)
                .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
        })
        .style(|s| s.width_full().min_width(0.0))
}

fn row(
    state: AppState,
    title: String,
    detail: String,
    done: bool,
    here: impl Fn() -> bool + 'static,
    open: impl Fn() + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let mark = if done {
        Svg::new(icons::CHECK)
            .style(move |s| {
                s.size(15.0, 15.0)
                    .flex_shrink(0.0f32)
                    .color(theme::rgba(pal().tone(Tone::Done)))
            })
            .into_any()
    } else {
        widgets::quiet(state, move || detail.clone())
            .style(|s| s.width(floem::unit::Auto).flex_shrink(0.0f32))
            .into_any()
    };
    Button::new()
        .children(
            Stack::horizontal()
                .children((
                    Label::new(title).style(|s| {
                        s.flex_grow(1.0f32)
                            .flex_basis(0.0)
                            .min_width(0.0)
                            .text_ellipsis()
                    }),
                    mark,
                ))
                .style(|s| s.width_full().min_width(0.0).items_center().column_gap(8.0)),
        )
        .on_click(move |_| open())
        .style(move |s| {
            widgets::quiet_choice(s, pal(), here())
                .width_full()
                .min_width(0.0)
                .padding(8.0)
                .justify_start()
                .border_radius(8.0)
                .font_size(14.0)
        })
}

/// One step as a student sees it.
fn step_card(state: AppState, handles: &AppHandles, step: &Step) -> impl IntoView + use<> {
    let book = state.book;
    let pal = move || theme::palette(state.theme());
    let waits = move || {
        book.attempt
            .with(|it| it.as_ref().is_some_and(|it| it.done.is_none()))
    };
    let over = move || {
        book.attempt
            .with(|it| it.as_ref().is_some_and(|it| it.done.is_some()))
    };
    let (title, words) = (step.title.clone(), step.words.clone());
    let has_words = !words.trim().is_empty();
    let mut parts = vec![
        widgets::quiet(state, move || {
            let at = book.at.get();
            book.of(|course| {
                let chapter = course.chapters.get(at.chapter)?;
                Some(format!("{}. {}", at.chapter + 1, chapter.title))
            })
            .flatten()
            .unwrap_or_default()
        })
        .into_any(),
        widgets::heading(title, 18.0).into_any(),
        only_when(
            Label::new(words).style(move |s| {
                s.width_full()
                    .min_width(0.0)
                    .text_wrap()
                    .font_size(15.0)
                    .line_height(1.5)
                    .color(theme::rgba(pal().text_body()))
            }),
            move || has_words,
        )
        .into_any(),
    ];
    match &step.task {
        Task::Read => {}
        Task::Line { .. } => {
            parts.push(only_when(moves(state, handles.clone()), move || !waits()).into_any());
        }
        Task::Find { .. } => {}
        Task::Ask { answers, .. } => {
            for (index, answer) in answers.iter().enumerate() {
                let handles = handles.clone();
                let right = answer.right;
                parts.push(
                    Button::new()
                        .children(
                            Label::new(answer.text.clone())
                                .style(|s| s.width_full().min_width(0.0).text_wrap()),
                        )
                        .on_click(move |_| {
                            if waits() {
                                coursebook::choose(state, &handles, index);
                            }
                        })
                        .style(move |s| {
                            widgets::option(s, pal(), over() && right)
                                .width_full()
                                .min_width(0.0)
                                .height(floem::unit::Auto)
                                .min_height(40.0)
                                .padding_horiz(12.0)
                                .padding_vert(8.0)
                                .justify_start()
                        })
                        .into_any(),
                );
            }
        }
    }
    parts.push(told(state).into_any());
    parts.push(
        widgets::quiet(state, move || {
            let said = book.attempt.with(|it| it.as_ref().and_then(|it| it.left()));
            match said {
                Some(1) => "This is the last try.".to_owned(),
                Some(left) => format!("{left} tries left."),
                None => "You can try as often as you like.".to_owned(),
            }
        })
        .style(move |s| s.apply_if(!waits(), |s| s.display(floem::style::Display::None)))
        .into_any(),
    );
    parts.push(step_buttons(state, handles).into_any());
    widgets::card(state, Stack::vertical().children(parts))
}

/// What the author or the app says to the last move.
fn told(state: AppState) -> impl IntoView {
    let said = state.book.said;
    Label::new(move || {
        said.with(|said| said.as_ref().map(|said| said.text.clone()))
            .unwrap_or_default()
    })
    .style(move |s| {
        let pal = theme::palette(state.theme());
        let tone = said.with(|said| said.as_ref().map(|said| said.tone));
        s.width_full()
            .min_width(0.0)
            .text_wrap()
            .font_size(15.0)
            .line_height(1.45)
            .font_bold()
            .color(theme::tone(&pal, tone.unwrap_or(Tone::Running)))
            .apply_if(tone.is_none(), |s| s.display(floem::style::Display::None))
    })
}

fn step_buttons(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let book = state.book;
    let attempt = book.attempt;
    let waits = move || attempt.with(|it| it.as_ref().is_some_and(|it| it.done.is_none()));
    let over = move || attempt.with(|it| it.as_ref().is_some_and(|it| it.done.is_some()));
    let wrong = move || book.wrong.get();
    let moves = move || book.step(|step| step.task.moves().is_some()) == Some(true);
    // A line that is to be known is played from memory before the next step.
    let to_learn = move || {
        attempt.with(Option::is_none)
            && book.step(|step| {
                let of = |open: &Option<Opened>| {
                    let steps = open.as_ref().map(|open| &open.progress.steps);
                    steps.is_some_and(|steps| steps.contains_key(&step.id))
                };
                step.task.moves().is_some() && step.task.tries().is_some() && !book.open.with(of)
            }) == Some(true)
    };
    let may_learn = move || {
        attempt.with(Option::is_none)
            && !to_learn()
            && book.step(|step| step.task.moves().is_some() && step.task.tries().is_some())
                == Some(true)
    };
    let on = |act: fn(AppState, &AppHandles)| {
        let handles = handles.clone();
        move || act(state, &handles)
    };
    widgets::button_row(vec![
        only_when(
            widgets::ghost_button(state, "Hint", move || coursebook::hint(state)),
            move || waits() && !wrong() && moves(),
        )
        .into_any(),
        only_when(
            widgets::ghost_button(state, "Show the answer", on(coursebook::show_answer)),
            waits,
        )
        .into_any(),
        only_when(
            widgets::ghost_button(state, "Once more", on(coursebook::again)),
            over,
        )
        .into_any(),
        widgets::ghost_button(state, "Back", on(coursebook::back)).into_any(),
        only_when(
            widgets::primary_button(state, "Play it from memory", on(coursebook::from_memory)),
            to_learn,
        )
        .into_any(),
        only_when(
            widgets::ghost_button(state, "Play it from memory", on(coursebook::from_memory)),
            may_learn,
        )
        .into_any(),
        only_when(
            widgets::primary_button(state, "Next", on(coursebook::next)),
            move || !waits() && !wrong() && !to_learn(),
        )
        .into_any(),
        only_when(
            widgets::ghost_button(state, "Skip", on(coursebook::next)),
            move || (waits() || to_learn()) && !wrong(),
        )
        .into_any(),
    ])
}

/// The moves of a line with what is said to them. A press shows the position.
pub(super) fn moves(state: AppState, handles: AppHandles) -> impl IntoView {
    let parts = Memo::new(move |_| {
        state
            .book
            .step(|step| step.task.moves().map(reading::parts))
            .flatten()
            .unwrap_or_default()
    });
    let steps = handles.clone();
    Stack::vertical()
        .children((
            super::reading(
                state,
                move || parts.get(),
                move |path| coursebook::jump(state, &handles, path),
            ),
            only_when(workspace::ply_nav(state, steps), move || {
                parts.with(|parts| !parts.is_empty())
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}
