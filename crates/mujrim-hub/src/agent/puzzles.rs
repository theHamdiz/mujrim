//! Puzzles: which ones there are, giving one, and judging the answer as the Learn screen does.

use std::collections::BTreeMap;
use std::time::Duration;

use mujrim_study::progress::Mode;
use mujrim_study::puzzles::{self, NO_OPENING, Theme, Wanted};
use mujrim_study::training::{Puzzle, ReviewSchedule};
use mujrim_study::training_store::{TrainingItem, TrainingStore};
use serde_json::{Value, json};

use super::Tool;
use super::input::{choice, input, tool};
use super::position::{Line, san_line};
use crate::app_core::logic::today_day;
use crate::app_core::practice::{self, Choice, Grade, Kind, Standing};
use crate::app_core::rounds::{self, Set};
use crate::app_core::settings::AppSettings;
use crate::app_core::today::{self, Source};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.puzzles.list",
        List,
        list,
        "Count the puzzles by theme, opening and rating, all of them or those that fit.",
    ),
    tool!(
        "app.puzzles.next",
        Next,
        next,
        "Give a puzzle without its solution: one with a theme, an opening or a rating, or else \
         one that returns today, or else a new one for the rating of the solver.",
    ),
    tool!(
        "app.puzzles.answer",
        Answer,
        answer,
        "Judge the moves for a puzzle. The first finished try counts for the rating and decides \
         whether the puzzle returns. Until it is solved, the answer holds the reply of the \
         opponent.",
    ),
    tool!(
        "app.puzzles.set",
        SetOf,
        set,
        "Work with the set of puzzles that is solved round after round: read it, get its next \
         puzzle, enter how that one went, or choose a new set. A new one in the place of a set \
         with times needs `confirm`.",
    ),
    tool!(
        "app.training.due",
        Due,
        due,
        "Tell which puzzles return today, how many wait for a first try, and how the solver \
         stands: rating, days in a row, weak themes and best rushes.",
    ),
    tool!(
        "app.training.today",
        Today,
        plan_of_today,
        "Tell what to do today: puzzles to repeat, new ones to solve, a game to play, and the \
         last own game without a review, with its id.",
    ),
];

input!(Today {});

choice!(Group {
    All = "all",
    Missed = "missed",
    Mistakes = "mistakes",
    Lines = "lines",
});

impl Group {
    const fn kind(self) -> Kind {
        match self {
            Self::All => Kind::All,
            Self::Missed => Kind::Missed,
            Self::Mistakes => Kind::Mistakes,
            Self::Lines => Kind::Lines,
        }
    }
}

input!(List {
    /// Theme of the puzzles, such as "fork".
    theme: Option<String>,
    /// Opening of the games they come from, such as "Sicilian Defense".
    opening: Option<String>,
    /// Lowest rating.
    min_rating: Option<u16>,
    /// Highest rating.
    max_rating: Option<u16>,
});

input!(Next {
    /// Theme of the puzzle, as app.puzzles.list names them.
    theme: Option<String>,
    /// Opening of the game it comes from, as app.puzzles.list names them.
    opening: Option<String>,
    /// Lowest rating.
    min_rating: Option<u16>,
    /// Highest rating.
    max_rating: Option<u16>,
    /// Part of today's training, when no theme, opening or rating is given: missed puzzles, the
    /// mistakes of own games, or own lines. Default: all.
    kind: Option<Group>,
});

input!(Answer {
    /// Id of the puzzle.
    id: String,
    /// The moves of the solving side so far, in UCI or SAN. The opponent replies by itself.
    moves: Option<Vec<String>>,
    /// Name the piece to move next. Give it with the following moves too: a puzzle that is
    /// solved with a hint returns sooner.
    hint: Option<bool>,
    /// Give up and return the solution. Counts as missed.
    show_solution: Option<bool>,
});

