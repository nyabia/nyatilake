use super::{
    shared::{NotificationNavIcon, NOTIFICATION_UNREAD_DESCRIPTION},
    AppState, Route,
};
use crate::extensions::{DeckWidget, WidgetDestination, WidgetModule, WidgetValue};
use chrono::{Datelike, NaiveDate};
use dioxus::prelude::*;
use std::rc::Rc;

mod status;
mod surface;
mod weather;
use surface::{prepare_clock, text_row, use_surface};
pub(super) use weather::use_widget_catalog;
pub(crate) use weather::{WeatherBackdrop, WeatherScope};

#[component]
pub(super) fn WidgetView(widget: DeckWidget) -> Element {
    let key = format!("{}@{}", widget.id, widget.digest);
    rsx! { ModuleView { key: "{key}", module: Rc::new(widget.module), digest: widget.digest } }
}

#[component]
fn ModuleView(module: Rc<WidgetModule>, digest: String) -> Element {
    use_surface(module, prepare_clock, |module, sample| {
        let mut times = sample.times.iter();
        let groups = module.rows.chunk_by(|left, right| {
            matches!(left.value, WidgetValue::Shortcut { .. })
                && matches!(right.value, WidgetValue::Shortcut { .. })
        });
        rsx! {
            for rows in groups {
                {
                    let row = &rows[0];
                    match &row.value {
                        WidgetValue::Text { text } => text_row(row.style, text),
                        WidgetValue::LocalTime { .. } => text_row(row.style, times.next().map_or("", String::as_str)),
                        WidgetValue::MonthGrid {} => rsx! {
                            if let Some(today) = sample.date {
                                MonthGrid { today }
                            }
                        },
                        WidgetValue::Weather {} => rsx! { weather::WeatherRow {} },
                        WidgetValue::ServerStatus {} => rsx! { status::ServerStatus { digest: digest.clone() } },
                        WidgetValue::Shortcut { .. } => rsx! {
                            div { class: "deck-widget-shortcuts",
                                for row in rows {
                                    if let WidgetValue::Shortcut { label, destination } = &row.value {
                                        Shortcut { label: label.clone(), destination: *destination }
                                    }
                                }
                            }
                        },
                    }
                }
            }
        }
    })
}

#[component]
fn Shortcut(label: String, destination: WidgetDestination) -> Element {
    let state = use_context::<AppState>();
    let unread = destination == WidgetDestination::Notifications && (state.unread_notifications)();
    rsx! {
        Link { to: shortcut_route(destination), class: "icon-button deck-widget-shortcut",
            aria_label: &label, title: &label,
            aria_describedby: unread.then_some(NOTIFICATION_UNREAD_DESCRIPTION),
            match destination {
                WidgetDestination::Search => rsx! { span { aria_hidden: "true", lucide_dioxus::Search {} } },
                WidgetDestination::Bookmarks => rsx! { span { aria_hidden: "true", lucide_dioxus::Bookmark {} } },
                WidgetDestination::Notifications => rsx! { NotificationNavIcon { unread, lucide_dioxus::Bell {} } },
            }
        }
    }
}

fn shortcut_route(destination: WidgetDestination) -> Route {
    match destination {
        WidgetDestination::Search => Route::SearchPage {
            query: Default::default(),
        },
        WidgetDestination::Bookmarks => Route::Bookmarks {},
        WidgetDestination::Notifications => Route::Notifications {},
    }
}

#[component]
fn MonthGrid(today: NaiveDate) -> Element {
    let (year, month, current) = (today.year(), today.month(), today.day());
    rsx! {
        table { class: "deck-widget-calendar",
            caption { "{year}년 {month}월" }
            thead {
                tr {
                    for label in ["일", "월", "화", "수", "목", "금", "토"] {
                        th { key: "{label}", scope: "col", "{label}" }
                    }
                }
            }
            tbody {
                for (week_index, week) in month_weeks(today).enumerate() {
                    tr { key: "{week_index}",
                        for (column, day) in week.into_iter().enumerate() {
                            td { key: "{column}",
                                if let Some(day) = day {
                                    if day == current {
                                        span { aria_current: "date", "{day}" }
                                    } else {
                                        "{day}"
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

fn month_weeks(date: NaiveDate) -> impl Iterator<Item = [Option<u32>; 7]> {
    let first_column = date.with_day(1).unwrap().weekday().num_days_from_sunday();
    let last_day = (28..=31)
        .rev()
        .find(|&day| date.with_day(day).is_some())
        .unwrap();
    (0..(first_column + last_day).div_ceil(7)).map(move |week| {
        std::array::from_fn(|column| {
            let cell = week * 7 + column as u32 + 1;
            ((first_column + 1)..=(first_column + last_day))
                .contains(&cell)
                .then(|| cell - first_column)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    #[test]
    fn packaged_clock_rolls_the_browser_local_date_at_midnight() {
        let module =
            serde_json::from_slice(include_bytes!("../../plugins/deck-clock/clock.json")).unwrap();
        let (_, render) = prepare_clock(&module).unwrap();
        let before = DateTime::parse_from_rfc3339("2026-11-30T23:59:59+09:00").unwrap();
        let after = DateTime::parse_from_rfc3339("2026-12-01T00:00:00+09:00").unwrap();

        assert_eq!(render(before).times, ["2026-11-30", "23:59:59"]);
        assert_eq!(render(after).times, ["2026-12-01", "00:00:00"]);
    }

    #[test]
    fn calendar_uses_the_local_day_and_places_leap_and_six_week_months() {
        let module =
            serde_json::from_slice(include_bytes!("../../plugins/deck-clock/calendar.json"))
                .unwrap();
        let (_, render) = prepare_clock(&module).unwrap();
        let local = DateTime::parse_from_rfc3339("2024-02-29T00:00:00+09:00").unwrap();
        let date = render(local).date.unwrap();
        assert_eq!(date.day(), 29);

        let weeks: Vec<_> = month_weeks(date).collect();
        assert_eq!(
            weeks[0],
            [None, None, None, None, Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            weeks[4],
            [Some(25), Some(26), Some(27), Some(28), Some(29), None, None]
        );
        let august = NaiveDate::from_ymd_opt(2026, 8, 30).unwrap();
        assert_eq!(
            month_weeks(august).nth(5),
            Some([Some(30), Some(31), None, None, None, None, None])
        );
    }
}
