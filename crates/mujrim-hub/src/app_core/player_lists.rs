//! Lists of players somebody keeps, and what those on a list play in a position.

use std::path::PathBuf;

use mujrim_study::habits::{Choices, Habits};
use mujrim_study::{durable, pgn};
use serde::{Deserialize, Serialize};
use types::{Board, Move, Square};
use updater::games::Site;

use super::players::{self, Account};

/// More names than this cannot be told apart on a board.
pub const MOST: usize = 24;

/// Somebody on a list. One of the usernames may be empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Member {
    pub name: String,
    pub lichess: String,
    pub chess_com: String,
}

impl Member {
    fn is_empty(&self) -> bool {
        [&self.name, &self.lichess, &self.chess_com]
            .iter()
            .all(|text| text.trim().is_empty())
    }

    /// The name, or the username where there is none.
    pub fn label(&self) -> &str {
        [&self.name, &self.lichess, &self.chess_com]
            .into_iter()
            .find(|text| !text.is_empty())
            .map_or("", |text| text)
    }

    pub fn accounts(&self) -> Vec<Account> {
        [
            (Site::Lichess, &self.lichess),
            (Site::ChessCom, &self.chess_com),
        ]
        .into_iter()
        .filter_map(|(site, name)| Account::new(site, name).ok())
        .collect()
    }

    fn checked(&self) -> Result<Self, String> {
        let username = |site, name: &str| match name.trim() {
            "" => Ok(String::new()),
            name => Account::new(site, name).map(|account| account.name),
        };
        let member = Self {
            name: self.name.trim().to_owned(),
            lichess: username(Site::Lichess, &self.lichess)?,
            chess_com: username(Site::ChessCom, &self.chess_com)?,
        };
        if member.lichess.is_empty() && member.chess_com.is_empty() {
            return Err(format!(
                "{} needs a username on Lichess or Chess.com.",
                member.name
            ));
        }
        Ok(member)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerList {
    pub name: String,
    pub members: Vec<Member>,
}

impl PlayerList {
    /// The list without its empty rows, or what is wrong with it.
    pub fn checked(&self) -> Result<Self, String> {
        let name = self.name.trim().to_owned();
        if name.is_empty() {
            return Err("Give the list a name.".to_owned());
        }
        let members = self
            .members
            .iter()
            .filter(|member| !member.is_empty())
            .map(Member::checked)
            .collect::<Result<Vec<_>, _>>()?;
        match members.len() {
            0 => Err("Add at least one player.".to_owned()),
            1..=MOST => Ok(Self { name, members }),
            _ => Err(format!("A list holds up to {MOST} players.")),
        }
    }

    pub fn accounts(&self) -> Vec<Account> {
        self.members.iter().flat_map(Member::accounts).collect()
    }

    /// Those whose games were never fetched.
    pub fn missing(&self) -> Vec<Account> {
        let known = players::list();
        let mut accounts = self.accounts();
        accounts.retain(|account| !known.iter().any(|player| player.account.is(account)));
        accounts
    }
}

fn file() -> PathBuf {
    super::storage::data_dir().join("player-lists.json")
}

fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

pub fn load() -> Vec<PlayerList> {
    durable::read_to_show(&file())
}

fn load_to_change() -> Result<Vec<PlayerList>, String> {
    durable::read_to_change(&file())
}

fn write(lists: &[PlayerList]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(lists).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(super::storage::data_dir()).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&file(), &text)
}

/// Saves a list, in the place of the one that was called `before`. Returns it as it was saved.
pub fn save(list: &PlayerList, before: Option<&str>) -> Result<PlayerList, String> {
    let list = list.checked()?;
    let mut lists = load_to_change()?;
    let place = before.and_then(|name| lists.iter().position(|one| same(&one.name, name)));
    let taken = lists
        .iter()
        .enumerate()
        .any(|(at, one)| Some(at) != place && same(&one.name, &list.name));
    if taken {
        return Err(format!("There is a list called {} already.", list.name));
    }
    match place {
        Some(at) => lists[at] = list.clone(),
        None => lists.push(list.clone()),
    }
    write(&lists)?;
    Ok(list)
}

/// Whether there was such a list. The games of its players stay.
pub fn delete(name: &str) -> Result<bool, String> {
    let mut lists = load_to_change()?;
    let before = lists.len();
    lists.retain(|list| !same(&list.name, name));
    let found = lists.len() < before;
    if found {
        write(&lists)?;
    }
    Ok(found)
}

pub fn find(name: &str) -> Option<PlayerList> {
    load().into_iter().find(|list| same(&list.name, name))
}

/// The games of a list, counted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counted {
    pub list: PlayerList,
    /// How many games of each member are here.
    pub games: Vec<usize>,
    habits: Habits,
}