input!(SetOf {
    /// Choose a new set of this many puzzles, up to 500.
    new: Option<usize>,
    /// Has to be true to forget a set that has begun.
    confirm: Option<bool>,
    /// Id of the next puzzle, to enter how it went. Needs solved.
    answered: Option<String>,
    /// Whether that puzzle was solved without help.
    solved: Option<bool>,
    /// Milliseconds it took. Default: 0.
    time_ms: Option<u64>,
});

input!(Due {
    /// Part of the training. Default: all.
    kind: Option<Group>,
    /// Most puzzles to return. Default: 20.
    limit: Option<usize>,
});

const PAGE: usize = 20;

fn wanted(
    theme: Option<&str>,
    opening: Option<&str>,
    min: Option<u16>,
    max: Option<u16>,
) -> Result<Wanted, String> {
    let theme = theme
        .map(|name| {
            Theme::named(name)
                .or_else(|| Theme::at_lichess(name))
                .ok_or_else(|| format!("there is no theme '{name}'. app.puzzles.list names them"))
        })
        .transpose()?;
    let opening = opening
        .map(|name| {
            puzzles::bundled()
                .openings()
                .iter()
                .position(|one| one.eq_ignore_ascii_case(name.trim()))
                .and_then(|place| u16::try_from(place).ok())
                .ok_or_else(|| {
                    format!("no puzzle has the opening '{name}'. app.puzzles.list names them")
                })
        })
        .transpose()?;
    Ok(Wanted {
        theme,
        opening,
        rating: min.unwrap_or(0)..=max.unwrap_or(u16::MAX),
    })
}

fn list(input: List) -> Result<Value, String> {
    let wanted = wanted(
        input.theme.as_deref(),
        input.opening.as_deref(),
        input.min_rating,
        input.max_rating,
    )?;
    let all = puzzles::bundled();
    let fits = all.records().filter(|record| {
        wanted.rating.contains(&record.rating)
            && wanted
                .theme
                .is_none_or(|theme| record.themes & theme.bit() != 0)
            && wanted
                .opening
                .is_none_or(|opening| record.opening == opening)
    });
    let (mut count, mut lowest, mut highest) = (0_usize, u16::MAX, 0);
    let (mut themes, mut openings) = (BTreeMap::new(), BTreeMap::new());
    for record in fits {
        count += 1;
        lowest = lowest.min(record.rating);
        highest = highest.max(record.rating);
        for theme in Theme::of(record.themes) {
            *themes.entry(theme).or_insert(0_usize) += 1;
        }
        if record.opening != NO_OPENING {
            *openings.entry(record.opening).or_insert(0_usize) += 1;
        }
    }
    let themes = themes
        .into_iter()
        .map(|(theme, count)| {
            json!({
                "name": theme.name(),
                "group": format!("{:?}", theme.group()).to_lowercase(),
                "puzzles": count,
            })
        })
        .collect::<Vec<_>>();
    let openings = openings
        .into_iter()
        .filter_map(|(place, count)| {
            let name = all.openings().get(usize::from(place))?;
            Some(json!({ "name": name, "puzzles": count }))
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "puzzles": count,
        "lowest_rating": (count > 0).then_some(lowest),
        "highest_rating": (count > 0).then_some(highest),
        "themes": themes,
        "openings": openings,
    }))
}

fn own_moves(puzzle: &Puzzle) -> usize {
    puzzle.solution.len().div_ceil(2)
}

fn open_puzzle(item: &TrainingItem) -> Value {
    let puzzle = &item.puzzle;
    json!({
        "id": puzzle.id,
        "fen": puzzle.fen,
        "side": if practice::white_solves(puzzle) { "white" } else { "black" },
        "rating": puzzle.rating,
        "moves_to_find": own_moves(puzzle),
        "tried_before": !item.is_new(),
    })
}

