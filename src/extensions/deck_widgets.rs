use serde::{Deserialize, Serialize};

#[cfg(feature = "server")]
pub(crate) const SERVER_STATUS_PACK: &str = "io.github.nyabia.server-status";

#[cfg(feature = "server")]
pub(crate) fn is_server_status_widget(key: &str) -> bool {
    key.split_once('/')
        .is_some_and(|(package, _)| package == SERVER_STATUS_PACK)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeckWidget {
    pub id: String,
    pub label: String,
    pub(crate) digest: String,
    pub(crate) module: WidgetModule,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WidgetModule {
    pub(crate) protocol: WidgetProtocol,
    pub(crate) refresh: WidgetRefresh,
    pub(crate) rows: Vec<WidgetRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum WidgetProtocol {
    #[serde(rename = "deck-widget/v1")]
    V1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WidgetRefresh {
    Static,
    Second,
    Minute,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WidgetRow {
    pub(crate) style: WidgetStyle,
    pub(crate) value: WidgetValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WidgetStyle {
    Primary,
    Secondary,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum WidgetValue {
    Text {
        text: String,
    },
    LocalTime {
        format: String,
    },
    MonthGrid {},
    Weather {},
    ServerStatus {},
    Shortcut {
        label: String,
        destination: WidgetDestination,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WidgetDestination {
    Search,
    Bookmarks,
    Notifications,
}

impl WidgetModule {
    pub(crate) fn period_ms(&self) -> Option<u32> {
        match self.refresh {
            WidgetRefresh::Static => None,
            WidgetRefresh::Second => Some(1_000),
            WidgetRefresh::Minute => Some(60_000),
        }
    }
}

#[cfg(feature = "server")]
impl WidgetModule {
    pub(crate) const MAX_BYTES: usize = 4 * 1024;

    pub(crate) fn parse(bytes: &[u8]) -> anyhow::Result<Self> {
        use anyhow::{ensure, Context};
        use chrono::{format::StrftimeItems, DateTime};
        use std::fmt::Write;

        ensure!(
            bytes.len() <= Self::MAX_BYTES,
            "widget module exceeds 4 KiB"
        );
        let module: Self = serde_json::from_slice(bytes).context("invalid widget module")?;
        ensure!(
            (1..=8).contains(&module.rows.len()),
            "expected 1 to 8 widget rows"
        );
        let mut uses_local_date = false;
        for row in &module.rows {
            match &row.value {
                WidgetValue::Text { text } => ensure!(widget_text(text), "invalid widget text"),
                WidgetValue::MonthGrid {} => uses_local_date = true,
                WidgetValue::Weather {} | WidgetValue::ServerStatus {} => {}
                WidgetValue::Shortcut { label, .. } => {
                    ensure!(widget_text(label), "invalid shortcut label")
                }
                WidgetValue::LocalTime { format } => {
                    ensure!(
                        format.len() <= 100 && widget_text(format),
                        "invalid local time format"
                    );
                    let items = StrftimeItems::new(format)
                        .parse()
                        .context("invalid local time format")?;
                    let formatted = DateTime::UNIX_EPOCH.format_with_items(items.iter());
                    let mut sample = String::new();
                    write!(sample, "{formatted}").context("invalid local time format")?;
                    ensure!(
                        widget_text(&sample),
                        "local time format must produce visible text"
                    );
                    uses_local_date = true;
                }
            }
        }
        ensure!(uses_local_date == module.period_ms().is_some(),
            "local-time and month-grid rows require second/minute refresh; other widgets require static");
        Ok(module)
    }
}

#[cfg(feature = "server")]
fn widget_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 300 && !text.chars().any(char::is_control)
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::WidgetModule;
    use serde_json::{json, Value};

    #[test]
    fn widget_modules_reject_non_declarative_fields_and_invalid_clock_formats() {
        let raw = include_bytes!("../../plugins/deck-clock/clock.json");
        let bundled: Value = serde_json::from_slice(raw).unwrap();
        for (field, value) in [
            ("refresh", json!("static")),
            ("protocol", json!("deck-widget/v2")),
            ("script", json!("outside.js")),
            (
                "rows",
                json!([{ "style": "primary", "value": { "kind": "local-time", "format": "%Q" } }]),
            ),
            (
                "rows",
                json!([{ "style": "primary", "value": { "kind": "local-time", "format": "%H%n%M" } }]),
            ),
        ] {
            let mut invalid = bundled.clone();
            invalid[field] = value;
            assert!(
                WidgetModule::parse(invalid.to_string().as_bytes()).is_err(),
                "accepted {invalid}"
            );
        }
    }

    #[test]
    fn month_grid_requires_local_refresh_and_shortcuts_only_take_known_destinations() {
        let raw = include_bytes!("../../plugins/deck-clock/calendar.json");
        assert_eq!(WidgetModule::parse(raw).unwrap().period_ms(), Some(60_000));
        let mut calendar: Value = serde_json::from_slice(raw).unwrap();
        calendar["refresh"] = json!("static");
        assert!(WidgetModule::parse(calendar.to_string().as_bytes()).is_err());
        calendar["refresh"] = json!("minute");
        calendar["rows"][0]["value"]["offset"] = json!(1);
        assert!(WidgetModule::parse(calendar.to_string().as_bytes()).is_err());

        let raw = include_bytes!("../../plugins/deck-clock/shortcuts.json");
        assert_eq!(WidgetModule::parse(raw).unwrap().period_ms(), None);
        let shortcuts: Value = serde_json::from_slice(raw).unwrap();
        for (field, value) in [
            ("destination", json!("https://example.org")),
            ("destination", json!("/admin")),
            ("destination", json!("admin")),
            ("url", json!("/search")),
            ("label", json!("")),
        ] {
            let mut invalid = shortcuts.clone();
            invalid["rows"][0]["value"][field] = value;
            assert!(
                WidgetModule::parse(invalid.to_string().as_bytes()).is_err(),
                "accepted {invalid}"
            );
        }
    }
}
