//! The badges of verdicts: seals of wax with a raised sign.

use std::f64::consts::TAU;
use std::fmt::Write;
use std::sync::LazyLock;

use crate::annotation::MoveAnnotation;

type Rgb = (u8, u8, u8);

/// The seal of a verdict as an SVG picture.
pub fn seal(verdict: MoveAnnotation) -> &'static str {
    static SEALS: LazyLock<Vec<(MoveAnnotation, String)>> = LazyLock::new(|| {
        MoveAnnotation::ALL
            .iter()
            .enumerate()
            .map(|(number, verdict)| (*verdict, pressed(number, verdict.rgb(), sign(*verdict))))
            .collect()
    });
    SEALS
        .iter()
        .find(|(own, _)| *own == verdict)
        .map_or("", |(_, svg)| svg)
}

/// The seal of the side that has won.
pub fn victory() -> &'static str {
    static SEAL: LazyLock<String> = LazyLock::new(|| pressed(20, (214, 146, 32), LAUREL));
    &SEAL
}

/// The colour of a move that is not the answer.
pub const REFUSED: Rgb = (205, 58, 52);

/// The seal of a move that is not the answer.
pub fn refused() -> &'static str {
    static SEAL: LazyLock<String> = LazyLock::new(|| {
        let cross = r#"<path fill="none" stroke-width="6" d="M22.5 22.5l19 19M41.5 22.5l-19 19"/>"#;
        pressed(21, REFUSED, cross)
    });
    &SEAL
}

const LAUREL: &str = r#"<path d="M25 19.5h14v7.2c0 4.6-2.8 7.9-7 7.9s-7-3.3-7-7.9z"/><path fill="none" stroke-width="2.6" d="M25 22h-4.6c0 4.4 1.8 7.2 5.6 7.8M39 22h4.6c0 4.4-1.8 7.2-5.6 7.8"/><path d="M30.4 34h3.2v5h-3.2zM25.8 40h12.4v3.6H25.8z"/>"#;

/// A question mark in the left half of a sign.
macro_rules! asking {
    () => {
        r#"<path fill="none" stroke-width="4" d="M19.7 25.3a5.1 5.1 0 1 1 7.7 4.5c-2 1.2-2.6 2.1-2.6 4"/><circle cx="24.8" cy="42.1" r="2.8"/>"#
    };
}

/// An exclamation mark in the right half.
macro_rules! calling {
    () => {
        r#"<path d="M36.5 19h5.4l-.9 15.3h-3.6z"/><circle cx="39.2" cy="42.1" r="2.8"/>"#
    };
}

/// The raised sign in the middle, in a square of 64.
fn sign(verdict: MoveAnnotation) -> &'static str {
    match verdict {
        MoveAnnotation::Omega => {
            r#"<path d="M17.6 19.4h5.2l-.9 14.4h-3.4zM29.4 19.4h5.2l-.9 14.4h-3.4zM41.2 19.4h5.2l-.9 14.4h-3.4z"/><circle cx="20.2" cy="41.8" r="2.7"/><circle cx="32" cy="41.8" r="2.7"/><circle cx="43.8" cy="41.8" r="2.7"/>"#
        }
        MoveAnnotation::Sigma => {
            r#"<path d="M22.3 19h5.8l-1 15.4h-3.8zM35.9 19h5.8l-1 15.4h-3.8z"/><circle cx="25.2" cy="42.2" r="3"/><circle cx="38.8" cy="42.2" r="3"/>"#
        }
        MoveAnnotation::Alpha => {
            r#"<path d="M28.6 17.6h6.8l-1.2 17h-4.4z"/><circle cx="32" cy="42.9" r="3.3"/>"#
        }
        MoveAnnotation::Best => {
            r#"<path d="M19.6 24.8l6.6 4.9L32 20l5.8 9.7 6.6-4.9-2.6 12.9H22.2zM22.6 41h18.8v3H22.6z"/>"#
        }
        MoveAnnotation::Excellent => {
            r#"<path fill="none" stroke-width="4.6" d="M21.8 31.4 32 21.6l10.2 9.8M24.4 42.2 32 34.8l7.6 7.4"/>"#
        }
        MoveAnnotation::Good => {
            r#"<path fill="none" stroke-width="5.4" d="M21.6 37 32 26.8 42.4 37"/>"#
        }
        // Neither up nor down.
        MoveAnnotation::Ok => {
            r#"<path fill="none" stroke-width="5.4" d="M20.4 34.6c3.6-6.4 7.6-6.4 11.6-2.6s8 3.8 11.6-2.6"/>"#
        }
        MoveAnnotation::Forced => r#"<path d="M19.4 28.8h12v-7L43.8 32 31.4 42.2v-7h-12z"/>"#,
        MoveAnnotation::Book => {
            r#"<path d="M30.9 24c-3-2.2-6.6-3-11.3-3v18.8c4.7 0 8.3.8 11.3 3zM33.1 24c3-2.2 6.6-3 11.3-3v18.8c-4.7 0-8.3.8-11.3 3z"/>"#
        }
        MoveAnnotation::Novelty => {
            r#"<path d="M32 18c1.3 8.7 5.3 12.7 14 14-8.7 1.3-12.7 5.3-14 14-1.3-8.7-5.3-12.7-14-14 8.7-1.3 12.7-5.3 14-14z"/>"#
        }
        MoveAnnotation::Inaccuracy => concat!(asking!(), calling!()),
        // The same marks, each in the place of the other.
        MoveAnnotation::Tricky => concat!(
            r#"<g transform="translate(-14.4)">"#,
            calling!(),
            r#"</g><g transform="translate(14.4)">"#,
            asking!(),
            "</g>"
        ),
        MoveAnnotation::Mistake => {
            r#"<path fill="none" stroke-width="5" d="M25 25.5a7 7 0 1 1 10.6 6.1c-2.7 1.6-3.6 2.8-3.6 4.8"/><circle cx="32" cy="43.6" r="3.3"/>"#
        }
        MoveAnnotation::Blunder => concat!(
            r#"<g transform="translate(-.5)">"#,
            asking!(),
            r#"</g><g transform="translate(14.9)">"#,
            asking!(),
            "</g>"
        ),
    }
}