fn next(input: Next) -> Result<Value, String> {
    let store = practice::collection()?;
    let progress = practice::progress()?;
    let tried = practice::Tried {
        progress: &progress,
        store: &store,
    };
    let chosen = input.theme.is_some()
        || input.opening.is_some()
        || input.min_rating.is_some()
        || input.max_rating.is_some();
    if !chosen {
        let kind = input.kind.map_or(Kind::All, Group::kind);
        let due = store.due(today_day());
        let puzzle = due
            .iter()
            .find(|item| kind.has(&item.puzzle))
            .map(open_puzzle)
            .or_else(|| {
                let new = || Choice::default().pick(&tried, progress.rating(), rand::random());
                (kind == Kind::All).then(new)?.map(|new| new_puzzle(&new))
            });
        return Ok(json!({
            "puzzle": puzzle,
            "waiting": practice::waiting_text(practice::waiting(&due, kind)),
        }));
    }
    if input.kind.is_some() {
        return Err(
            "kind is for today's training and does not go with the other fields".to_owned(),
        );
    }
    let wanted = wanted(
        input.theme.as_deref(),
        input.opening.as_deref(),
        input.min_rating,
        input.max_rating,
    )?;
    let found = puzzles::bundled().pick(&wanted, rand::random(), |id| tried.has(id));
    Ok(match found {
        Some(record) => json!({ "puzzle": new_puzzle(&record) }),
        None => json!({ "puzzle": null, "waiting": "No puzzle that fits is left to try." }),
    })
}

fn new_puzzle(record: &puzzles::Record) -> Value {
    open_puzzle(&TrainingItem {
        puzzle: record.puzzle(),
        schedule: ReviewSchedule::default(),
    })
}

/// Where the moves of somebody lead.
struct Attempt {
    line: Line,
    /// How many moves of the solution were found, with the replies.
    right: usize,
    /// The move that was not the solution, in SAN.
    wrong: Option<String>,
    solved: bool,
}

fn attempt(puzzle: &Puzzle, moves: &[String]) -> Result<Attempt, String> {
    let solution = &puzzle.solution;
    let mut line = Line::new(Some(puzzle.fen.clone()), &[])?;
    let mut wrong = None;
    let mut solved = false;
    for text in moves {
        if solved || wrong.is_some() {
            return Err("there are moves after the end of the puzzle".to_owned());
        }
        line.push(text)?;
        let right = practice::matching(&line.moves, solution);
        // Another mate is as good.
        let mated = line.board.clone().is_checkmate();
        if right < line.moves.len() && !mated {
            wrong = line.san.last().cloned();
            continue;
        }
        if !mated && let Some(reply) = solution.get(right) {
            line.push(reply)?;
        }
        solved = mated || line.moves.len() >= solution.len();
    }
    Ok(Attempt {
        right: practice::matching(&line.moves, solution),
        line,
        wrong,
        solved,
    })
}

/// Enters how it went, unless an earlier try counts.
fn grade(store: &mut TrainingStore, puzzle: &Puzzle, grade: Grade) -> Result<Value, String> {
    let today = today_day();
    let mut progress = practice::progress()?;
    if !practice::counts(store, &progress, &puzzle.id, today) {
        let returns = store
            .get(&puzzle.id)
            .map(|item| practice::return_text(item.schedule));
        return Ok(json!({
            "counted": false,
            "text": returns,
            "note": "An earlier try counts already.",
        }));
    }
    let settled = practice::settle(store, &mut progress, puzzle, grade, Mode::Practice, today)?;
    if let Some(event) = settled.event {
        mujrim_study::progress::write(progress.path(), &event)?;
    }
    Ok(json!({ "counted": true, "text": settled.text }))
}

