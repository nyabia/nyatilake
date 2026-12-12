use super::Message;
use crate::ui::{shared::Disclosure, time::use_display_timezone};
use chrono::{DateTime, TimeDelta, Utc};
use dioxus::prelude::*;
use std::fmt::Write;

const WIDTH: f64 = 1000.0;
const HEIGHT: f64 = 200.0;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Plot {
    Lines { gap_minutes: i64 },
    Hourly,
}

#[derive(Clone, PartialEq)]
pub(super) struct Point {
    pub at: DateTime<Utc>,
    pub values: [Option<i64>; 4],
}

#[component]
pub(super) fn Chart(
    title: Message,
    from: DateTime<Utc>,
    until: DateTime<Utc>,
    labels: &'static [Message],
    points: Vec<Point>,
    plot: Plot,
) -> Element {
    let timezone = use_display_timezone();
    let zone = timezone.parse::<chrono_tz::Tz>().unwrap_or(chrono_tz::UTC);
    let Some(max) = points
        .iter()
        .flat_map(|p| &p.values)
        .flatten()
        .copied()
        .max()
    else {
        return rsx! {
            figure { class: "monitor-chart",
                figcaption { {title.text()} }
                p { class: "monitor-empty", role: "status", {Message::MonitoringNoSamples.text()} }
            }
        };
    };
    let headings = labels.iter().map(|label| label.text()).collect::<Vec<_>>();
    let ceiling = axis_ceiling(max);
    let mid = from + (until - from) / 2;
    let format_axis = |at: DateTime<Utc>| {
        let pattern = match plot {
            Plot::Lines { .. } => "%H:%M",
            Plot::Hourly => "%m-%d %H:%M",
        };
        at.with_timezone(&zone).format(pattern).to_string()
    };
    let x = |at: DateTime<Utc>| {
        let ms = (until - from).num_milliseconds().max(1) as f64;
        (WIDTH * (at - from).num_milliseconds() as f64 / ms).clamp(0.0, WIDTH)
    };
    let y = |value: i64| HEIGHT * (1.0 - (value as f64 / ceiling as f64).clamp(0.0, 1.0));
    let lines = match plot {
        Plot::Lines { gap_minutes } => (0..labels.len())
            .map(|index| line_path(&points, index, TimeDelta::minutes(gap_minutes), x, y))
            .collect::<Vec<_>>(),
        Plot::Hourly => Vec::new(),
    };

    rsx! {
        figure { class: "monitor-chart",
            figcaption { {title.text()} }
            if max == 0 {
                p { class: "monitor-muted", {Message::MonitoringSamplesZero.text()} }
            }
            div { class: "monitor-chart-legend",
                for (index, label) in headings.iter().enumerate() {
                    span { key: "{index}", class: "monitor-series-{index}", "{label}" }
                }
            }
            div { class: "monitor-chart-scale", aria_hidden: "true",
                span { {match plot {
                    Plot::Lines { .. } => Message::MonitoringCount,
                    Plot::Hourly => Message::MonitoringHourlyCount,
                }.text()} }
                span { "{timezone}" }
            }
            div { class: "monitor-chart-grid", aria_hidden: "true",
                div { class: "monitor-chart-y", span { "{ceiling}" } span { "{ceiling / 2}" } span { "0" } }
                svg { class: "monitor-plot", view_box: "0 0 {WIDTH} {HEIGHT}", preserve_aspect_ratio: "none",
                    for mark in [0.0, HEIGHT / 2.0, HEIGHT] {
                        line { class: "monitor-gridline", x1: "0", x2: "{WIDTH}", y1: "{mark}", y2: "{mark}" }
                    }
                    for (index, d) in lines.iter().enumerate() {
                        path { key: "{index}", class: "monitor-line monitor-series-{index}", d: "{d}" }
                    }
                    for point in &points {
                        g { key: "{point.at}",
                            for (index, (value, name)) in point.values.iter().zip(&headings).enumerate() {
                                if let Some(value) = value {
                                    {
                                        let instant = point.at.with_timezone(&zone).format("%m-%d %H:%M:%S %:z");
                                        let label = format!("{instant} · {name}: {value}");
                                        let left = x(point.at);
                                        let top = y(*value);
                                        match plot {
                                            Plot::Lines { .. } => rsx! {
                                                circle { class: "monitor-mark monitor-series-{index}", cx: "{left}", cy: "{top}", r: "4",
                                                    title { "{label}" }
                                                }
                                            },
                                            Plot::Hourly => {
                                                let hour_width = x(point.at + TimeDelta::hours(1)) - left;
                                                let width = hour_width * 0.9 / labels.len() as f64;
                                                let left = left + hour_width * 0.05 + index as f64 * width;
                                                let height = (HEIGHT - top).max(1.5);
                                                rsx! {
                                                    rect { class: "monitor-mark monitor-series-{index}", x: "{left}", y: "{HEIGHT - height}", width: "{width}", height: "{height}",
                                                        title { "{label}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "monitor-chart-x",
                    span { {format_axis(from)} } span { {format_axis(mid)} } span { {format_axis(until)} }
                }
            }
            Disclosure { class: "monitor-chart-disclosure", label: Message::MonitoringChartValues.text(),
                div { class: "monitor-table-scroll", role: "region", aria_label: title.text(), tabindex: "0",
                    table { class: "monitor-table",
                        caption { {title.text()} " · {timezone}" }
                        thead { tr {
                            th { scope: "col", {Message::QueueDiagnosticsObserved.text()} }
                            for (index, label) in headings.iter().enumerate() {
                                th { key: "{index}", scope: "col", "{label}" }
                            }
                        } }
                        tbody {
                            for point in points.iter().rev() {
                                tr { key: "{point.at}",
                                    th { scope: "row",
                                        time { datetime: point.at.to_rfc3339(), {point.at.with_timezone(&zone).format("%m-%d %H:%M:%S %:z").to_string()} }
                                    }
                                    for value in point.values.iter().take(headings.len()) {
                                        td {
                                            if let Some(value) = value { "{value}" }
                                            else { span { aria_label: Message::PeerUnobserved.text(), "—" } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn axis_ceiling(max: i64) -> i64 {
    let max = max.max(2);
    let base = 10_i64.pow(max.ilog10().saturating_sub(1));
    let step = 2 * base;
    (max / step + i64::from(max % step != 0)).saturating_mul(step)
}

fn line_path(
    points: &[Point],
    index: usize,
    gap: TimeDelta,
    x: impl Fn(DateTime<Utc>) -> f64,
    y: impl Fn(i64) -> f64,
) -> String {
    let mut path = String::new();
    let mut previous = None;
    for point in points {
        if let Some(value) = point.values[index] {
            let connect = previous.is_some_and(|at| point.at - at <= gap);
            let command = if connect { 'L' } else { 'M' };
            let _ = write!(path, "{command}{:.2},{:.2}", x(point.at), y(value));
            previous = Some(point.at);
        } else {
            previous = None;
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_distinguishes_zero_from_missing_and_never_bridges_a_missed_tick() {
        let t = DateTime::from_timestamp(0, 0).unwrap();
        let point = |minute, value| Point {
            at: t + TimeDelta::minutes(minute),
            values: [value, None, None, None],
        };
        let rows = [
            point(0, Some(0)),
            point(2, Some(4)),
            point(4, None),
            point(6, Some(0)),
            point(10, Some(8)),
        ];
        let path = line_path(
            &rows,
            0,
            TimeDelta::minutes(3),
            |at| at.timestamp() as f64 / 60.0,
            |value| value as f64,
        );
        assert_eq!(path, "M0.00,0.00L2.00,4.00M6.00,0.00M10.00,8.00");
    }
}
