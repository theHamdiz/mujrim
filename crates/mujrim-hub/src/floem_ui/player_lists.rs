//! Lists of players, and what those on a list play in the position on the board.

use std::collections::VecDeque;
use std::sync::Arc;

use floem::prelude::*;
use floem::taffy::style::FlexWrap;
use types::Board;

use crate::app_core::choices::LastChoices;
use crate::app_core::logic;
use crate::app_core::player_lists::{self, Answer, Counted, MOST, Member, NamedArrow, PlayerList};
use crate::app_core::players::{Account, Amount};
use crate::app_core::settings::{RepertoireTab, Screen};

use super::confirm::Confirm;
use super::state::{AppHandles, AppState};
use super::{actions, icons, players, theme, widgets};

const NOBODY: &str = "Nobody";
const ROW_PX: f64 = 52.0;

/// A row of the dialog in which a list is written.
#[derive(Clone, Copy, PartialEq)]
struct Row {
    name: RwSignal<String>,
    lichess: RwSignal<String>,
    chess_com: RwSignal<String>,
}

impl Row {
    fn new(member: Member) -> Self {
        Self {
            name: RwSignal::new(member.name),
            lichess: RwSignal::new(member.lichess),
            chess_com: RwSignal::new(member.chess_com),
        }
    }