fn answer(input: Answer) -> Result<Value, String> {
    let mut store = practice::collection()?;
    let puzzle = store
        .get(&input.id)
        .map(|item| item.puzzle.clone())
        .or_else(|| Some(puzzles::bundled().find(&input.id)?.puzzle()))
        .ok_or_else(|| format!("there is no puzzle '{}'", input.id))?;
    let (hinted, shown) = (input.hint == Some(true), input.show_solution == Some(true));
    let tried = attempt(&puzzle, &input.moves.unwrap_or_default())?;
    let (status, how) = if tried.solved {
        let how = if hinted {
            Grade::WithHint
        } else {
            Grade::Solved
        };
        ("solved", Some(how))
    } else if shown {
        ("shown", Some(Grade::Missed))
    } else if tried.wrong.is_some() {
        ("wrong", Some(Grade::Missed))
    } else {
        ("open", None)
    };
    let mut result = json!({
        "id": puzzle.id,
        "status": status,
        "wrong_move": tried.wrong,
        "line": tried.line.san,
        "fen": tried.line.board.to_fen(),
    });
    if let Some(how) = how {
        result["training"] = grade(&mut store, &puzzle, how)?;
    }
    if tried.solved || shown {
        let start = Line::new(Some(puzzle.fen.clone()), &[])?;
        result["solution"] = json!(san_line(&start.board, &puzzle.solution));
        result["themes"] = json!(puzzle.themes);
    } else if hinted {
        result["hint"] = json!(practice::hint_at(&puzzle, tried.right).map(|(text, _)| text));
    }
    Ok(result)
}

fn set(input: SetOf) -> Result<Value, String> {
    let mut set = rounds::load();
    if let Some(size) = input.new {
        if !(1..=500).contains(&size) {
            return Err("field 'new': a set has 1 to 500 puzzles".to_owned());
        }
        if set.as_ref().is_some_and(Set::has_begun) && input.confirm != Some(true) {
            let plan = json!({ "set": set.map(|set| set.place()) });
            return Ok(super::unconfirmed("would_forget", &plan));
        }
        let (store, progress) = (practice::collection()?, practice::progress()?);
        let tried = practice::Tried {
            progress: &progress,
            store: &store,
        };
        let chosen = Set::choose(size, &tried, progress.rating(), rand::random());
        rounds::save(&chosen)?;
        set = Some(chosen);
    }
    if let Some(id) = input.answered {
        let solved = input
            .solved
            .ok_or("field 'solved': it is needed with 'answered'")?;
        let set = set
            .as_mut()
            .ok_or("there is no set. Choose one with 'new'")?;
        if set.next().is_none_or(|next| next.id != id) {
            return Err(format!("field 'answered': '{id}' is not the next puzzle"));
        }
        let took = Duration::from_millis(input.time_ms.unwrap_or(0));
        set.answer(solved, took, today_day());
        rounds::save(set)?;
    }
    let Some(set) = set else {
        return Ok(json!({ "set": null }));
    };
    let next = set.next().map(|puzzle| {
        open_puzzle(&TrainingItem {
            puzzle,
            schedule: ReviewSchedule::default(),
        })
    });
    Ok(json!({
        "set": {
            "puzzles": set.size(),
            "done": set.done,
            "text": set.place(),
            "last_round": set.last(),
            "rounds": set.rounds,
        },
        "next": next,
    }))
}

fn due(input: Due) -> Result<Value, String> {
    let kind = input.kind.map_or(Kind::All, Group::kind);
    let due = practice::collection()?.due(today_day());
    let (again, new) = practice::waiting(&due, kind);
    let shown = due
        .iter()
        .filter(|item| kind.has(&item.puzzle))
        .take(input.limit.unwrap_or(PAGE))
        .map(open_puzzle)
        .collect::<Vec<_>>();
    let standing = Standing::of(&practice::progress()?, today_day());
    let best = Mode::RUSHES
        .into_iter()
        .zip(standing.best)
        .map(|(mode, best)| (practice::rush_name(mode).to_owned(), json!(best)))
        .collect::<serde_json::Map<_, _>>();
    Ok(json!({
        "rating": standing.rating,
        "solved_today": standing.solved_today,
        "days_in_a_row": standing.streak,
        "weak_themes": standing.weak.iter().map(|theme| theme.name()).collect::<Vec<_>>(),
        "best_rushes": best,
        "to_repeat": again,
        "new": new,
        "text": practice::waiting_text((again, new)),
        "puzzles": shown,
    }))
}

