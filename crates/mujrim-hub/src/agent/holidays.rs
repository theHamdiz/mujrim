//! The holidays that the app dresses up for.

use serde_json::{Value, json};

use super::Tool;
use super::input::{Nothing, input, tool};
use crate::app_core::calendar;
use crate::app_core::holidays::{Holiday, Moons};
use crate::app_core::settings::AppSettings;

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.holidays.list",
        Nothing,
        list,
        "List the next holidays that the app dresses up for, with their days as year-month-day. \
         Islamic ones follow the calendar of Saudi Arabia, and say whether the day was announced \
         or is still a calculation. Asks nobody.",
    ),
    tool!(
        "app.holidays.wear",
        Wear,
        wear,
        "Put the look of the present holiday off until the next one, or on again.",
    ),
];

input!(Wear {
    /// True to wear it, false to go back to the chosen look.
    wear: bool,
});

fn date(day: u64) -> String {
    let (year, month, day) = calendar::date_of(day);
    format!("{year:04}-{month:02}-{day:02}")
}

fn list(_: Nothing) -> Result<Value, String> {
    let (settings, moons, today) = (AppSettings::load(), Moons::read(), calendar::today());
    let worn = settings.festive.worn(&moons, today);
    let next = moons.next(today, settings.festive.later);
    let next = next.iter().map(|one| {
        json!({
            "holiday": one.holiday.label(),
            "first_day": date(one.first),
            "last_day": date(one.last),
            "announced": one.holiday == Holiday::NewYear || moons.confirmed(one),
            "dresses_up": settings.festive.wears(one),
        })
    });
    Ok(json!({
        "today": date(today),
        "worn_now": worn.map(|one| one.holiday.label()),
        "next": next.collect::<Vec<_>>(),
    }))
}

fn wear(Wear { wear }: Wear) -> Result<Value, String> {
    let mut settings = AppSettings::load();
    if wear {
        settings.festive.put_off.clear();
    } else {
        let kept = Moons::read().on(calendar::today(), settings.festive.later);
        settings.worn = kept.first().copied();
        if settings.worn.is_none() {
            return Err("Today is none of the holidays.".to_owned());
        }
        settings.wear_own_look();
    }
    settings.try_save()?;
    list(Nothing {})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};

    #[test]
    fn the_next_year_has_every_holiday() {
        let told = call("app.holidays.list", json!({}));
        let next = told["next"].as_array().expect("holidays");
        assert_eq!(next.len(), Holiday::ALL.len());
        let firsts = next.iter().map(|one| one["first_day"].as_str());
        assert!(firsts.is_sorted(), "{told}");
    }

    #[test]
    fn a_look_that_was_put_off_can_be_worn_again() {
        let worn = !Moons::read().on(calendar::today(), 0).is_empty();
        if worn {
            let off = call("app.holidays.wear", json!({ "wear": false }));
            assert!(off["worn_now"].is_null());
        } else {
            let why = refused("app.holidays.wear", json!({ "wear": false }));
            assert_eq!(why, "Today is none of the holidays.");
        }
        let on = call("app.holidays.wear", json!({ "wear": true }));
        assert_eq!(!on["worn_now"].is_null(), worn);
    }
}