    fn member(self) -> Member {
        Member {
            name: self.name.get_untracked(),
            lichess: self.lichess.get_untracked(),
            chess_com: self.chess_com.get_untracked(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct ListsState {
    pub all: RwSignal<Vec<PlayerList>>,
    /// The name of the list whose moves are shown, or nothing.
    pub chosen: RwSignal<String>,
    counted: RwSignal<Arc<Counted>>,
    reading: RwSignal<bool>,
    /// How many accounts are still to be fetched, while games arrive.
    left: RwSignal<Option<usize>>,
    pub notice: RwSignal<String>,
    /// Counts the counts, so that only the newest one is shown.
    counts: RwSignal<u64>,
    /// Another list was chosen while games were fetched, and may miss some of its own.
    more: RwSignal<bool>,
    /// The dialog in which a list is written.
    pub open: RwSignal<bool>,
    name: RwSignal<String>,
    rows: RwSignal<Vec<Row>>,
    /// The name the list had before.
    before: RwSignal<Option<String>>,
    wrong: RwSignal<String>,
}

impl ListsState {
    pub fn new(last: &LastChoices) -> Self {
        Self {
            all: RwSignal::new(Vec::new()),
            chosen: RwSignal::new(last.player_list.clone()),
            counted: RwSignal::default(),
            reading: RwSignal::new(false),
            left: RwSignal::new(None),
            notice: RwSignal::new(String::new()),
            counts: RwSignal::new(0),
            more: RwSignal::new(false),
            open: RwSignal::new(false),
            name: RwSignal::new(String::new()),
            rows: RwSignal::new(Vec::new()),
            before: RwSignal::new(None),
            wrong: RwSignal::new(String::new()),
        }
    }

    fn list(self) -> Option<PlayerList> {
        let chosen = self.chosen.get_untracked();
        self.all
            .with_untracked(|all| all.iter().find(|list| list.name == chosen).cloned())
    }
}

/// Reads the lists, and the games of the chosen one.
pub fn refresh(state: AppState, handles: &AppHandles) {
    let here = state.lists;
    let shown = handles.clone();
    handles.ask("mujrim-lists", player_lists::load, move |lists| {
        here.all.set(lists);
        match here.list() {
            Some(list) => count(state, &shown, list),
            None => here.chosen.set(String::new()),
        }
    });
}

/// Counts the games of a list beside the window.
fn count(state: AppState, handles: &AppHandles, list: PlayerList) {
    let here = state.lists;
    if here.counted.with_untracked(|counted| counted.list != list) {
        here.counted.set(Arc::default());
    }
    here.reading.set(true);
    let number = here.counts.get_untracked() + 1;
    here.counts.set(number);
    let started = handles.ask(
        "mujrim-lists",
        move || player_lists::count(list),
        move |counted| {
            if here.counts.get_untracked() == number {
                here.counted.set(Arc::new(counted));
                here.reading.set(false);
            }
        },
    );
    if !started {
        here.reading.set(false);
    }
}

/// Shows what those on a list play, and fetches the games of those who have none here.
pub fn choose(state: AppState, handles: &AppHandles, name: &str) {
    let here = state.lists;
    here.notice.set(String::new());
    here.chosen.set(name.to_owned());
    let Some(list) = here.list() else {
        here.chosen.set(String::new());
        here.counted.set(Arc::default());
        here.counts.update(|number| *number += 1);
        here.reading.set(false);
        return;
    };
    count(state, handles, list.clone());
    fetch_missing(state, handles, list);
}

/// Fetches the games of those on a list who have none here.
fn fetch_missing(state: AppState, handles: &AppHandles, list: PlayerList) {
    let then = handles.clone();
    handles.ask(
        "mujrim-lists",
        move || list.missing(),
        move |missing| fetch(state, &then, missing),
    );
}

/// Fetches the games of these accounts, one after the other.
fn fetch(state: AppState, handles: &AppHandles, accounts: Vec<Account>) {
    let here = state.lists;
    if accounts.is_empty() {
        return;
    }
    if here.left.with_untracked(Option::is_some) {
        return here.more.set(true);
    }
    if state.players.fetching.with_untracked(Option::is_some) {
        here.notice
            .set("Other games are being fetched. Try again when they are here.".to_owned());
        return;
    }
    here.notice.set(String::new());
    fetch_next(state, handles.clone(), accounts.into(), Vec::new());
}

fn fetch_next(
    state: AppState,
    handles: AppHandles,
    mut left: VecDeque<Account>,
    mut errors: Vec<String>,
) {
    let here = state.lists;
    let Some(account) = left.pop_front() else {
        return fetched(state, &handles, &errors);
    };
    here.left.set(Some(left.len()));
    let then = handles.clone();
    let asked = account.clone();
    players::fetch_then(state, &handles, account, move |done| {
        let mut left = left;
        match done {
            Ok(done) if done.stopped => {
                left.clear();
                here.more.set(false);
            }
            Ok(done) if done.games == 0 => {
                errors.push(format!("{} has no public games there.", asked.name));
            }
            Ok(_) => {}
            Err(error) => errors.push(format!("{}: {error}", asked.name)),
        }
        fetch_next(state, then, left, errors);
    });
}

fn fetched(state: AppState, handles: &AppHandles, errors: &[String]) {
    let here = state.lists;
    here.left.set(None);
    here.notice.set(errors.join("\n"));
    let more = here.more.get_untracked();
    here.more.set(false);
    if let Some(list) = here.list() {
        count(state, handles, list.clone());
        if more {
            fetch_missing(state, handles, list);
        }
    }
}

pub fn delete(state: AppState, handles: &AppHandles, name: String) {
    let here = state.lists;
    let then = handles.clone();
    here.open.set(false);
    handles.ask(
        "mujrim-lists",
        move || player_lists::delete(&name),
        move |deleted| {
            if let Err(error) = deleted {
                here.notice.set(error);
            }
            here.counted.set(Arc::default());
            refresh(state, &then);
        },
    );
}

/// Opens the dialog, with the chosen list or an empty one.
pub fn edit(state: AppState, list: Option<PlayerList>) {
    let here = state.lists;
    here.before.set(list.as_ref().map(|list| list.name.clone()));
    let list = list.unwrap_or_default();
    here.name.set(list.name);
    let mut rows = list.members.into_iter().map(Row::new).collect::<Vec<_>>();
    if rows.is_empty() {
        rows.push(Row::new(Member::default()));
    }
    here.rows.set(rows);
    here.wrong.set(String::new());
    here.open.set(true);
}

fn save(state: AppState, handles: &AppHandles) {
    let here = state.lists;
    let list = PlayerList {
        name: here.name.get_untracked(),
        members: here
            .rows
            .with_untracked(|rows| rows.iter().map(|row| row.member()).collect()),
    };
    let before = here.before.get_untracked();
    let then = handles.clone();
    handles.ask(
        "mujrim-lists",
        move || {
            player_lists::save(&list, before.as_deref()).map(|list| (list, player_lists::load()))
        },
        move |saved| match saved {
            Ok((list, all)) => {
                here.all.set(all);
                here.open.set(false);
                choose(state, &then, &list.name);
            }
            Err(error) => here.wrong.set(error),
        },
    );
}

/// Whether the moves of the players belong on this board now.
fn is_shown(state: AppState) -> bool {
    state.board.screen == Screen::Repertoire
        && state
            .settings
            .with(|settings| settings.repertoire_tab == RepertoireTab::Lines)
        && state.lists.chosen.with(|chosen| !chosen.is_empty())
}

/// What the players of the chosen list play in the position on the board.
pub fn answers(state: AppState) -> Vec<Answer> {
    if !is_shown(state) {
        return Vec::new();
    }
    let board = state
        .board
        .game
        .with(|game| game.as_ref().map(|game| game.board.clone()));
    let counted = state.lists.counted.get();
    board.map_or_else(Vec::new, |board: Board| counted.answers(&board))
}

pub fn arrows(state: AppState) -> Vec<NamedArrow> {
    player_lists::arrows(&answers(state))
}

fn status(state: AppState) -> String {
    let here = state.lists;
    if let Some(left) = here.left.get() {
        let who = state.players.fetching.get();
        let who = who.map_or_else(String::new, |account| account.name);
        let arrived = logic::counted(state.players.arrived.get(), "game");
        let more = match left {
            0 => String::new(),
            left => format!(" {left} more to come."),
        };
        return format!("Fetching {who}: {arrived}.{more}");
    }
    if here.reading.get() {
        return "Reading the games…".to_owned();
    }
    let games = here.counted.with(|counted| counted.games.iter().sum());
    format!("From {}.", logic::counted(games, "game"))
}

/// Who of the list was never in this position.
fn absent(state: AppState, answers: &[Answer]) -> String {
    let names = state.lists.counted.with(|counted| {
        let here = |at: &usize| answers.iter().any(|answer| answer.member == *at);
        (0..counted.list.members.len())
            .filter(|at| !here(at))
            .map(|at| counted.list.members[at].label().to_owned())
            .collect::<Vec<_>>()
    });
    if names.is_empty() {
        return String::new();
    }
    format!("No move here from {}.", names.join(", "))
}

/// The choice of a list, and what its players do here.
pub fn panel(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lists;
    let chosen = move || here.chosen.with(|chosen| !chosen.is_empty());
    let fetching = move || here.left.with(Option::is_some);
    let said = Memo::new(move |_| answers(state));
    let (pick, again) = (handles.clone(), handles);
    Stack::vertical()
        .children((
            // The lists are read after the page has opened.
            Stack::new()
                .children(move || {
                    let names = here.all.with(|all| {
                        let names = all.iter().map(|list| list.name.clone());
                        std::iter::once(NOBODY.to_owned())
                            .chain(names)
                            .collect::<Vec<_>>()
                    });
                    let pick = pick.clone();
                    widgets::picker_row(
                        state,
                        "Players",
                        move || {
                            let chosen = here.chosen.get();
                            if chosen.is_empty() {
                                NOBODY.to_owned()
                            } else {
                                chosen
                            }
                        },
                        names,
                        move |name| {
                            let name = if name == NOBODY { "" } else { &name };
                            choose(state, &pick, name);
                        },
                    )
                })
                .style(|s| s.width_full().min_width(0.0)),
            widgets::only_when(
                widgets::quiet(state, || {
                    "Choose a list and play an opening. Arrows with names show what each player \
                     on it usually plays."
                        .to_owned()
                }),
                move || !chosen(),
            ),
            widgets::only_when(widgets::quiet(state, move || status(state)), chosen),
            widgets::only_when(
                widgets::quiet(state, move || here.notice.get()),
                move || here.notice.with(|notice| !notice.is_empty()),
            ),
            Stack::new()
                .children(move || {
                    let rows = said.get().into_iter().map(|answer| row(state, answer));
                    Stack::vertical()
                        .children(rows.collect::<Vec<_>>())
                        .style(|s| s.width_full().min_width(0.0))
                })
                .style(|s| s.width_full().min_width(0.0)),
            widgets::only_when(
                widgets::quiet(state, move || said.with(|said| absent(state, said))),
                move || chosen() && !said.with(|said| absent(state, said)).is_empty(),
            ),
            widgets::button_row(vec![
                widgets::ghost_button(state, "New list", move || edit(state, None)).into_any(),
                widgets::only_when(
                    widgets::ghost_button(state, "Edit list", move || edit(state, here.list())),
                    chosen,
                )
                .into_any(),
                widgets::only_when(
                    widgets::ghost_button(state, "Get new games", move || {
                        let accounts = here.list().map(|list| list.accounts());
                        fetch(state, &again, accounts.unwrap_or_default());
                    }),
                    move || chosen() && !fetching(),
                )
                .into_any(),
                widgets::only_when(
                    widgets::ghost_button(state, "Stop", move || players::stop_fetch(state)),
                    fetching,
                )
                .into_any(),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
}

/// What one player does here. A press plays the move.
fn row(state: AppState, answer: Answer) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let uci = answer.choices.habits[0].uci.clone();
    let (name, detail) = (answer.name.clone(), answer.text());
    let san = answer.sans[0].clone();
    Button::new()
        .children(
            Stack::horizontal()
                .children((
                    Label::new(san).style(|s| {
                        s.font_size(14.0)
                            .font_bold()
                            .width(56.0)
                            .flex_shrink(0.0f32)
                    }),
                    Stack::vertical()
                        .children((
                            Label::new(name).style(|s| {
                                s.font_size(13.0)
                                    .font_bold()
                                    .width_full()
                                    .min_width(0.0)
                                    .text_ellipsis()
                            }),
                            Label::new(detail).style(move |s| {
                                s.font_size(12.0)
                                    .width_full()
                                    .min_width(0.0)
                                    .text_ellipsis()
                                    .color(theme::rgba(pal().text_secondary))
                            }),
                        ))
                        .style(|s| {
                            s.flex_grow(1.0f32)
                                .flex_basis(0.0)
                                .min_width(0.0)
                                .row_gap(2.0)
                        }),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center()),
        )
        .on_click(move |_| actions::study_opening_move(state, uci.clone()))
        .style(move |s| widgets::list_row(s, pal(), ROW_PX))
}

/// The fields for one player of the list that is written.
fn member_row(state: AppState, row: Row) -> impl IntoView {
    let here = state.lists;
    let field = |text, name: &'static str| {
        widgets::text_field(text)
            .placeholder(name)
            .accessible_label(name)
            .style(|s| s.flex_grow(1.0f32).flex_basis(120.0).min_width(0.0))
    };
    Stack::horizontal()
        .children((
            Stack::horizontal()
                .children((
                    field(row.name, "Name"),
                    field(row.lichess, "Lichess username"),
                    field(row.chess_com, "Chess.com username"),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .min_width(0.0)
                        .column_gap(8.0)
                        .row_gap(6.0)
                        .flex_wrap(FlexWrap::Wrap)
                }),
            widgets::icon_button(state, icons::X, "Remove this player", move || {
                here.rows.update(|rows| rows.retain(|other| *other != row));
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center())
}

/// The dialog in which a list is written.
pub fn dialog(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.lists;
    let close = move || here.open.set(false);
    let body = Stack::vertical()
        .children((
            widgets::heading("Players to compare", 20.0),
            widgets::text_row(state, "Name of the list", here.name),
            widgets::quiet(state, || {
                "One username is enough. With both, the games of both sites count.".to_owned()
            }),
            Stack::new()
                .children(move || {
                    let rows = here.rows.get();
                    Stack::vertical()
                        .children(
                            rows.into_iter()
                                .map(|row| member_row(state, row))
                                .collect::<Vec<_>>(),
                        )
                        .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
                })
                .style(|s| s.width_full().min_width(0.0)),
            widgets::only_when(
                widgets::button_row(vec![
                    widgets::ghost_button(state, "Add a player", move || {
                        here.rows
                            .update(|rows| rows.push(Row::new(Member::default())));
                    })
                    .into_any(),
                ]),
                move || here.rows.with(|rows| rows.len() < MOST),
            ),
            widgets::picker_row(
                state,
                "Games of each",
                move || state.players.amount.get(),
                Amount::ALL,
                move |amount| state.players.amount.set(amount),
            ),
            widgets::only_when(widgets::quiet(state, move || here.wrong.get()), move || {
                here.wrong.with(|wrong| !wrong.is_empty())
            }),
            widgets::button_row(vec![
                widgets::primary_button(state, "Save list", move || save(state, &handles))
                    .into_any(),
                widgets::ghost_button(state, "Cancel", close).into_any(),
                widgets::only_when(
                    widgets::ghost_button(state, "Delete list…", move || {
                        state
                            .confirm
                            .set(here.before.get_untracked().map(Confirm::DeleteList));
                    }),
                    move || here.before.with(Option::is_some),
                )
                .into_any(),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(14.0));
    widgets::overlay_frame(state, here.open, close, body, 680.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::player_lists::tests::club;
    use crate::floem_ui::harness::TestApp;

    fn names(app: &TestApp) -> Vec<Vec<String>> {
        arrows(app.state.on(Screen::Repertoire))
            .into_iter()
            .map(|arrow| arrow.names)
            .collect()
    }

    #[test]
    fn arrows_follow_the_moves_of_those_on_the_list() {
        let list = club();
        player_lists::save(&list, None).expect("a list");
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("My lines");
        assert!(names(&app).is_empty());
        choose(app.state, &app.handles, "Club");
        app.settle();
        assert_eq!(names(&app), [["Ada", "bo"]]);
        assert!(app.shows("2 of 3 games · then d4"), "{:?}", app.texts());
        assert!(app.shows("No move here from Cy."));
        // Nobody answers in a test.
        assert!(app.state.lists.notice.get_untracked().starts_with("cy: "));
        app.click("2 of 3 games · then d4");
        let board = app.board(Screen::Repertoire);
        assert_eq!(board.move_log.get_untracked(), ["e2e4"]);
        assert!(names(&app).is_empty());

        app.click("Explorer");
        app.click("My lines");
        for _ in 0..8 {
            app.settle();
        }
        drop(app);
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("My lines");
        app.settle();
        assert_eq!(names(&app).len(), 1);
    }

    #[test]
    fn a_list_is_written_in_the_dialog_and_deleted_after_a_question() {
        club();
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("My lines");
        app.click("New list");
        app.click("Save list");
        assert!(app.shows("Give the list a name."));
        let here = app.state.lists;
        here.name.set("Friends".to_owned());
        here.rows
            .with_untracked(|rows| rows[0].lichess.set("bo".to_owned()));
        app.click("Save list");
        assert!(!here.open.get_untracked());
        assert_eq!(here.chosen.get_untracked(), "Friends");
        assert_eq!(names(&app), [["bo"]]);
        app.click("Edit list");
        app.click("Delete list…");
        app.click("Delete");
        assert!(here.chosen.get_untracked().is_empty());
        assert!(player_lists::load().is_empty());
        assert!(names(&app).is_empty());
    }

    #[test]
    fn a_list_chosen_meanwhile_gets_its_games_afterwards() {
        player_lists::save(&club(), None).expect("a list");
        let app = TestApp::open();
        let here = app.state.lists;
        refresh(app.state, &app.handles);
        // The games of another list are on their way.
        here.left.set(Some(1));
        choose(app.state, &app.handles, "Club");
        assert!(here.more.get_untracked());
        fetched(app.state, &app.handles, &[]);
        assert!(!here.more.get_untracked());
        assert!(here.notice.get_untracked().starts_with("cy: "));
    }
}
