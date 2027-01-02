//! Days as numbers.

/// Days from the first of January 1970 to a date after it.
pub const fn day_of(year: u64, month: u64, day: u64) -> u64 {
    // Years that start in March have their leap day at the end.
    let year = if month <= 2 { year - 1 } else { year };
    let shifted = (month + 9) % 12;
    let of_year = (153 * shifted + 2) / 5 + day - 1;
    let of_era = (year % 400) * 365 + (year % 400) / 4 - (year % 400) / 100 + of_year;
    (year / 400 * 146_097 + of_era).saturating_sub(719_468)
}
