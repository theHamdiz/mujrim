//! The day it is where the person lives.

use std::time::Duration;

/// Seconds since midnight, and the day as [`day_of`] counts.
fn now() -> (u64, u64) {
    #[cfg(unix)]
    {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seconds = now.map_or(0, |now| now.as_secs());
        let mut parts = std::mem::MaybeUninit::<libc::tm>::uninit();
        // A number of seconds that the system cannot count leaves the day of Greenwich.
        let Ok(time) = libc::time_t::try_from(seconds) else {
            return (seconds / 86_400, seconds % 86_400);
        };
        // SAFETY: nothing here changes the environment, both pointers are valid, and `parts` is read only if it was filled.
        let parts = unsafe {
            // The computer may have travelled since the last look.
            libc::tzset();
            if libc::localtime_r(&raw const time, parts.as_mut_ptr()).is_null() {
                return (seconds / 86_400, seconds % 86_400);
            }
            parts.assume_init()
        };
        let part = |value: i32| u64::try_from(value).unwrap_or(0);
        let day = day_of(
            part(parts.tm_year + 1900),
            part(parts.tm_mon + 1),
            part(parts.tm_mday),
        );
        let since = part(parts.tm_hour) * 3_600 + part(parts.tm_min) * 60 + part(parts.tm_sec);
        (day, since)
    }
    #[cfg(windows)]
    {
        // SAFETY: it only reads the clock.
        let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let day = day_of(now.wYear.into(), now.wMonth.into(), now.wDay.into());
        let since = u64::from(now.wHour) * 3_600 + u64::from(now.wMinute) * 60;
        (day, since + u64::from(now.wSecond))
    }
}

/// Days since 1970 where the person lives.
pub fn today() -> u64 {
    now().0
}

/// How long it is until the next day begins. An hour more or less when clocks are changed.
pub fn until_midnight() -> Duration {
    Duration::from_secs(86_400u64.saturating_sub(now().1).max(1))
}

pub use updater::dates::day_of;

/// Year, month and day of a day since 1970.
pub const fn date_of(day: u64) -> (u64, u64, u64) {
    let days = day + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    (era * 400 + year + (month <= 2) as u64, month, day)
}

/// "Mon, 8 February 2027".
pub fn in_words(day: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let (year, month, of_month) = date_of(day);
    let (name, month) = (DAYS[(day % 7) as usize], MONTHS[month as usize - 1]);
    format!("{name}, {of_month} {month} {year}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_dates_agree() {
        assert_eq!(day_of(1970, 1, 1), 0);
        assert_eq!(day_of(2027, 2, 8), 20_857);
        for day in 0..60_000 {
            let (year, month, of_month) = date_of(day);
            assert_eq!(day_of(year, month, of_month), day);
        }
        assert_eq!(date_of(day_of(2028, 2, 29) + 1), (2028, 3, 1));
        assert_eq!(in_words(day_of(2027, 2, 8)), "Mon, 8 February 2027");
        assert_eq!(in_words(day_of(2026, 12, 31)), "Thu, 31 December 2026");
    }

    #[test]
    fn the_day_here_is_at_most_one_off_from_that_in_greenwich() {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_secs();
        assert!(today().abs_diff(seconds / 86_400) <= 1);
        assert!(until_midnight() <= Duration::from_secs(86_400));
        assert!(until_midnight() > Duration::ZERO);
    }
}
