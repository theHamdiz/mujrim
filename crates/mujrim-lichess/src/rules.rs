//! Which challenges a bot takes.

use serde::{Deserialize, Serialize};

use crate::{Challenge, Pace, Reason, Ruleset, Speed};

/// What a bot accepts. Everything here is a choice of its owner. Beyond it Lichess lets bots play
/// no UltraBullet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Acceptance {
    pub speeds: Vec<Speed>,
    pub rulesets: Vec<Ruleset>,
    /// The seconds at the start, from and to.
    pub limit: (u32, u32),
    /// The seconds for each move, from and to.
    pub increment: (u32, u32),
    /// Games in which a move may take days.
    pub correspondence: bool,
    pub rated: bool,
    pub casual: bool,
    pub bots: bool,
    pub people: bool,
    /// How many games go on at a time.
    pub at_once: usize,
    /// How many games with other bots begin within a day.
    pub bot_games_a_day: Option<u32>,
}

impl Default for Acceptance {
    /// Casual and rated chess from one minute on, one game at a time.
    fn default() -> Self {
        Self {
            speeds: vec![Speed::Bullet, Speed::Blitz, Speed::Rapid, Speed::Classical],
            rulesets: vec![Ruleset::Standard],
            limit: (60, 3600),
            increment: (0, 60),
            correspondence: false,
            rated: true,
            casual: true,
            bots: true,
            people: true,
            at_once: 1,
            bot_games_a_day: Some(50),
        }
    }
}

/// What a bot does already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Load {
    pub games: usize,
    /// Games with other bots that began within a day.
    pub bot_games_today: u32,
}

impl Acceptance {
    /// Says yes, or why not in a way that Lichess can pass on.
    pub fn judge(&self, challenge: &Challenge, load: Load) -> Result<(), Reason> {
        match challenge.ruleset {
            Some(ruleset) if self.rulesets.contains(&ruleset) => {}
            _ if self.rulesets == [Ruleset::Standard] => return Err(Reason::Standard),
            _ => return Err(Reason::Variant),
        }
        match challenge.rated {
            true if !self.rated => return Err(Reason::Casual),
            false if !self.casual => return Err(Reason::Rated),
            _ => {}
        }
        let is_bot = challenge
            .challenger
            .as_ref()
            .is_some_and(crate::Player::is_bot);
        match is_bot {
            true if !self.bots => return Err(Reason::NoBot),
            false if !self.people => return Err(Reason::OnlyBot),
            _ => {}
        }
        self.judge_pace(challenge.pace)?;
        let full_day = is_bot && !self.has_room_for_bots(load);
        if load.games >= self.at_once || full_day {
            return Err(Reason::Later);
        }
        Ok(())
    }

    pub(crate) fn has_room_for_bots(&self, load: Load) -> bool {
        self.bot_games_a_day
            .is_none_or(|most| load.bot_games_today < most)
    }

    fn judge_pace(&self, pace: Pace) -> Result<(), Reason> {
        let Pace::Clock { limit, increment } = pace else {
            return if self.correspondence {
                Ok(())
            } else {
                Err(Reason::TooSlow)
            };
        };
        let speed = pace.speed();
        if speed == Speed::UltraBullet {
            return Err(Reason::TooFast);
        }
        if !self.speeds.contains(&speed) {
            return Err(if self.speeds.iter().all(|&taken| speed < taken) {
                Reason::TooFast
            } else if self.speeds.iter().all(|&taken| speed > taken) {
                Reason::TooSlow
            } else {
                Reason::TimeControl
            });
        }
        let within = |(from, to): (u32, u32), value: u32| (from..=to).contains(&value);
        if within(self.limit, limit) && within(self.increment, increment) {
            Ok(())
        } else {
            Err(Reason::TimeControl)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn challenge(id: &str, title: &str, ruleset: &str, limit: u32, rated: bool) -> String {
        format!(
            r#"{{"id":"{id}","url":"x","status":"created","challenger":{{"id":"bob","name":"Bob","title":{title}}},"destUser":{{"id":"ada","name":"Ada"}},"variant":{{"key":"{ruleset}"}},"rated":{rated},"speed":"blitz","timeControl":{{"type":"clock","limit":{limit},"increment":0}},"color":"random","perf":{{}}}}"#
        )
    }

    fn read(title: &str, ruleset: &str, limit: u32, rated: bool) -> Challenge {
        serde_json::from_str(&challenge("qwertyui", title, ruleset, limit, rated)).unwrap()
    }

    #[test]
    fn each_refusal_has_its_reason() {
        let usual = Acceptance::default();
        let fine = read("null", "standard", 180, true);
        let bot = read("\"BOT\"", "standard", 180, true);
        let free = Load::default();
        assert_eq!(usual.judge(&fine, free), Ok(()));
        assert_eq!(usual.judge(&bot, free), Ok(()));

        let judge = |change: fn(&mut Acceptance), challenge: &Challenge| {
            let mut acceptance = Acceptance::default();
            change(&mut acceptance);
            acceptance.judge(challenge, free).unwrap_err()
        };
        assert_eq!(
            judge(|_| {}, &read("null", "atomic", 180, true)),
            Reason::Standard
        );
        assert_eq!(
            judge(
                |rules| rules.rulesets.push(Ruleset::Horde),
                &read("null", "newVariant", 180, true)
            ),
            Reason::Variant
        );
        assert_eq!(judge(|rules| rules.rated = false, &fine), Reason::Casual);
        assert_eq!(
            judge(
                |rules| rules.casual = false,
                &read("null", "standard", 180, false)
            ),
            Reason::Rated
        );
        assert_eq!(judge(|rules| rules.bots = false, &bot), Reason::NoBot);
        assert_eq!(judge(|rules| rules.people = false, &fine), Reason::OnlyBot);
        assert_eq!(
            judge(|_| {}, &read("null", "standard", 15, true)),
            Reason::TooFast
        );
        assert_eq!(
            judge(|rules| rules.speeds = vec![Speed::Rapid], &fine),
            Reason::TooFast
        );
        assert_eq!(
            judge(|rules| rules.speeds = vec![Speed::Bullet], &fine),
            Reason::TooSlow
        );
        assert_eq!(
            judge(|rules| rules.increment = (1, 10), &fine),
            Reason::TimeControl
        );
        let slow = Challenge {
            pace: Pace::Days { days: 3 },
            ..fine.clone()
        };
        assert_eq!(judge(|_| {}, &slow), Reason::TooSlow);
    }

    #[test]
    fn a_busy_bot_says_later() {
        let usual = Acceptance::default();
        let (person, bot) = (
            read("null", "standard", 180, true),
            read("\"BOT\"", "standard", 180, true),
        );
        let busy = Load {
            games: 1,
            bot_games_today: 0,
        };
        assert_eq!(usual.judge(&person, busy), Err(Reason::Later));
        let full = Load {
            games: 0,
            bot_games_today: 50,
        };
        assert_eq!(usual.judge(&bot, full), Err(Reason::Later));
        assert_eq!(usual.judge(&person, full), Ok(()));
    }

    #[test]
    fn rules_are_plain_data() {
        let text = serde_json::to_string(&Acceptance::default()).unwrap();
        assert_eq!(
            serde_json::from_str::<Acceptance>(&text).unwrap(),
            Acceptance::default()
        );
        let few: Acceptance = serde_json::from_str(r#"{"at_once":3}"#).unwrap();
        assert_eq!(few.at_once, 3);
        assert!(few.rated);
    }
}
