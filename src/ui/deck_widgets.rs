use crate::extensions::{DeckWidget, WidgetModule, WidgetStyle, WidgetValue};
use chrono::{DateTime, FixedOffset};
use dioxus::prelude::*;
use std::rc::Rc;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
#[path = "deck_widgets/browser.rs"]
mod browser;

#[component]
pub(super) fn WidgetView(widget: DeckWidget) -> Element {
    let key = format!("{}@{}", widget.id, widget.digest);
    rsx! { ModuleView { key: "{key}", module: Rc::new(widget.module) } }
}

#[component]
fn ModuleView(module: Rc<WidgetModule>) -> Element {
    use_surface(module, prepare_clock)
}

pub(super) fn use_surface<F>(
    module: Rc<WidgetModule>,
    prepare: impl Fn(&WidgetModule) -> Option<(u32, F)> + 'static,
) -> Element
where
    F: Fn(DateTime<FixedOffset>) -> Vec<String> + 'static,
{
    let values = use_signal(Vec::<String>::new);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut clock = use_signal(|| None::<browser::Clock>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_drop(move || clock.set(None));

    let rendered = values.read();
    let mut sampled = rendered.iter();
    let body = rsx! {
        for row in &module.rows {
            {
                let class = match row.style {
                    WidgetStyle::Primary => "deck-widget-primary",
                    WidgetStyle::Secondary => "deck-widget-secondary",
                };
                let text = match &row.value {
                    WidgetValue::Text { text } => text,
                    WidgetValue::LocalTime { .. } => sampled.next().map_or("", String::as_str),
                };
                rsx! { span { class, "{text}" } }
            }
        }
    };
    rsx! {
        div {
            class: "deck-widget",
            onmounted: move |_event: MountedEvent| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if let Some(target) = _event.data().downcast::<web_sys::Element>() {
                    if let Some((period, sample)) = prepare(&module) {
                        // The mounted callback runs before any clock sample, including on hydration.
                        clock.set(browser::Clock::mount(target, period, sample, values));
                    }
                }
                #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
                let _ = &prepare;
            },
            {body}
        }
    }
}

pub(super) fn prepare_clock(module: &WidgetModule) -> Option<(u32, impl Fn(DateTime<FixedOffset>) -> Vec<String>)> {
    use chrono::format::StrftimeItems;

    let period = module.period_ms()?;
    let formats = module.rows.iter().filter_map(|row| match &row.value {
        WidgetValue::Text { .. } => None,
        WidgetValue::LocalTime { format } => Some(StrftimeItems::new(format).parse_to_owned()),
    }).collect::<Result<Vec<_>, _>>().ok()?;
    let sample = move |now: DateTime<FixedOffset>| {
        formats.iter().map(|format| now.format_with_items(format.iter()).to_string()).collect()
    };
    Some((period, sample))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_clock_rolls_the_browser_local_date_at_midnight() {
        let module = serde_json::from_slice(include_bytes!("../../plugins/deck-clock/clock.json")).unwrap();
        let (_, render) = prepare_clock(&module).unwrap();
        let before = DateTime::parse_from_rfc3339("2026-11-30T23:59:59+09:00").unwrap();
        let after = DateTime::parse_from_rfc3339("2026-12-01T00:00:00+09:00").unwrap();

        assert_eq!(render(before), ["2026-11-30", "23:59:59"]);
        assert_eq!(render(after), ["2026-12-01", "00:00:00"]);
    }
}
