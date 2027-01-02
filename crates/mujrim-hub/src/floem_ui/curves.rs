//! Line charts of training runs, with a scale and the values under the pointer.

use std::rc::Rc;

use floem::event::listener;
use floem::kurbo::{BezPath, Circle, Line, Stroke};
use floem::prelude::*;

use crate::app_core::palette::{GuiPalette, Tone};

use super::develop::Curve;
use super::state::AppState;
use super::{theme, widgets};

/// One curve: where along the run and how high.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub points: Vec<(f64, f64)>,
}

/// What a chart draws. The first curve is the one that matters most.
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub series: Vec<Series>,
    /// Where the horizontal scale ends.
    pub end: f64,
    /// What the horizontal scale counts. Without it the scale goes from old to new.
    pub unit: Option<&'static str>,
    pub curve: Curve,
    /// Equal steps up the chart are equal factors, which shows small gains late in a run.
    pub log: bool,
}

/// The values at the bottom and the top of a chart, and what lies between them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scale {
    low: f64,
    high: f64,
    log: bool,
}

impl Scale {
    /// Nothing at zero or below has a place on a log scale, so such values are left out of it.
    fn of(chart: &Chart) -> Option<Self> {
        if !chart.log {
            let (low, high) = bounds(&chart.series)?;
            return Some(Self {
                low,
                high,
                log: false,
            });
        }
        let values = || {
            let points = chart.series.iter().flat_map(|one| &one.points);
            points.map(|point| point.1).filter(|value| *value > 0.0)
        };
        let low = values().reduce(f64::min)?;
        let high = values().reduce(f64::max)?;
        let room = (high / low).powf(0.06).max(1.01);
        Some(Self {
            low: low / room,
            high: high * room,
            log: true,
        })
    }

    /// Where a value stands, from 0 at the bottom to 1 at the top.
    fn share(self, value: f64) -> f64 {
        if self.log {
            (value.max(self.low) / self.low).ln() / (self.high / self.low).ln()
        } else {
            (value - self.low) / (self.high - self.low)
        }
    }

    fn value(self, share: f64) -> f64 {
        if self.log {
            self.low * (self.high / self.low).powf(share)
        } else {
            self.low + (self.high - self.low) * share
        }
    }
}

/// The lowest and highest value with some room around them.
fn bounds(series: &[Series]) -> Option<(f64, f64)> {
    let values = || {
        series
            .iter()
            .flat_map(|one| &one.points)
            .map(|point| point.1)
    };
    let low = values().reduce(f64::min)?;
    let high = values().reduce(f64::max)?;
    let room = ((high - low) * 0.06).max(high.abs() * 0.01).max(1e-9);
    Some(((low - room).max(0.0), high + room))
}

impl Series {
    /// The point nearest to `x`.
    fn near(&self, x: f64) -> Option<(f64, f64)> {
        self.points
            .iter()
            .copied()
            .min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs()))
    }
}

impl Chart {
    /// The values at `x`, or the last ones.
    fn reading(&self, x: Option<f64>) -> Vec<String> {
        self.series
            .iter()
            .filter_map(|one| {
                let (at, value) = match x {
                    Some(x) => one.near(x)?,
                    None => *one.points.last()?,
                };
                let value = self.curve.text(value);
                Some(match self.unit {
                    Some(unit) => format!("{} · {unit} {at:.0}: {value}", one.name),
                    None => format!("{}: {value}", one.name),
                })
            })
            .collect()
    }

    /// What stands at both ends of the horizontal scale.
    fn ends(&self) -> [String; 2] {
        match self.unit {
            Some(unit) => ["0".to_owned(), format!("{unit} {:.0}", self.end)],
            None => ["Oldest".to_owned(), "Newest".to_owned()],
        }
    }
}

fn series_color(pal: &GuiPalette, index: usize) -> Color {
    let tone = if index == 0 {
        Tone::Running
    } else {
        Tone::Paused
    };
    theme::rgba(pal.tone(tone))
}

const SCALE_PX: f64 = 64.0;

