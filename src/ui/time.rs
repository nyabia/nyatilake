use crate::models::site::{SiteInfo, DEFAULT_DISPLAY_TIMEZONE};
use chrono::DateTime;
use dioxus::prelude::*;

/// The admin-configured zone is the deterministic SSR fallback. After
/// hydration the browser's IANA zone wins when it is a known IANA name.
pub fn use_display_timezone() -> String {
    let interactive = (use_context::<super::AppState>().interactive)();
    let configured = try_use_context::<Signal<Option<Result<SiteInfo, ServerFnError>>>>()
        .and_then(|site| {
            let site = site.read();
            site.as_ref()
                .and_then(|result| result.as_ref().ok())
                .map(|site| site.display_timezone.clone())
        })
        .unwrap_or_else(|| DEFAULT_DISPLAY_TIMEZONE.to_owned());
    if interactive {
        browser_timezone().unwrap_or(configured)
    } else {
        configured
    }
}

/// Formats an RFC 3339 UTC instant in an IANA zone. The `<time datetime>`
/// attribute keeps the original instant untouched.
pub fn format_note_time(value: &str, timezone: &str) -> String {
    format_in_timezone(value, timezone).unwrap_or_else(|| super::shared::readable_time(value))
}

pub(super) fn local_instant(value: &str, timezone: &str) -> Option<DateTime<chrono_tz::Tz>> {
    let instant = DateTime::parse_from_rfc3339(value).ok()?;
    Some(instant.with_timezone(&timezone.parse::<chrono_tz::Tz>().ok()?))
}

pub(super) fn hover_time(local: &DateTime<chrono_tz::Tz>) -> String {
    format!(
        "{} ({})",
        local.format("%Y-%m-%d %H:%M:%S %:z"),
        local.timezone().name()
    )
}

pub fn format_in_timezone(value: &str, timezone: &str) -> Option<String> {
    let local = local_instant(value, timezone)?;
    Some(format!(
        "{} ({})",
        local.format("%Y-%m-%d %H:%M"),
        local.timezone().name()
    ))
}

/// A detail-page timestamp that keeps the machine-readable RFC 3339 instant in
/// `datetime` while showing the configured or browser-local IANA time.
#[component]
pub fn DetailTime(value: String, #[props(default)] class: String) -> Element {
    let timezone = use_display_timezone();
    let (shown, full) = match local_instant(&value, &timezone) {
        Some(local) => (
            local.format("%Y-%m-%d %H:%M").to_string(),
            hover_time(&local),
        ),
        None => (value.clone(), value.clone()),
    };
    rsx! {
        time { datetime: value, title: full, class, "{shown}" }
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub fn browser_timezone() -> Option<String> {
    static TIMEZONE: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| {
        let formatter = web_sys::js_sys::Intl::DateTimeFormat::new(
            &web_sys::js_sys::Array::new(),
            &web_sys::js_sys::Object::new(),
        );
        let resolved = formatter.resolved_options();
        let timezone = web_sys::js_sys::Reflect::get(
            &resolved,
            &web_sys::wasm_bindgen::JsValue::from_str("timeZone"),
        )
        .ok()?
        .as_string()?;
        timezone.parse::<chrono_tz::Tz>().ok().map(|_| timezone)
    });
    TIMEZONE.clone()
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
pub fn browser_timezone() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::format_note_time;

    #[test]
    fn formats_instants_in_configured_iana_zones_without_changing_the_instant() {
        assert_eq!(
            format_note_time("2026-11-26T05:55:00Z", "Asia/Seoul"),
            "2026-11-26 14:55 (Asia/Seoul)"
        );
        assert_eq!(
            format_note_time("2026-11-26T05:55:00Z", "UTC"),
            "2026-11-26 05:55 (UTC)"
        );
    }

    #[test]
    fn hover_distinguishes_the_two_local_times_during_the_fall_back() {
        let hover =
            |utc| super::hover_time(&super::local_instant(utc, "America/New_York").unwrap());
        assert_eq!(
            hover("2026-11-01T05:30:15Z"),
            "2026-11-01 01:30:15 -04:00 (America/New_York)"
        );
        assert_eq!(
            hover("2026-11-01T06:30:15Z"),
            "2026-11-01 01:30:15 -05:00 (America/New_York)"
        );
    }

    #[test]
    fn invalid_instants_keep_the_machine_readable_fallback() {
        assert_eq!(format_note_time("not-a-date", "Asia/Seoul"), "not-a-date");
    }
}
