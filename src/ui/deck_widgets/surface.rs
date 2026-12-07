use crate::extensions::{WidgetModule, WidgetStyle, WidgetValue};
use chrono::{format::StrftimeItems, DateTime, FixedOffset, NaiveDate};
use dioxus::prelude::*;
use std::rc::Rc;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
#[path = "browser.rs"]
mod browser;

#[derive(Debug, Default, PartialEq)]
pub(super) struct WidgetSample {
    pub(super) times: Vec<String>,
    pub(super) date: Option<NaiveDate>,
}

pub(super) fn use_surface<F>(
    module: Rc<WidgetModule>,
    prepare: impl Fn(&WidgetModule) -> Option<(u32, F)> + 'static,
    render: impl FnOnce(&WidgetModule, &WidgetSample) -> Element,
) -> Element
where
    F: Fn(DateTime<FixedOffset>) -> WidgetSample + 'static,
{
    let values = use_signal(WidgetSample::default);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut clock = use_signal(|| None::<browser::Clock>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_drop(move || clock.set(None));

    let body = render(&module, &values.read());
    rsx! {
        div {
            class: "deck-widget",
            onmounted: move |_event: MountedEvent| {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if let Some(target) = _event.data().downcast::<web_sys::Element>() {
                    if let Some((period, sample)) = prepare(&module) {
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

pub(super) fn text_row(style: WidgetStyle, text: &str) -> Element {
    let class = match style {
        WidgetStyle::Primary => "deck-widget-primary",
        WidgetStyle::Secondary => "deck-widget-secondary",
    };
    rsx! { span { class, "{text}" } }
}

pub(super) fn prepare_clock(
    module: &WidgetModule,
) -> Option<(u32, impl Fn(DateTime<FixedOffset>) -> WidgetSample)> {
    let period = module.period_ms()?;
    let mut formats = Vec::new();
    let mut needs_date = false;
    for row in &module.rows {
        match &row.value {
            WidgetValue::LocalTime { format } => {
                formats.push(StrftimeItems::new(format).parse_to_owned().ok()?)
            }
            WidgetValue::MonthGrid {} => needs_date = true,
            _ => {}
        }
    }

    Some((period, move |now: DateTime<FixedOffset>| WidgetSample {
        times: formats
            .iter()
            .map(|format| now.format_with_items(format.iter()).to_string())
            .collect(),
        date: needs_date.then(|| now.date_naive()),
    }))
}
