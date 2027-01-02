//! What a game is worth in rating points.

use serde_json::{Value, json};

use super::Tool;
use super::input::{input, tool};
use crate::app_core::table_clock::{Pace, Worth, rating_of};

pub const TOOLS: &[Tool] = &[tool!(
    "app.rating.change",
    Change,
    change,
    "Tell which score to expect against a rating, and what a win, a draw and a loss change, as \
     FIDE counts it.",
)];

input!(Change {
    /// Rating of the player, from 100 to 4000.
    own: u16,
    /// Rating of the opponent, from 100 to 4000.
    other: u16,
    /// 10 from 2400 on, 20, or 40 for the first 30 games and for the young. Default: 20.
    k_factor: Option<u16>,
});

fn change(input: Change) -> Result<Value, String> {
    let rating = |name: &str, value: u16| {
        rating_of(&value.to_string()).ok_or_else(|| format!("field '{name}': from 100 to 4000"))
    };
    let pace = match input.k_factor {
        Some(10) => Pace::Slow,
        None | Some(20) => Pace::Usual,
        Some(40) => Pace::Fast,
        Some(_) => return Err("field 'k_factor': it is 10, 20 or 40".to_owned()),
    };
    let worth = Worth::of(
        rating("own", input.own)?,
        rating("other", input.other)?,
        pace,
    );
    Ok(json!({
        "expected_score": worth.expected,
        "win": worth.win,
        "draw": worth.draw,
        "loss": worth.loss,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};

    #[test]
    fn a_win_between_equals_is_half_the_factor() {
        let found = call("app.rating.change", json!({ "own": 1500, "other": 1500 }));
        assert_eq!(
            (&found["win"], &found["loss"]),
            (&json!(10.0), &json!(-10.0))
        );
        let odd = json!({ "own": 1500, "other": 1500, "k_factor": 15 });
        assert!(refused("app.rating.change", odd).contains("k_factor"));
    }
}