fn mixed((r, g, b): Rgb, (to_r, to_g, to_b): Rgb, part: f64) -> String {
    let between = |from: u8, to: u8| {
        (f64::from(from) + (f64::from(to) - f64::from(from)) * part).round() as u8
    };
    format!(
        "rgb({},{},{})",
        between(r, to_r),
        between(g, to_g),
        between(b, to_b)
    )
}

/// The edge of wax that has run out under the stamp: eight lobes, none quite like another.
fn edge(number: usize) -> String {
    const LOBES: usize = 8;
    let uneven = |index: usize| ((number * 5 + index * 7) as f64 * 1.7).sin();
    let anchors: Vec<(f64, f64)> = (0..LOBES * 2)
        .map(|index| {
            let radius = if index % 2 == 0 { 30.3 } else { 27.3 };
            let turn = (index as f64 + 0.16 * uneven(index + 3)) * TAU / (LOBES * 2) as f64;
            (radius + 0.5 * uneven(index), turn)
        })
        .collect();
    let point = |(radius, turn): (f64, f64), along: f64| {
        let (sin, cos) = turn.sin_cos();
        (
            32.0 + radius * cos - along * sin,
            32.0 + radius * sin + along * cos,
        )
    };
    let (x, y) = point(anchors[0], 0.0);
    let mut path = format!("M{x:.1} {y:.1}");
    for (index, from) in anchors.iter().enumerate() {
        let to = anchors[(index + 1) % anchors.len()];
        let reach = from.0 * TAU / (LOBES * 2) as f64 * 0.36;
        let (a, b, end) = (point(*from, reach), point(to, -reach), point(to, 0.0));
        // Writing into a text cannot fail.
        let _ = write!(
            path,
            "C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1}",
            a.0, a.1, b.0, b.1, end.0, end.1
        );
    }
    path + "Z"
}

