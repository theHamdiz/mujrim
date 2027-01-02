//! The workshop: a course as its author writes it.

use floem::prelude::*;
use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::coursebook::{Answer, Coursebook, Place, Step, Task};

use super::super::super::confirm::Confirm;
use super::super::super::coursebook::{self, Desk, Kind};
use super::super::super::state::{AppHandles, AppState};
use super::super::super::widgets::{self, only_when};
use super::super::super::{files, icons, theme};
use super::super::analysis;
use super::courses;

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    let book = state.book;
    let (leave, look) = (handles.clone(), handles.clone());
    let tabs = super::tabs(
        state,
        &Desk::ALL,
        move || book.desk.get(),
        move |desk| book.desk.set(desk),
    );
    super::column(vec![
        super::title(move || {
            let title = book.of(|course| course.title.clone()).unwrap_or_default();
            if title.trim().is_empty() {
                "Course without a title".to_owned()
            } else {
                title
            }
        })
        .into_any(),
        widgets::button_row(vec![
            widgets::ghost_button(state, "See it as a student", move || {
                coursebook::save(state, &look);
                book.building.set(false);
                coursebook::show(state, &look);
            })
            .into_any(),
            widgets::ghost_button(state, "All courses", move || {
                coursebook::close(state, &leave);
            })
            .into_any(),
        ])
        .into_any(),
        tabs.into_any(),
        courses::message(state).into_any(),
        Stack::new()
            .children(move || match book.desk.get() {
                Desk::Step => step(state, &handles).into_any(),
                Desk::Contents => contents(state, &handles).into_any(),
                Desk::About => about(state, &handles).into_any(),
                Desk::Give => give(state, &handles).into_any(),
            })
            .style(|s| s.width_full().min_width(0.0))
            .into_any(),
    ])
}