pub fn line_chart(
    state: AppState,
    chart: impl Fn() -> Chart + 'static,
    height: f64,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let chart = Memo::new(move |_| Rc::new(chart()));
    let pointer: RwSignal<Option<f64>> = RwSignal::new(None);
    let width = RwSignal::new(1.0_f64);
    // Where along the run the pointer is.
    let at = move || {
        let x = pointer.get()?;
        Some((x / width.get().max(1.0)).clamp(0.0, 1.0) * chart.with(|chart| chart.end))
    };
    let legend = Stack::vertical()
        .children((
            legend_line(state, 0, chart, at),
            legend_line(state, 1, chart, at),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(2.0));
    let small =
        move |s: floem::style::Style| s.font_size(12.0).color(theme::rgba(pal().text_secondary));
    let scale = move |share: f64| {
        Label::new(move || {
            chart.with(|chart| {
                Scale::of(chart)
                    .map_or_else(String::new, |scale| chart.curve.text(scale.value(share)))
            })
        })
        .style(small)
    };
    let canvas = Canvas::new(move |cx, size| {
        if width.get_untracked() != size.width {
            width.set(size.width);
        }
        let pal = pal();
        let grid = theme::rgba(pal.border);
        for share in [0.0, 0.5, 1.0] {
            let y = (size.height - 1.0) * share + 0.5;
            cx.stroke(
                &Line::new((0.0, y), (size.width, y)),
                grid,
                &Stroke::new(1.0),
            );
        }
        let chart = chart.get();
        let Some(scale) = Scale::of(&chart) else {
            return;
        };
        let place = |(x, y): (f64, f64)| {
            (
                x / chart.end.max(1.0) * size.width,
                size.height * (1.0 - scale.share(y)),
            )
        };
        let at = at();
        for (index, one) in chart.series.iter().enumerate().rev() {
            let color = series_color(&pal, index);
            let mut points = one.points.iter().copied().map(place);
            let Some(first) = points.next() else {
                continue;
            };
            let mut path = BezPath::new();
            path.move_to(first);
            points.for_each(|point| path.line_to(point));
            cx.stroke(&path, color, &Stroke::new(2.0));
            let marked = match at {
                Some(at) => one.near(at),
                None => one.points.last().copied(),
            };
            if let Some(point) = marked {
                cx.fill(&Circle::new(place(point), 4.0), color, 0.0);
            }
        }
    })
    .on_event_cont(listener::PointerMove, move |_, event| {
        pointer.set(Some(event.current.logical_point().x));
    })
    .on_event_cont(listener::PointerLeave, move |_, _| pointer.set(None))
    .style(move |s| {
        // Painted again when the values, the pointer or the colours change.
        let _ = (chart.get(), pointer.get(), pal());
        s.flex_grow(1.0f32)
            .flex_basis(0.0)
            .min_width(0.0)
            .height_full()
    });
    Stack::vertical()
        .children((
            legend,
            Stack::horizontal()
                .children((
                    Stack::vertical()
                        .children((scale(1.0), scale(0.5), scale(0.0)))
                        .style(|s| s.width(SCALE_PX).height_full().justify_between()),
                    canvas,
                ))
                .style(move |s| s.width_full().min_width(0.0).height(height)),
            Stack::horizontal()
                .children((
                    Label::new(move || chart.with(|chart| chart.ends()[0].clone())).style(small),
                    Label::new(move || chart.with(|chart| chart.ends()[1].clone())).style(small),
                ))
                .style(|s| s.width_full().padding_left(SCALE_PX).justify_between()),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn legend_line(
    state: AppState,
    index: usize,
    chart: Memo<Rc<Chart>>,
    at: impl Fn() -> Option<f64> + Copy + 'static,
) -> impl IntoView {
    let line = move || chart.with(|chart| chart.reading(at()).into_iter().nth(index));
    Stack::horizontal()
        .children((
            Empty::new().style(move |s| {
                let pal = theme::palette(state.theme());
                s.size(12.0, 3.0)
                    .border_radius(2.0)
                    .flex_shrink(0.0f32)
                    .background(series_color(&pal, index))
            }),
            widgets::wrapping_label(
                move || line().unwrap_or_default(),
                move || theme::palette(state.theme()),
            )
            .style(|s| s.font_size(12.0)),
        ))
        .style(move |s| {
            s.column_gap(8.0)
                .items_center()
                .min_width(0.0)
                .apply_if(line().is_none(), |s| {
                    s.display(floem::taffy::style::Display::None)
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(name: &str, values: &[f64]) -> Series {
        let points = values.iter().enumerate();
        Series {
            name: name.to_owned(),
            points: points.map(|(x, y)| (x as f64 + 1.0, *y)).collect(),
        }
    }

    #[test]
    fn the_scale_holds_every_value() {
        let both = [series("a", &[0.5, 0.2]), series("b", &[0.9])];
        let (low, high) = bounds(&both).unwrap();
        assert!((0.0..0.2).contains(&low) && high > 0.9);
        assert_eq!(bounds(&[]), None);
        let (low, high) = bounds(&[series("flat", &[2.0, 2.0])]).unwrap();
        assert!(low < 2.0 && high > 2.0, "a level line still has a scale");
    }

    #[test]
    fn a_log_scale_gives_equal_factors_equal_room() {
        let chart = |log, values: &[f64]| Chart {
            series: vec![series("a", values)],
            end: 4.0,
            unit: Some("Superbatch"),
            curve: Curve::Loss,
            log,
        };
        let scale = Scale::of(&chart(true, &[1.0, 0.1, 0.01, 0.0])).expect("a scale");
        let steps = [1.0, 0.1, 0.01].map(|value| scale.share(value));
        assert!((steps[0] - steps[1] - (steps[1] - steps[2])).abs() < 1e-9);
        assert!(steps[2] > 0.0 && steps[0] < 1.0);
        assert_eq!(scale.share(0.0), 0.0, "zero is drawn at the bottom");
        assert!((scale.value(scale.share(0.1)) - 0.1).abs() < 1e-9);
        assert_eq!(Scale::of(&chart(true, &[0.0])), None);
        let even = Scale::of(&chart(false, &[1.0, 0.1, 0.01])).expect("a scale");
        assert!(even.share(1.0) - even.share(0.1) > 5.0 * (even.share(0.1) - even.share(0.01)));
    }

    #[test]
    fn a_reading_is_taken_at_the_pointer_or_at_the_end() {
        let chart = Chart {
            series: vec![series("a", &[0.5, 0.25, 0.125]), series("b", &[1.0])],
            end: 10.0,
            unit: Some("Superbatch"),
            curve: Curve::LearningRate,
            log: false,
        };
        assert_eq!(
            chart.reading(None),
            ["a · Superbatch 3: 0.125000", "b · Superbatch 1: 1.000000"]
        );
        assert_eq!(chart.reading(Some(1.9))[0], "a · Superbatch 2: 0.250000");
        assert_eq!(chart.ends(), ["0", "Superbatch 10"]);
        let over_time = Chart {
            unit: None,
            ..chart
        };
        assert_eq!(over_time.reading(None)[1], "b: 1.000000");
        assert_eq!(over_time.ends(), ["Oldest", "Newest"]);
    }
}
