//! Engine scores as text.

use mujrim_study::outcome::{Forecast, Mate};

/// The score of a mated king. A mate in `n` moves scores `n` less.
pub const MATE: i32 = 29_000;

/// What an engine expects, for the explanations. `score` is for White.
pub fn forecast(line: &[String], score: i32) -> Forecast<'_> {
    let winner = if score > 0 {
        types::Color::White
    } else {
        types::Color::Black
    };
    let mate = is_mate(score).then(|| Mate {
        winner,
        moves: MATE.abs_diff(score.abs()),
    });
    Forecast {
        line,
        score: Some(score),
        mate,
    }
}

pub const fn is_mate(cp: i32) -> bool {
    MATE - cp.abs() <= 1_000
}

/// "+0.32", or "M3" for a mate in three. A minus sign stands for Black.
pub fn score_text(cp: i32) -> String {
    mate_text(cp).unwrap_or_else(|| format!("{:+.2}", f64::from(cp) / 100.0))
}

/// The same in four letters at most, for places as narrow as the eval bar.
pub fn short_score_text(cp: i32) -> String {
    mate_text(cp).unwrap_or_else(|| {
        // Less than half a tenth is level: no "-0.0".
        if cp.abs() < 5 {
            "+0.0".to_owned()
        } else if cp.abs() >= 950 {
            format!("{:+.0}", f64::from(cp) / 100.0)
        } else {
            format!("{:+.1}", f64::from(cp) / 100.0)
        }
    })
}

fn mate_text(cp: i32) -> Option<String> {
    let sign = if cp < 0 { "-" } else { "" };
    match MATE - cp.abs() {
        0 => Some("#".to_owned()),
        moves @ 1..=1_000 => Some(format!("{sign}M{moves}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_show_pawns_and_mates() {
        assert_eq!(score_text(32), "+0.32");
        assert_eq!(score_text(-150), "-1.50");
        assert_eq!(score_text(MATE - 3), "M3");
        assert_eq!(score_text(1 - MATE), "-M1");
        assert_eq!(score_text(-MATE), "#");
    }

    #[test]
    fn short_scores_have_no_negative_zero() {
        assert_eq!(short_score_text(0), "+0.0");
        assert_eq!(short_score_text(-4), "+0.0");
        assert_eq!(short_score_text(-5), "-0.1");
        assert_eq!(short_score_text(150), "+1.5");
        assert_eq!(short_score_text(-940), "-9.4");
        assert_eq!(short_score_text(1_702), "+17");
        assert_eq!(short_score_text(MATE - 3), "M3");
    }
}