fn plan_of_today(_: Today) -> Result<Value, String> {
    let day = today_day();
    let (again, _) = practice::waiting(&practice::collection()?.due(day), Kind::All);
    let standing = Standing::of(&practice::progress()?, day);
    let names = today::own_names(&AppSettings::load());
    let library = super::open_library()?;
    let games = Source::of(&library, names, day).find(&library);
    let steps = today::steps(again, &standing, &games)
        .into_iter()
        .map(|step| {
            json!({
                "task": step.task.name(),
                "title": step.title,
                "detail": step.detail,
                "done": step.done,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "steps": steps,
        "game_to_review": games.to_review.map(|game| game.id),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use mujrim_study::opening::{PrepSide, START_FEN};

    #[test]
    fn a_set_is_chosen_answered_and_kept() {
        assert!(call("app.puzzles.set", json!({}))["set"].is_null());
        let first = call("app.puzzles.set", json!({ "new": 2 }));
        let answer = |id: &Value| {
            let input = json!({ "answered": id, "solved": true, "time_ms": 9000 });
            call("app.puzzles.set", input)
        };
        let second = answer(&first["next"]["id"]);
        assert_eq!(second["set"]["text"], "Round 1: 1 of 2.");
        let wrong = json!({ "answered": first["next"]["id"], "solved": true });
        assert!(refused("app.puzzles.set", wrong).contains("not the next puzzle"));
        let over = answer(&second["next"]["id"]);
        assert_eq!(over["set"]["last_round"], "Last round: 2 of 2 in 18 s.");
        let asked = call("app.puzzles.set", json!({ "new": 3 }));
        assert_eq!(asked["done"], false);
        let new = call("app.puzzles.set", json!({ "new": 3, "confirm": true }));
        assert_eq!(new["set"]["puzzles"], 3);
    }

    #[test]
    fn the_plan_of_the_day_names_the_game_to_review() {
        let mut library = crate::agent::open_library().expect("a library");
        let pgn = |white: &str| format!("[White \"{white}\"]\n[Black \"Bo\"]\n\n1. e4 e5 *\n");
        library.import_pgn_text(&pgn("Ada")).expect("imported");
        let plan = call("app.training.today", json!({}));
        assert_eq!(plan["game_to_review"], Value::Null, "a game of others");
        library.import_pgn_text(&pgn("You")).expect("imported");
        let plan = call("app.training.today", json!({}));
        assert!(plan["game_to_review"].is_string(), "{plan}");
        let steps = plan["steps"].as_array().expect("steps");
        assert_eq!(steps.last().expect("a step")["detail"], "You – Bo");
    }

    /// 1. e4 e5 2. Bc4 Nc6 3. Qh5 Nf6 4. Qxf7#, to be played by White.
    fn mate() -> String {
        let moves = ["e2e4", "e7e5", "f1c4", "b8c6", "d1h5", "g8f6", "h5f7"].map(str::to_owned);
        let puzzle = practice::line_puzzle(START_FEN, &moves, PrepSide::White).expect("a line");
        let id = puzzle.id.clone();
        practice::collection()
            .expect("a collection")
            .add(puzzle)
            .expect("added");
        id
    }

    fn repetitions(id: &str) -> u32 {
        let store = practice::collection().expect("a collection");
        store.get(id).expect("the puzzle").schedule.repetitions
    }

    #[test]
    fn puzzles_are_counted_and_picked_by_theme_and_rating() {
        let all = call("app.puzzles.list", json!({}));
        let forks = call(
            "app.puzzles.list",
            json!({ "theme": "fork", "max_rating": 1000 }),
        );
        assert!(all["puzzles"].as_u64() > forks["puzzles"].as_u64());
        assert!(forks["highest_rating"].as_u64() <= Some(1000));
        let wanted = json!({ "theme": "fork", "max_rating": 1000 });
        let puzzle = &call("app.puzzles.next", wanted)["puzzle"];
        assert!(puzzle["rating"].as_u64() <= Some(1000));
        let id = puzzle["id"].as_str().expect("an id");
        let record = puzzles::bundled().find(id).expect("a bundled one");
        assert!(record.puzzle().themes.contains(&"fork".to_owned()));
        assert!(!puzzle.to_string().contains("solution"));
        let opening = &all["openings"][0]["name"];
        let found = call("app.puzzles.next", json!({ "opening": opening }));
        assert!(found["puzzle"]["fen"].is_string());
        assert!(refused("app.puzzles.list", json!({ "theme": "magic" })).contains("'magic'"));
    }

    #[test]
    fn an_answer_is_played_out_and_solved_at_its_end() {
        let id = mate();
        let first = call("app.puzzles.answer", json!({ "id": id, "moves": ["e4"] }));
        assert_eq!(first["status"], "open");
        assert_eq!(first["line"], json!(["e4", "e5"]), "the opponent replies");
        assert_eq!(repetitions(&id), 0);
        let moves = json!(["e4", "Bc4", "Qh5", "Qxf7"]);
        let solved = call("app.puzzles.answer", json!({ "id": id, "moves": moves }));
        assert_eq!(solved["status"], "solved");
        assert_eq!(solved["training"]["counted"], true);
        assert_eq!(repetitions(&id), 1);
        let again = call("app.puzzles.answer", json!({ "id": id, "moves": moves }));
        assert_eq!(again["training"]["counted"], false);
        assert_eq!(repetitions(&id), 1);
    }

    #[test]
    fn the_first_try_counts_also_when_it_was_wrong() {
        let id = mate();
        let wrong = call(
            "app.puzzles.answer",
            json!({ "id": id, "moves": ["e4", "Nf3"] }),
        );
        assert_eq!(
            (&wrong["status"], &wrong["wrong_move"]),
            (&json!("wrong"), &json!("Nf3"))
        );
        assert!(wrong["solution"].is_null());
        let moves = ["e4", "Bc4", "Qh5", "Qxf7"];
        call("app.puzzles.answer", json!({ "id": id, "moves": moves }));
        assert_eq!(repetitions(&id), 0);
    }

    #[test]
    fn help_goes_from_a_hint_to_the_solution() {
        let id = mate();
        let hint = call(
            "app.puzzles.answer",
            json!({ "id": id, "moves": ["e4"], "hint": true }),
        );
        assert_eq!(hint["hint"], "Look at the bishop on f1.");
        let shown = call(
            "app.puzzles.answer",
            json!({ "id": id, "show_solution": true }),
        );
        assert_eq!(shown["solution"][6], "Qxf7#");
        assert_eq!(shown["training"]["text"], "It comes back tomorrow.");
        assert!(refused("app.puzzles.answer", json!({ "id": "none" })).contains("'none'"));
    }

    #[test]
    fn the_training_of_today_has_its_kinds() {
        mate();
        let due = call("app.training.due", json!({ "kind": "lines" }));
        assert_eq!((&due["new"], &due["to_repeat"]), (&json!(1), &json!(0)));
        let next = call("app.puzzles.next", json!({ "kind": "lines" }));
        assert_eq!(next["puzzle"]["id"], due["puzzles"][0]["id"]);
        let mixed = json!({ "kind": "lines", "theme": "fork" });
        assert!(refused("app.puzzles.next", mixed).contains("kind"));
    }

    #[test]
    fn a_bundled_puzzle_counts_once_for_the_solver() {
        let puzzle = call("app.puzzles.next", json!({}))["puzzle"].clone();
        let id = puzzle["id"].as_str().expect("an id");
        assert_eq!(puzzle["tried_before"], false);
        let solution = puzzles::bundled()
            .find(id)
            .expect("bundled")
            .puzzle()
            .solution;
        let moves = solution.iter().step_by(2).collect::<Vec<_>>();
        let tried = json!({ "id": id, "moves": moves });
        let solved = call("app.puzzles.answer", tried.clone());
        assert_eq!(solved["status"], "solved");
        assert_eq!(solved["training"]["counted"], true);
        let again = call("app.puzzles.answer", tried);
        assert_eq!(again["training"]["counted"], false);
        let due = call("app.training.due", json!({}));
        assert_eq!(
            (&due["solved_today"], &due["to_repeat"]),
            (&json!(1), &json!(0))
        );
        assert!(due["rating"].is_null(), "one puzzle tells nothing yet");
    }
}
