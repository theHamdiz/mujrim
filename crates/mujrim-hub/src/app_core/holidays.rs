//! Holidays that the app dresses up for, and the days they fall on.
//!
//! Islamic months come from the Umm al-Qura calendar, the official one of Saudi Arabia, which is
//! in here as a table. It is calculated in advance, and some months begin a day earlier or later
//! once the new moon is looked for. So the days of these are asked from a free service that
//! follows what the High Judiciary Council there announces, and somebody who lives where the month
//! begins on another day can move all of them.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::backdrop::Scene;
use super::calendar::{date_of, day_of};
use super::palette::BoardTheme;
use super::{radio, storage};
use mujrim_study::durable;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Holiday {
    NewYear,
    IslamicNewYear,
    Ashura,
    Mawlid,
    IsraAndMiraj,
    Ramadan,
    EidAlFitr,
    EidAlAdha,
}

/// When a holiday of the Islamic calendar begins, and on how many days it is kept. `None` lasts
/// until the month ends.
struct Kept {
    month: u32,
    day: u64,
    days: Option<u64>,
}

impl Holiday {
    pub const ALL: [Self; 8] = [
        Self::NewYear,
        Self::IslamicNewYear,
        Self::Ashura,
        Self::Mawlid,
        Self::IsraAndMiraj,
        Self::Ramadan,
        Self::EidAlFitr,
        Self::EidAlAdha,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::NewYear => "New Year",
            Self::IslamicNewYear => "Islamic New Year",
            Self::Ashura => "Ashura",
            Self::Mawlid => "Mawlid",
            Self::IsraAndMiraj => "Isra and Mi’raj",
            Self::Ramadan => "Ramadan",
            Self::EidAlFitr => "Eid al-Fitr",
            Self::EidAlAdha => "Eid al-Adha",
        }
    }

    pub const fn greeting(self) -> &'static str {
        match self {
            Self::NewYear => "Happy New Year",
            Self::IslamicNewYear => "A blessed new Hijri year",
            Self::Ashura => "A blessed Ashura",
            Self::Mawlid => "A blessed Mawlid",
            Self::IsraAndMiraj => "A blessed night of Isra and Mi’raj",
            Self::Ramadan => "Ramadan Mubarak",
            Self::EidAlFitr | Self::EidAlAdha => "Eid Mubarak",
        }
    }

    pub const fn colors(self) -> BoardTheme {
        match self {
            Self::NewYear => BoardTheme::Fireworks,
            Self::Ramadan => BoardTheme::Lanterns,
            Self::Ashura => BoardTheme::StillWater,
            Self::EidAlAdha => BoardTheme::Pilgrims,
            _ => BoardTheme::Crescent,
        }
    }

    pub const fn scene(self) -> Scene {
        match self {
            Self::NewYear => Scene::Fireworks,
            Self::Ramadan => Scene::Lanterns,
            Self::Ashura => Scene::StillWater,
            Self::EidAlAdha => Scene::Pilgrims,
            _ => Scene::Crescent,
        }
    }

    /// None for what follows the calendar of everybody.
    const fn kept(self) -> Option<Kept> {
        let (month, day, days) = match self {
            Self::NewYear => return None,
            Self::IslamicNewYear => (1, 1, Some(1)),
            Self::Ashura => (1, 9, Some(2)),
            Self::Mawlid => (3, 12, Some(1)),
            Self::IsraAndMiraj => (7, 27, Some(1)),
            Self::Ramadan => (9, 1, None),
            Self::EidAlFitr => (10, 1, Some(3)),
            Self::EidAlAdha => (12, 10, Some(4)),
        };
        Some(Kept { month, day, days })
    }
}

/// One holiday in one year of its calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occasion {
    pub holiday: Holiday,
    pub year: u32,
    /// The first and the last day, since 1970.
    pub first: u64,
    pub last: u64,
}