pub fn count(list: PlayerList) -> Counted {
    let games = list
        .members
        .iter()
        .map(|member| {
            let accounts = member.accounts();
            accounts.iter().flat_map(players::read).collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    Counted {
        habits: Habits::of(&games),
        games: games.iter().map(Vec::len).collect(),
        list,
    }
}

/// What a member plays here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub member: usize,
    pub name: String,
    pub choices: Choices,
    /// The moves of `choices` as people write them.
    pub sans: Vec<String>,
}

impl Answer {
    /// "45 of 60 games · then d4, Nf3"
    pub fn text(&self) -> String {
        const OTHERS: usize = 3;
        let times = self.choices.habits[0].record.games();
        let games = self.choices.games();
        let word = if games == 1 { "game" } else { "games" };
        let mut text = format!("{times} of {games} {word}");
        let others = self.sans.iter().skip(1).take(OTHERS);
        let others = others.map(String::as_str).collect::<Vec<_>>();
        if !others.is_empty() {
            text.push_str(&format!(" · then {}", others.join(", ")));
        }
        text
    }
}

/// An arrow with the names of those who play the move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedArrow {
    pub from: Square,
    pub to: Square,
    pub names: Vec<String>,
}

impl Counted {
    /// What the members play here, in the order of the list. Those who never were here are left
    /// out.
    pub fn answers(&self, board: &Board) -> Vec<Answer> {
        self.habits
            .here(board)
            .into_iter()
            .filter_map(|choices| {
                let name = self.list.members.get(choices.player)?.label().to_owned();
                let san = |uci: &str| pgn::uci_to_san(board, uci);
                Some(Answer {
                    member: choices.player,
                    name,
                    sans: choices.habits.iter().map(|habit| san(&habit.uci)).collect(),
                    choices,
                })
            })
            .collect()
    }
}

/// The favourite move of each player. Who plays the same shares an arrow, and the one with the
/// most names comes first.
pub fn arrows(answers: &[Answer]) -> Vec<NamedArrow> {
    let mut arrows: Vec<NamedArrow> = Vec::new();
    for answer in answers {
        let Some(mv) = Move::from_uci(&answer.choices.habits[0].uci) else {
            continue;
        };
        let same = |arrow: &&mut NamedArrow| (arrow.from, arrow.to) == (mv.from, mv.to);
        match arrows.iter_mut().find(same) {
            Some(arrow) => arrow.names.push(answer.name.clone()),
            None => arrows.push(NamedArrow {
                from: mv.from,
                to: mv.to,
                names: vec![answer.name.clone()],
            }),
        }
    }
    arrows.sort_by_key(|arrow| std::cmp::Reverse(arrow.names.len()));
    arrows
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use mujrim_study::opening::START_FEN;

    fn member(name: &str, lichess: &str, chess_com: &str) -> Member {
        Member {
            name: name.to_owned(),
            lichess: lichess.to_owned(),
            chess_com: chess_com.to_owned(),
        }
    }

    /// Two players with games here and one without.
    pub fn club() -> PlayerList {
        let games = |site, name: &str, moves: &[&str]| {
            let account = Account::new(site, name).expect("a name");
            let text = moves
                .iter()
                .enumerate()
                .map(|(number, moves)| {
                    format!(
                        "[Event \"Club\"]\n[Site \"https://example.org/{name}{number}\"]\n\
                         [White \"{name}\"]\n[Black \"Guest\"]\n[Result \"1-0\"]\n\n{moves} 1-0\n"
                    )
                })
                .collect::<Vec<_>>();
            players::tests::keep_for(&account, &text);
        };
        games(Site::Lichess, "ada_l", &["1. e4 e5 2. Nf3", "1. e4 c5"]);
        games(Site::ChessCom, "ada-c", &["1. d4 d5"]);
        games(Site::Lichess, "bo", &["1. e4 e6", "1. Nf3 d5"]);
        PlayerList {
            name: "Club".to_owned(),
            members: vec![
                member("Ada", "ada_l", "ada-c"),
                member("", "bo", ""),
                member("Cy", "", "cy"),
            ],
        }
    }

    #[test]
    fn a_list_is_checked_saved_renamed_and_deleted() {
        let mut list = PlayerList {
            name: " Team ".to_owned(),
            members: vec![
                member(" Ada ", "https://lichess.org/@/ada_l", ""),
                Member::default(),
            ],
        };
        let saved = save(&list, None).expect("a list");
        assert_eq!(saved.name, "Team");
        assert_eq!(saved.members, [member("Ada", "ada_l", "")]);
        assert!(save(&list, None).unwrap_err().contains("already"));
        list.name = "Rivals".to_owned();
        save(&list, Some("team")).expect("a new name");
        assert!(find("Team").is_none());
        assert_eq!(find("rivals").expect("the list").members.len(), 1);
        list.members[0].lichess = String::new();
        assert!(list.checked().unwrap_err().contains("Ada needs a username"));
        list.members.clear();
        assert!(list.checked().is_err());
        assert!(delete("Rivals").expect("no error"));
        assert!(!delete("Rivals").expect("no error"));
        assert!(load().is_empty());
    }

    #[test]
    fn the_games_of_both_sites_count_for_one_player() {
        types::init();
        let counted = count(club());
        assert_eq!(counted.games, [3, 2, 0]);
        let board = Board::from_fen(START_FEN).expect("the start");
        let answers = counted.answers(&board);
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].name, "Ada");
        assert_eq!(answers[0].text(), "2 of 3 games · then d4");
        assert_eq!((answers[1].name.as_str(), answers[1].member), ("bo", 1));
        let arrows = arrows(&answers);
        assert_eq!(arrows.len(), 1);
        assert_eq!(arrows[0].names, ["Ada", "bo"]);
        assert_eq!(arrows[0].to, Square::E4);
    }

    #[test]
    fn only_those_without_games_are_missing() {
        let missing = club().missing();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].name, "cy");
    }
}