fn about(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    Stack::vertical()
        .children((
            text(
                state,
                handles,
                "Title of the course",
                "Attack on the king",
                |course, _| Some(course.title.clone()),
                |course, _, text| course.title = text,
            ),
            area(
                state,
                handles,
                "What it is about",
                "What your students learn here",
                |course, _| Some(course.about.clone()),
                |course, _, text| course.about = text,
            ),
            text(
                state,
                handles,
                "Author",
                "Your name",
                |course, _| Some(course.author.clone()),
                |course, _, text| course.author = text,
            ),
            text(
                state,
                handles,
                "For whom",
                "1400 to 1800",
                |course, _| Some(course.level.clone()),
                |course, _, text| course.level = text,
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0))
}

/// A field that writes straight into the course.
fn text(
    state: AppState,
    handles: &AppHandles,
    name: &'static str,
    example: &'static str,
    read: fn(&Coursebook, Place) -> Option<String>,
    write: fn(&mut Coursebook, Place, String),
) -> impl IntoView + use<> {
    let handles = handles.clone();
    let shown = follow(state, read);
    under(
        state,
        name,
        widgets::field_of(shown, move |text| {
            let at = state.book.at.get_untracked();
            coursebook::edit(state, &handles, |course| write(course, at, text));
        })
        .placeholder(example)
        .accessible_label(name),
    )
}

/// The same for more than one line.
fn area(
    state: AppState,
    handles: &AppHandles,
    name: &'static str,
    example: &'static str,
    read: fn(&Coursebook, Place) -> Option<String>,
    write: fn(&mut Coursebook, Place, String),
) -> impl IntoView + use<> {
    let handles = handles.clone();
    let shown = follow(state, read);
    under(
        state,
        name,
        widgets::area_of(shown, move |text| {
            let at = state.book.at.get_untracked();
            coursebook::edit(state, &handles, |course| write(course, at, text));
        })
        .placeholder(example)
        .accessible_label(name),
    )
}

/// What the course says now. It changes only with the text, so that typing builds nothing anew.
fn follow(state: AppState, read: fn(&Coursebook, Place) -> Option<String>) -> Memo<String> {
    let book = state.book;
    Memo::new(move |_| {
        let at = book.at.get();
        book.of(|course| read(course, at))
            .flatten()
            .unwrap_or_default()
    })
}

fn under(state: AppState, name: &'static str, field: impl IntoView + 'static) -> impl IntoView {
    Stack::vertical()
        .children((widgets::quiet(state, move || name.to_owned()), field))
        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
}

/// The chapters. A press on a step opens it.
fn contents(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let more = |label: &'static str, act: fn(AppState, &AppHandles)| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || act(state, &handles)).into_any()
    };
    Stack::vertical()
        .children((
            courses::table_of_contents(state, handles.clone(), true),
            widgets::button_row(vec![more("Add a chapter", coursebook::add_chapter)]),
            text(
                state,
                handles,
                "Title of this chapter",
                "The pawn storm",
                |course, at| Some(course.chapters.get(at.chapter)?.title.clone()),
                |course, at, text| {
                    if let Some(chapter) = course.chapters.get_mut(at.chapter) {
                        chapter.title = text;
                    }
                },
            ),
            widgets::button_row(vec![more("Remove this chapter…", |state, _| {
                let at = state.book.at.get_untracked();
                let title = Effect::untrack(|| {
                    state.book.of(|course| {
                        let chapter = course.chapters.get(at.chapter);
                        chapter.map(|part| part.title.clone())
                    })
                });
                if let Some(title) = title.flatten() {
                    state.confirm.set(Some(Confirm::RemoveChapter(title)));
                }
            })]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0))
}

/// Where the step is, and keys to move on and to move it.
fn step_bar(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let book = state.book;
    let key = |icon, name, act: fn(AppState, &AppHandles)| {
        let handles = handles.clone();
        widgets::icon_button(state, icon, name, move || act(state, &handles)).into_any()
    };
    let place = move || {
        let at = book.at.get();
        book.of(|course| {
            let chapter = course.chapters.get(at.chapter)?;
            let here = if chapter.steps.is_empty() {
                "no step yet".to_owned()
            } else {
                format!("step {} of {}", at.step + 1, chapter.steps.len())
            };
            Some(format!("{}. {}, {here}", at.chapter + 1, chapter.title))
        })
        .flatten()
        .unwrap_or_default()
    };
    Stack::vertical()
        .children((
            widgets::quiet(state, place),
            widgets::button_row(vec![
                key(icons::CHEVRON_LEFT, "The step before", coursebook::back),
                key(icons::CHEVRON_RIGHT, "The next step", coursebook::forward),
                key(icons::CHEVRON_UP, "Move the step up", |state, handles| {
                    coursebook::shift_step(state, handles, false);
                }),
                key(
                    icons::CHEVRON_DOWN,
                    "Move the step down",
                    |state, handles| {
                        coursebook::shift_step(state, handles, true);
                    },
                ),
                key(icons::X, "Remove the step", |state, _| {
                    let title = Effect::untrack(|| state.book.step(|step| step.title.clone()));
                    if let Some(title) = title {
                        state.confirm.set(Some(Confirm::RemoveStep(title)));
                    }
                }),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn new_step(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let mut keys = Vec::from(Kind::ALL.map(|kind| {
        let handles = handles.clone();
        widgets::ghost_button(state, kind.label(), move || {
            coursebook::add_step(state, &handles, kind);
        })
        .into_any()
    }));
    let more = |label: &'static str, act: fn(AppState, &AppHandles)| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || act(state, &handles)).into_any()
    };
    keys.push(more("A puzzle", coursebook::add_puzzle));
    keys.push(more("From Analysis", coursebook::add_from_analysis));
    Stack::vertical()
        .children((
            widgets::section_label("Add a step", move || theme::palette(state.theme())),
            widgets::button_row(keys),
            widgets::quiet(state, || {
                "It comes after this one. Puzzles are chosen by what is set on the page Puzzles, \
                 and From Analysis takes the moves on that board."
                    .to_owned()
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

/// The step that is shown, with everything that can be changed.
fn step(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let book = state.book;
    // The fields stay while what they say changes.
    let shown = Memo::new(move |_| {
        book.step(|step| {
            let answers = match &step.task {
                Task::Ask { answers, .. } => answers.len(),
                _ => 0,
            };
            (step.id, step.task.name(), answers)
        })
    });
    let (bar, add) = (step_bar(state, handles), new_step(state, handles));
    let handles = handles.clone();
    let editor = Stack::new()
        .children(move || match shown.get() {
            Some((_, kind, answers)) => step_parts(state, &handles, kind, answers).into_any(),
            None => widgets::quiet(state, || {
                "This chapter is empty. Add a step: text to read, a line of moves, an exercise or \
                 a question."
                    .to_owned()
            })
            .into_any(),
        })
        .style(|s| s.width_full().min_width(0.0));
    Stack::vertical()
        .children((bar, editor, add))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0))
}

fn change_step(course: &mut Coursebook, at: Place, change: impl FnOnce(&mut Step)) {
    if let Some(step) = course.step_mut(at) {
        change(step);
    }
}

fn step_parts(
    state: AppState,
    handles: &AppHandles,
    kind: &'static str,
    answers: usize,
) -> impl IntoView + use<> {
    let book = state.book;
    let place = RwSignal::new(false);
    let has_moves = matches!(kind, "Line" | "Exercise");
    let mut parts = vec![
        widgets::section_label(kind, move || theme::palette(state.theme())).into_any(),
        text(
            state,
            handles,
            "Title of this step",
            "Why the knight goes to f5",
            |course, at| Some(course.step(at)?.title.clone()),
            |course, at, text| change_step(course, at, |step| step.title = text),
        )
        .into_any(),
        area(
            state,
            handles,
            if kind == "Question" {
                "The question"
            } else {
                "What you say"
            },
            "Write as you would speak",
            |course, at| Some(course.step(at)?.words.clone()),
            |course, at, text| change_step(course, at, |step| step.words = text),
        )
        .into_any(),
        widgets::quiet(state, || {
            "Draw arrows and circles on the board with the right button. They are kept with the \
             position."
                .to_owned()
        })
        .into_any(),
        widgets::disclosure(
            state,
            "Position",
            place,
            position(state, handles, has_moves),
        )
        .into_any(),
    ];
    if has_moves {
        parts.push(moves(state, handles, kind).into_any());
    }
    if kind == "Line" {
        let handles = handles.clone();
        let asked = move || {
            book.step(|step| {
                matches!(
                    step.task,
                    Task::Line {
                        from_memory: true,
                        ..
                    }
                )
            })
            .unwrap_or(false)
        };
        parts.push(
            widgets::toggle_row(
                state,
                "The student plays it from memory afterwards",
                asked,
                move |on| {
                    coursebook::edit_step(state, &handles, |step| {
                        if let Task::Line { from_memory, .. } = &mut step.task {
                            *from_memory = on;
                        }
                    });
                },
            )
            .into_any(),
        );
    }
    if kind == "Exercise" {
        parts.push(hints(state, handles).into_any());
    }
    for index in 0..answers {
        parts.push(answer(state, handles, index).into_any());
    }
    if kind == "Question" {
        let handles = handles.clone();
        parts.push(
            widgets::button_row(vec![
                widgets::ghost_button(state, "Another answer", move || {
                    coursebook::edit_step(state, &handles, |step| {
                        if let Task::Ask { answers, .. } = &mut step.task {
                            answers.push(Answer::default());
                        }
                    });
                })
                .into_any(),
            ])
            .into_any(),
        );
    }
    if kind != "Text" {
        parts.push(tries(state, handles, kind == "Line").into_any());
    }
    widgets::card(state, Stack::vertical().children(parts))
}

/// Another position for the step, set up by hand or by its FEN.
fn position(state: AppState, handles: &AppHandles, has_moves: bool) -> impl IntoView + use<> {
    let other = move || {
        let begun = state.board.initial_fen.get();
        state.board.editing.get() || state.book.step(|step| step.fen != begun).unwrap_or(false)
    };
    let (take, leave) = (handles.clone(), handles.clone());
    Stack::vertical()
        .children((
            analysis::position_setup(state, handles.clone()),
            only_when(
                widgets::quiet(state, move || {
                    if has_moves {
                        "The moves that are here now go with the old position.".to_owned()
                    } else {
                        String::new()
                    }
                }),
                move || has_moves && other(),
            ),
            widgets::button_row(vec![
                only_when(
                    widgets::primary_button(state, "Begin the step here", move || {
                        coursebook::use_position(state, &take);
                    }),
                    other,
                )
                .into_any(),
                only_when(
                    widgets::ghost_button(state, "Leave it as it was", move || {
                        state.board.editing.set(false);
                        state.board.tray_piece.set(None);
                        coursebook::show(state, &leave);
                    }),
                    other,
                )
                .into_any(),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

/// The sign of a move in a list of choices.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sign(Option<MoveAnnotation>);

impl std::fmt::Display for Sign {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(sign) => write!(f, "{} {}", sign.symbol(), sign.label()),
            None => f.write_str("No sign"),
        }
    }
}

fn moves(state: AppState, handles: &AppHandles, kind: &'static str) -> impl IntoView + use<> {
    let on_move = move || state.board.study_path.with(|path| !path.is_empty());
    let (said, signs, cut) = (handles.clone(), handles.clone(), handles.clone());
    let comment = Memo::new(move |_| coursebook::comment(state));
    let all = std::iter::once(None).chain(MoveAnnotation::ALL.iter().copied().map(Some));
    Stack::vertical()
        .children((
            widgets::quiet(state, move || {
                if kind == "Exercise" {
                    "Play the answer on the board. Another good answer becomes a variation, and a \
                     move with ? is a mistake you expect: say in its comment why it fails."
                        .to_owned()
                } else {
                    "Play the moves on the board. Another move in the same position becomes a \
                     variation."
                        .to_owned()
                }
            }),
            courses::moves(state, handles.clone()),
            only_when(
                Stack::vertical()
                    .children((
                        under(
                            state,
                            "What you say to this move",
                            widgets::area_of(comment, move |text| {
                                coursebook::set_comment(state, &said, text);
                            })
                            .placeholder("What the move is for")
                            .accessible_label("What you say to this move"),
                        ),
                        widgets::picker_row(
                            state,
                            "Sign",
                            move || Sign(coursebook::sign(state)),
                            all.map(Sign).collect::<Vec<_>>(),
                            move |sign| coursebook::set_sign(state, &signs, sign.0),
                        ),
                        widgets::button_row(vec![
                            widgets::ghost_button(
                                state,
                                "Remove this move and what follows",
                                move || coursebook::remove_move(state, &cut),
                            )
                            .into_any(),
                        ]),
                    ))
                    .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
                on_move,
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

/// One hint a line.
fn hints(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    area(
        state,
        handles,
        "Hints, one on each line",
        "Look at the back rank",
        |course, at| match &course.step(at)?.task {
            Task::Find { hints, .. } => Some(hints.join("\n")),
            _ => None,
        },
        |course, at, text| {
            change_step(course, at, |step| {
                if let Task::Find { hints, .. } = &mut step.task {
                    *hints = match text.as_str() {
                        "" => Vec::new(),
                        text => text.split('\n').map(str::to_owned).collect(),
                    };
                }
            });
        },
    )
}

fn answer(state: AppState, handles: &AppHandles, index: usize) -> impl IntoView + use<> {
    let book = state.book;
    let read = move |part: fn(&Answer) -> &String| {
        Memo::new(move |_| {
            book.step(|step| match &step.task {
                Task::Ask { answers, .. } => answers.get(index).map(|one| part(one).clone()),
                _ => None,
            })
            .flatten()
            .unwrap_or_default()
        })
    };
    let change = |change: fn(&mut Answer, String)| {
        let handles = handles.clone();
        move |text: String| {
            coursebook::edit_step(state, &handles, |step| {
                if let Task::Ask { answers, .. } = &mut step.task
                    && let Some(one) = answers.get_mut(index)
                {
                    change(one, text);
                }
            });
        }
    };
    let right = move || {
        book.step(|step| match &step.task {
            Task::Ask { answers, .. } => answers.get(index).is_some_and(|one| one.right),
            _ => false,
        })
        .unwrap_or(false)
    };
    let (mark, remove) = (handles.clone(), handles.clone());
    let name = format!("Answer {}", index + 1);
    let heading = name.clone();
    Stack::vertical()
        .children((
            widgets::quiet(state, move || heading.clone()),
            Stack::horizontal()
                .children((
                    widgets::field_of(read(|one| &one.text), change(|one, text| one.text = text))
                        .placeholder("White")
                        .accessible_label(name)
                        .style(|s| s.flex_grow(1.0f32).flex_basis(0.0)),
                    widgets::icon_button(state, icons::X, "Remove this answer", move || {
                        coursebook::edit_step(state, &remove, |step| {
                            if let Task::Ask { answers, .. } = &mut step.task
                                && index < answers.len()
                            {
                                answers.remove(index);
                            }
                        });
                    }),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center()),
            widgets::field_of(read(|one| &one.why), change(|one, text| one.why = text))
                .placeholder("What you say when it is chosen")
                .accessible_label("What you say when it is chosen"),
            widgets::toggle_row(state, "This one is right", right, move |on| {
                coursebook::edit_step(state, &mark, |step| {
                    if let Task::Ask { answers, .. } = &mut step.task
                        && let Some(one) = answers.get_mut(index)
                    {
                        one.right = on;
                    }
                });
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
}

fn tries(state: AppState, handles: &AppHandles, memory: bool) -> impl IntoView + use<> {
    let book = state.book;
    let handles = handles.clone();
    let given = move || {
        let of = |step: &Step| match &step.task {
            Task::Line { tries, .. } | Task::Find { tries, .. } | Task::Ask { tries, .. } => {
                i32::from(*tries)
            }
            Task::Read => 0,
        };
        book.step(of).unwrap_or(0)
    };
    let shown = move || {
        let asked = |step: &Step| step.task.tries().is_some();
        !memory || book.step(asked).unwrap_or(false)
    };
    only_when(
        widgets::stepper_row_by(
            state,
            "Tries",
            |now| {
                if now == 0 {
                    "Any".to_owned()
                } else {
                    now.to_string()
                }
            },
            given,
            move |now| {
                let now = u8::try_from(now).unwrap_or(0);
                coursebook::edit_step(state, &handles, |step| match &mut step.task {
                    Task::Line { tries, .. }
                    | Task::Find { tries, .. }
                    | Task::Ask { tries, .. } => *tries = now,
                    Task::Read => {}
                });
            },
            |now, up| if up { now + 1 } else { now - 1 },
            0,
            20,
        ),
        shown,
    )
}

/// Who can open the file.
#[derive(Clone, Copy, PartialEq)]
enum Audience {
    Student,
    Everyone,
}

impl std::fmt::Display for Audience {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Student => "One student",
            Self::Everyone => "Anyone with Mujrim",
        })
    }
}

/// Makes the file for a student or for everyone, as soon as nothing is missing.
fn give(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let book = state.book;
    let (name, key) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let everyone = book.for_everyone;
    let gaps = Memo::new(move |_| {
        book.of(|course| {
            let gaps = course.gaps().into_iter().map(|gap| {
                let chapter = &course.chapters[gap.chapter].title;
                let place = Place {
                    chapter: gap.chapter,
                    step: gap.step.unwrap_or(0),
                };
                let what = match course.step(place).filter(|_| gap.step.is_some()) {
                    Some(step) => format!("{chapter}, “{}”: {}", step.title, gap.what),
                    None => format!("{chapter}: {}", gap.what),
                };
                (place, what)
            });
            gaps.collect::<Vec<_>>()
        })
        .unwrap_or_default()
    });
    let whole = move || gaps.with(Vec::is_empty);
    let (to_gap, lock) = (handles.clone(), handles.clone());
    let missing = Stack::new().children(move || {
        let rows = gaps.get().into_iter().map(|(place, what)| {
            let handles = to_gap.clone();
            Button::new()
                .children(Label::new(what).style(|s| s.width_full().min_width(0.0).text_wrap()))
                .on_click(move |_| coursebook::work_on(state, &handles, place))
                .style(move |s| {
                    widgets::quiet_choice(s, theme::palette(state.theme()), false)
                        .width_full()
                        .min_width(0.0)
                        .padding(8.0)
                        .justify_start()
                        .border_radius(8.0)
                })
        });
        Stack::vertical()
            .children(rows.collect::<Vec<_>>())
            .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
    });
    let known = Stack::new().children(move || {
        let keys = book.students.get().into_iter().map(|(student, address)| {
            widgets::ghost_button(state, student.clone(), move || {
                name.set(student.clone());
                key.set(address.clone());
            })
            .into_any()
        });
        widgets::button_row(keys.collect())
    });
    Stack::vertical()
        .children((
            only_when(
                widgets::quiet(state, || "This is still missing:".to_owned()),
                move || !whole(),
            ),
            missing.style(|s| s.width_full().min_width(0.0)),
            widgets::segments_below(
                state,
                "Who can open it",
                move || {
                    if everyone.get() {
                        Audience::Everyone
                    } else {
                        Audience::Student
                    }
                },
                [Audience::Student, Audience::Everyone],
                move |who| everyone.set(who == Audience::Everyone),
            ),
            widgets::quiet(state, move || {
                if everyone.get() {
                    "One file for any number of people. It opens in Mujrim on every computer and \
                     in no other program, and is signed by you. It is not as safe as a file for \
                     one student: Mujrim is open source, so somebody skilled can get the course \
                     out of it, and everyone can pass the file on."
                } else {
                    "Your student copies their key under Learn, Courses, My key and sends it to \
                     you. The file opens on that computer only, carries the name of the student \
                     on every page and is signed by you. What a student can read, a student can \
                     still copy by hand or photograph."
                }
                .to_owned()
            }),
            only_when(
                Stack::vertical()
                    .children((
                        known.style(|s| s.width_full().min_width(0.0)),
                        super::field(state, "Name of the student", name, "Emil"),
                        super::field(state, "Key of the student", key, "mujrim:…"),
                    ))
                    .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
                move || !everyone.get(),
            ),
            widgets::button_row(vec![
                widgets::primary_button_when(
                    state,
                    "Make the file…",
                    move || {
                        whole()
                            && (everyone.get()
                                || name.with(|name| !name.trim().is_empty())
                                    && key.with(|key| !key.trim().is_empty()))
                    },
                    move || {
                        coursebook::save(state, &lock);
                        let course = book.open.with_untracked(|open| {
                            let open = open.as_ref()?;
                            Some((open.key.clone(), open.course.title.clone()))
                        });
                        let to = (!everyone.get_untracked())
                            .then(|| (name.get_untracked(), key.get_untracked()));
                        if let Some((course, title)) = course {
                            files::give_course(state, &lock, course, &title, to);
                        }
                    },
                )
                .into_any(),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}