/// An occasion that the person does not want to see any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutOff {
    pub holiday: Holiday,
    pub year: u32,
}

impl From<&Occasion> for PutOff {
    fn from(&Occasion { holiday, year, .. }: &Occasion) -> Self {
        Self { holiday, year }
    }
}

/// What is set for holidays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Festive {
    /// Whether the app dresses up at all.
    pub on: bool,
    /// Whether the days of Islamic months are asked from the service.
    pub confirm: bool,
    /// Days that Islamic months begin later where the person lives, or earlier if negative.
    pub later: i64,
    /// Those the app does not dress up for.
    pub without: BTreeSet<Holiday>,
    /// The newest last.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub put_off: Vec<PutOff>,
}

impl Default for Festive {
    fn default() -> Self {
        Self {
            on: true,
            confirm: true,
            later: 0,
            without: BTreeSet::new(),
            put_off: Vec::new(),
        }
    }
}

/// How far the months can be moved.
pub const LATER: RangeInclusive<i64> = -2..=2;

impl Festive {
    /// Whether the app wears this one.
    pub fn wears(&self, occasion: &Occasion) -> bool {
        self.on && !self.without.contains(&occasion.holiday) && !self.is_put_off(occasion)
    }

    /// What the app wears on `day`. Of two it is the shorter one, as New Year in the month of
    /// Ramadan, and who puts that off sees neither.
    pub fn worn(&self, moons: &Moons, day: u64) -> Option<Occasion> {
        let mut kept = moons.on(day, self.later).into_iter();
        kept.find(|one| !self.without.contains(&one.holiday))
            .filter(|one| self.wears(one))
    }

    pub fn is_put_off(&self, occasion: &Occasion) -> bool {
        self.put_off.contains(&PutOff::from(occasion))
    }

    pub fn put_off(&mut self, occasion: &Occasion) {
        /// More than are kept at the same time.
        const MOST: usize = 4;
        if !self.is_put_off(occasion) {
            self.put_off.push(PutOff::from(occasion));
        }
        let old = self.put_off.len().saturating_sub(MOST);
        self.put_off.drain(..old);
    }
}

// --- The calendar --------------------------------------------------------------------------

/// The first year of the table, and the day on which it begins.
const FIRST_YEAR: u32 = 1447;
const FIRST_DAY: u64 = 20_265;
/// The months of each year with 30 days, from the lowest bit on. The others have 29.
const LONG_MONTHS: [u16; 54] = [
    0x55d, 0xada, 0x6d4, 0x6a5, 0xb27, 0xa4d, 0x4ad, 0x56d, 0xb5a, 0x754, 0xf49, 0xe92, 0xd26,
    0xa56, 0x356, 0x6b5, 0xbaa, 0xb92, 0xb25, 0x68b, 0xa9b, 0x55a, 0xada, 0x5b4, 0xda9, 0xb52,
    0xa9a, 0x536, 0x276, 0x575, 0xaf2, 0x6d4, 0x6a9, 0x555, 0x2ad, 0x4bd, 0x9ba, 0x574, 0xb69,
    0xb52, 0xa95, 0x52d, 0xa5d, 0x4da, 0xad9, 0x6b2, 0xe95, 0xe2a, 0xc96, 0x92e, 0xaad, 0x56a,
    0xd65, 0xd4a,
];

/// The days of the first `months` months of a year.
const fn days_of(long: u16, months: u32) -> u64 {
    months as u64 * 29 + (long & ((1 << months) - 1)).count_ones() as u64
}

/// The day on which a month begins by the table. It ends with the year 1500, in 2077.
fn calculated(year: u32, month: u32) -> Option<u64> {
    let index = year.checked_sub(FIRST_YEAR)? as usize;
    let before: u64 = LONG_MONTHS
        .get(..index)?
        .iter()
        .map(|long| days_of(*long, 12))
        .sum();
    let within = match LONG_MONTHS.get(index) {
        Some(long) => days_of(*long, month - 1),
        None if month == 1 => 0,
        None => return None,
    };
    Some(FIRST_DAY + before + within)
}