/// A seal of wax in one colour, lit from the upper left.
fn pressed(number: usize, wax: Rgb, sign: &str) -> String {
    const WHITE: Rgb = (255, 255, 255);
    let deep = (wax.0 / 5, wax.1 / 5, wax.2 / 5);
    let edge = edge(number);
    let (base, light, lighter) = (
        mixed(wax, WHITE, 0.0),
        mixed(wax, WHITE, 0.24),
        mixed(wax, WHITE, 0.46),
    );
    let (dark, darker) = (mixed(wax, deep, 0.28), mixed(wax, deep, 0.62));
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs>
<radialGradient id="rim" gradientUnits="userSpaceOnUse" cx="32" cy="32" r="31"><stop offset=".66" stop-color="{dark}"/><stop offset=".74" stop-color="{base}"/><stop offset=".84" stop-color="{light}"/><stop offset=".93" stop-color="{base}"/><stop offset="1" stop-color="{dark}"/></radialGradient>
<linearGradient id="sun" gradientUnits="userSpaceOnUse" x1="12" y1="8" x2="52" y2="58"><stop offset="0" stop-color="#fff" stop-opacity=".3"/><stop offset=".45" stop-color="#fff" stop-opacity="0"/><stop offset=".55" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".24"/></linearGradient>
<linearGradient id="bowl" gradientUnits="userSpaceOnUse" x1="17" y1="15" x2="47" y2="49"><stop offset="0" stop-color="{dark}"/><stop offset=".5" stop-color="{base}"/><stop offset="1" stop-color="{light}"/></linearGradient>
<linearGradient id="wall" gradientUnits="userSpaceOnUse" x1="17" y1="15" x2="47" y2="49"><stop offset="0" stop-color="{darker}"/><stop offset=".5" stop-color="{dark}"/><stop offset="1" stop-color="{lighter}"/></linearGradient>
</defs><path fill="url(#rim)" d="{edge}"/><path fill="url(#sun)" d="{edge}"/><circle cx="32" cy="32" r="21" fill="url(#bowl)" stroke="url(#wall)" stroke-width="1.7"/><circle cx="32" cy="32" r="18.9" fill="none" stroke="{darker}" stroke-opacity=".3" stroke-width=".7"/><g stroke-width="1" stroke-linejoin="round" stroke-linecap="round"><g transform="translate(.9 1.3)" color="{darker}" fill="currentColor" stroke="currentColor">{sign}</g><g color="#fbf5e6" fill="currentColor" stroke="currentColor">{sign}</g></g></svg>"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_verdict_has_a_seal_of_its_own() {
        let mut seen = Vec::new();
        for verdict in MoveAnnotation::ALL {
            let seal = seal(*verdict);
            assert!(seal.starts_with("<svg"), "{verdict:?}");
            assert!(!seen.contains(&seal), "{verdict:?}");
            seen.push(seal);
        }
        assert!(!seen.contains(&victory()));
    }

    #[test]
    fn badges_of_bad_moves_ask_instead_of_cheering() {
        // Each question mark ends in a dot, as each exclamation mark does.
        let marks = |verdict| {
            let sign = sign(verdict);
            (
                sign.matches(" 1 1 ").count(),
                sign.matches("<circle").count(),
            )
        };
        assert_eq!(marks(MoveAnnotation::Inaccuracy), (1, 2));
        assert_eq!(marks(MoveAnnotation::Tricky), (1, 2));
        assert_eq!(marks(MoveAnnotation::Mistake), (1, 1));
        assert_eq!(marks(MoveAnnotation::Blunder), (2, 2));
        assert_eq!(marks(MoveAnnotation::Omega), (0, 3));
        assert_eq!(marks(MoveAnnotation::Sigma), (0, 2));
        assert_eq!(marks(MoveAnnotation::Alpha), (0, 1));
    }

    #[test]
    fn the_wax_stays_in_its_picture_and_closes() {
        for number in 0..24 {
            let path = edge(number);
            assert!(path.starts_with('M') && path.ends_with('Z'));
            assert_eq!(path.matches('C').count(), 16);
            let numbers: Vec<f64> = path
                .split(|sign: char| !sign.is_ascii_digit() && sign != '.')
                .filter_map(|part| part.parse().ok())
                .collect();
            assert_eq!(numbers.len(), 2 + 16 * 6);
            assert!(numbers.iter().all(|at| (0.0..=64.0).contains(at)));
            assert_eq!(numbers[..2], numbers[numbers.len() - 2..]);
        }
    }

    #[test]
    fn the_website_shows_the_same_seals() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/site/seals");
        for (verdict, name) in [
            (MoveAnnotation::Omega, "omega"),
            (MoveAnnotation::Sigma, "sigma"),
            (MoveAnnotation::Alpha, "alpha"),
            (MoveAnnotation::Best, "best"),
            (MoveAnnotation::Forced, "forced"),
            (MoveAnnotation::Mistake, "mistake"),
            (MoveAnnotation::Blunder, "blunder"),
        ] {
            let shown = std::fs::read_to_string(folder.join(format!("{name}.svg"))).expect(name);
            assert_eq!(shown.replace('\r', ""), seal(verdict), "{name}");
        }
    }
}