/// What the service said about the beginning of a month.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Moon {
    /// Days after the one in the table.
    later: i64,
    /// The day on which it was asked.
    asked: u64,
}

/// What is known about the beginning of months, by the number of each since the year 0.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Moons {
    months: BTreeMap<u32, Moon>,
}

const fn number(year: u32, month: u32) -> u32 {
    year * 12 + month - 1
}

/// The months whose beginning is announced.
const ANNOUNCED: [u32; 4] = [1, 9, 10, 12];
/// Days around the beginning of a month in which the answer can still change.
const OPEN_DAYS: u64 = 2;

impl Moons {
    fn file() -> std::path::PathBuf {
        storage::data_dir().join("moons.json")
    }

    pub fn read() -> Self {
        durable::read_text(&Self::file())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn begins(&self, year: u32, month: u32, later: i64) -> Option<u64> {
        let known = self.months.get(&number(year, month));
        let moved = known.map_or(0, |moon| moon.later) + later;
        calculated(year, month)?.checked_add_signed(moved)
    }

    fn occasion(&self, holiday: Holiday, year: u32, later: i64) -> Option<Occasion> {
        let kept = holiday.kept()?;
        let first = self.begins(year, kept.month, later)? + kept.day - 1;
        let last = match kept.days {
            Some(days) => first + days - 1,
            None => {
                let (year, month) = (year + kept.month / 12, kept.month % 12 + 1);
                self.begins(year, month, later)?.checked_sub(1)?
            }
        };
        Some(Occasion {
            holiday,
            year,
            first,
            last,
        })
    }

    /// Every occasion in the years around `day`, the earliest first.
    fn around(&self, day: u64, later: i64) -> Vec<Occasion> {
        let (year, ..) = date_of(day);
        let mut all: Vec<Occasion> = (year..=year + 1)
            .map(|year| Occasion {
                holiday: Holiday::NewYear,
                year: year as u32,
                first: day_of(year - 1, 12, 31),
                last: day_of(year, 1, 2),
            })
            .collect();
        // 33 of their years are about as long as 32 of ours.
        let about = (year.saturating_sub(622) * 33 / 32) as u32;
        for year in about.saturating_sub(1)..=about + 3 {
            let of_year = Holiday::ALL.into_iter();
            all.extend(of_year.filter_map(|holiday| self.occasion(holiday, year, later)));
        }
        all.sort_by_key(|one| (one.first, one.last));
        all
    }

    /// What is kept on `day`, the shortest first.
    pub fn on(&self, day: u64, later: i64) -> Vec<Occasion> {
        let mut kept = self.around(day, later);
        kept.retain(|one| (one.first..=one.last).contains(&day));
        kept.sort_by_key(|one| one.last - one.first);
        kept
    }

    /// The next time of each holiday, or the one that is going on, the earliest first.
    pub fn next(&self, day: u64, later: i64) -> Vec<Occasion> {
        let mut seen = BTreeSet::new();
        let all = self.around(day, later).into_iter();
        all.filter(|one| one.last >= day && seen.insert(one.holiday))
            .collect()
    }

    /// The months to ask about on `day`.
    fn open(&self, day: u64) -> Vec<(u32, u32)> {
        let about = (date_of(day).0.saturating_sub(622) * 33 / 32) as u32;
        let months = (about.saturating_sub(1)..=about + 3)
            .flat_map(|year| ANNOUNCED.map(|month| (year, month)));
        months
            .filter(|&(year, month)| {
                let Some(first) = calculated(year, month) else {
                    return false;
                };
                let asked = self.months.get(&number(year, month)).map(|moon| moon.asked);
                // A clock that was ahead has asked too early.
                let may_change = |asked| asked > day || (asked < day && asked < first + OPEN_DAYS);
                (first.saturating_sub(OPEN_DAYS)..first + 30).contains(&day)
                    && asked.is_none_or(may_change)
            })
            .collect()
    }

    /// Asks for what may have changed by `day`. Whether there was something new. What was answered
    /// before an error is kept.
    pub fn confirm(&mut self, host: &str, day: u64) -> Result<bool, String> {
        let open = self.open(day);
        let mut ended = Ok(!open.is_empty());
        let mut answers = 0;
        for &(year, month) in &open {
            match ask(host, year, month) {
                Ok(later) => {
                    let moon = Moon { later, asked: day };
                    self.months.insert(number(year, month), moon);
                    answers += 1;
                }
                Err(error) => {
                    ended = Err(error);
                    break;
                }
            }
        }
        if answers == 0 {
            return ended;
        }
        // Years that are over are of no use.
        let oldest = number(open[0].0.saturating_sub(1), 1);
        self.months.retain(|month, _| *month >= oldest);
        let text = serde_json::to_string(self).map_err(|error| error.to_string())?;
        durable::atomic_write_text(&Self::file(), &text)?;
        ended
    }

    /// Whether there is something to ask on `day`.
    pub fn is_open(&self, day: u64) -> bool {
        !self.open(day).is_empty()
    }

    /// Whether the service has confirmed the month in which this begins.
    pub fn confirmed(&self, occasion: &Occasion) -> bool {
        occasion
            .holiday
            .kept()
            .is_some_and(|kept| self.months.contains_key(&number(occasion.year, kept.month)))
    }
}

/// The service for the days of Islamic months. It learns nothing but the month.
pub const SERVICE: &str = "https://api.aladhan.com";

/// How many days later than in the table a month begins.
fn ask(host: &str, year: u32, month: u32) -> Result<i64, String> {
    const MOST_BYTES: u64 = 64 * 1024;
    let address = format!("{host}/v1/hToG/01-{month:02}-{year}?calendarMethod=HJCoSA");
    let answer = radio::client()?
        .get(address)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|_| "The service for Islamic dates cannot be reached.".to_owned())?;
    let mut text = String::new();
    answer
        .take(MOST_BYTES)
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    answered(&text, year, month)
        .ok_or_else(|| "The answer about Islamic dates makes no sense.".to_owned())
}

/// Reads an answer. One that is not about this month, or far from the table, is not believed.
fn answered(text: &str, year: u32, month: u32) -> Option<i64> {
    #[derive(Deserialize)]
    struct Answer {
        data: Days,
    }
    #[derive(Deserialize)]
    struct Days {
        hijri: Day,
        gregorian: Day,
    }
    #[derive(Deserialize)]
    struct Day {
        date: String,
    }
    let answer: Answer = serde_json::from_str(text).ok()?;
    if answer.data.hijri.date != format!("01-{month:02}-{year}") {
        return None;
    }
    let mut parts = answer.data.gregorian.date.split('-').map(str::parse::<u64>);
    let (day, month_here, year_here) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    if !(1..=31).contains(&day)
        || !(1..=12).contains(&month_here)
        || !(2020..=2100).contains(&year_here)
    {
        return None;
    }
    let begins = i64::try_from(day_of(year_here, month_here, day)).ok()?;
    let later = begins - i64::try_from(calculated(year, month)?).ok()?;
    LATER.contains(&later).then_some(later)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::app_core::likeness::tests::site;

    fn day(year: u64, month: u64, day: u64) -> u64 {
        day_of(year, month, day)
    }

    #[test]
    fn months_begin_when_the_calendar_says() {
        // From the Umm al-Qura calendar as it is published.
        for (year, month, begins) in [
            (1447, 9, day(2026, 2, 18)),
            (1447, 10, day(2026, 3, 20)),
            (1447, 12, day(2026, 5, 18)),
            (1448, 1, day(2026, 6, 16)),
            (1448, 9, day(2027, 2, 8)),
            (1448, 10, day(2027, 3, 9)),
            (1448, 12, day(2027, 5, 7)),
            (1500, 1, day(2076, 11, 28)),
            (1501, 1, day(2077, 11, 17)),
        ] {
            assert_eq!(calculated(year, month), Some(begins), "{month}/{year}");
        }
        assert_eq!(calculated(1446, 12), None);
        assert_eq!(calculated(1501, 2), None);
    }

    #[test]
    fn a_month_begins_within_two_days_of_the_new_moon() {
        // A new moon of January 2000 and the usual time between two.
        const MOON: f64 = 10_962.76;
        const MONTH: f64 = 29.530_588;
        for year in FIRST_YEAR..=1500 {
            for month in 1..=12 {
                let begins = calculated(year, month).expect("a day") as f64;
                let age = (begins - MOON).rem_euclid(MONTH);
                let age = if age > 20.0 { age - MONTH } else { age };
                assert!((-0.8..2.6).contains(&age), "{month}/{year}: {age}");
            }
        }
    }

    #[test]
    fn each_holiday_has_its_days() {
        let moons = Moons::default();
        let on = |year, month, of_month| {
            let found = moons.on(day(year, month, of_month), 0);
            found.first().map(|one| one.holiday)
        };
        assert_eq!(on(2026, 12, 30), None);
        assert_eq!(on(2026, 12, 31), Some(Holiday::NewYear));
        assert_eq!(on(2027, 1, 2), Some(Holiday::NewYear));
        assert_eq!(on(2027, 1, 3), None);
        assert_eq!(on(2027, 1, 5), Some(Holiday::IsraAndMiraj));
        assert_eq!(on(2027, 2, 7), None);
        assert_eq!(on(2027, 2, 8), Some(Holiday::Ramadan));
        assert_eq!(on(2027, 3, 8), Some(Holiday::Ramadan));
        assert_eq!(on(2027, 3, 9), Some(Holiday::EidAlFitr));
        assert_eq!(on(2027, 3, 12), None);
        assert_eq!(on(2027, 5, 16), Some(Holiday::EidAlAdha));
        assert_eq!(on(2027, 5, 20), None);
        assert_eq!(on(2027, 6, 6), Some(Holiday::IslamicNewYear));
        assert_eq!(on(2027, 6, 15), Some(Holiday::Ashura));
        assert_eq!(on(2027, 8, 14), Some(Holiday::Mawlid));
        // Ramadan and New Year fall together in 2030.
        assert_eq!(on(2030, 12, 30), Some(Holiday::Ramadan));
        assert_eq!(on(2031, 1, 1), Some(Holiday::NewYear));
        assert_eq!(on(2031, 1, 3), Some(Holiday::Ramadan));
        assert_eq!(on(2090, 5, 5), None);
        let next = moons.next(day(2027, 1, 2), 0);
        assert_eq!(next.len(), Holiday::ALL.len());
        assert!(next.is_sorted_by_key(|one| one.first));
        assert_eq!(next[0].holiday, Holiday::NewYear);
    }

    #[test]
    fn people_can_move_the_months_and_switch_things_off() {
        let moons = Moons::default();
        let before = moons.on(day(2027, 2, 7), -1)[0];
        assert_eq!(
            (before.holiday, before.last),
            (Holiday::Ramadan, day(2027, 3, 7))
        );
        assert!(moons.on(day(2027, 2, 8), 1).is_empty());
        let mut festive = Festive::default();
        assert!(festive.wears(&before));
        festive.put_off(&before);
        assert!(!festive.wears(&before));
        let next = moons.on(day(2028, 1, 29), 0)[0];
        assert!(festive.wears(&next), "only this year was put off");
        festive.without.insert(Holiday::Ramadan);
        assert!(!festive.wears(&next));
        let text = toml::to_string(&festive).expect("text");
        assert_eq!(toml::from_str::<Festive>(&text), Ok(festive));
    }

    #[test]
    fn new_year_in_ramadan_leaves_ramadan_alone() {
        let moons = Moons::default();
        let mut festive = Festive::default();
        let worn = |festive: &Festive, year, month, of_month| {
            let worn = festive.worn(&moons, day(year, month, of_month));
            worn.map(|one| one.holiday)
        };
        assert_eq!(worn(&festive, 2031, 1, 1), Some(Holiday::NewYear));
        festive.without.insert(Holiday::NewYear);
        assert_eq!(worn(&festive, 2031, 1, 1), Some(Holiday::Ramadan));
        festive.without.clear();
        let new_year = festive.worn(&moons, day(2031, 1, 1)).expect("New Year");
        festive.put_off(&new_year);
        festive.put_off(&new_year);
        assert_eq!(festive.put_off.len(), 1);
        assert_eq!(worn(&festive, 2031, 1, 1), None, "the own look stays");
        assert_eq!(worn(&festive, 2031, 1, 3), Some(Holiday::Ramadan));
        let ramadan = festive.worn(&moons, day(2031, 1, 3)).expect("Ramadan");
        festive.put_off(&ramadan);
        assert!(festive.is_put_off(&new_year) && festive.is_put_off(&ramadan));
    }

    pub fn answer(hijri: &str, gregorian: &str) -> Vec<u8> {
        format!(
            r#"{{"code":200,"data":{{"hijri":{{"date":"{hijri}"}},"gregorian":{{"date":"{gregorian}"}}}}}}"#
        )
        .into_bytes()
    }

    #[test]
    fn the_service_corrects_a_month_once_it_is_announced() {
        let host = site(vec![(
            "/v1/hToG/01-09-1448?calendarMethod=HJCoSA",
            answer("01-09-1448", "09-02-2027"),
        )])
        .lichess;
        let mut moons = Moons::default();
        assert_eq!(
            moons.confirm(&host, day(2027, 2, 5)),
            Ok(false),
            "too early"
        );
        assert_eq!(moons.confirm(&host, day(2027, 2, 7)), Ok(true));
        assert_eq!(Moons::read(), moons);
        assert!(moons.on(day(2027, 2, 8), 0).is_empty());
        let ramadan = moons.on(day(2027, 2, 9), 0)[0];
        assert!(moons.confirmed(&ramadan));
        assert!(!moons.is_open(day(2027, 2, 7)), "once a day");
        assert!(moons.is_open(day(2027, 2, 8)), "until it has begun");
        assert_eq!(moons.confirm(&host, day(2027, 2, 10)), Ok(true));
        assert!(!moons.is_open(day(2027, 2, 11)), "and then no more");
        assert!(moons.is_open(day(2027, 2, 7)), "the clock was ahead");
        assert!(
            moons
                .confirm("http://127.0.0.1:9", day(2027, 3, 8))
                .is_err()
        );
        assert!(
            !moons.on(day(2027, 3, 9), 0).is_empty(),
            "the table still holds"
        );
    }

    #[test]
    fn answers_that_cannot_be_right_are_not_believed() {
        let read = |hijri, gregorian| {
            let text = String::from_utf8(answer(hijri, gregorian)).expect("text");
            answered(&text, 1448, 9)
        };
        assert_eq!(read("01-09-1448", "08-02-2027"), Some(0));
        assert_eq!(read("01-09-1448", "07-02-2027"), Some(-1));
        assert_eq!(read("01-10-1448", "08-02-2027"), None);
        assert_eq!(read("01-09-1448", "08-03-2027"), None);
        assert_eq!(read("01-09-1448", "99999999999-02-2027"), None);
        assert_eq!(read("01-09-1448", "0-0-0"), None);
        assert_eq!(read("01-09-1448", ""), None);
        assert_eq!(answered("<html>", 1448, 9), None);
    }
}
