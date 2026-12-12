use crate::{
    models::weather::{WeatherEffect, WeatherObservation},
    ui::{deck_order::Widgets, AppState},
};
use dioxus::prelude::*;
use std::rc::Rc;

const WEATHER_WIDGET: &str = "io.github.nyabia.weather/today";

#[derive(Clone, Copy)]
struct WeatherState(Signal<Option<WeatherObservation>>);

#[derive(Clone, Copy)]
struct WidgetCatalog {
    items: Signal<Widgets>,
    retry: Callback<()>,
}

pub(in crate::ui) fn use_widget_catalog() -> (Widgets, Callback<()>) {
    let catalog = use_context::<WidgetCatalog>();
    ((catalog.items)(), catalog.retry)
}

#[component]
pub(crate) fn WeatherScope(children: Element) -> Element {
    let state = use_context::<AppState>();
    let mut observation = use_signal(|| None::<WeatherObservation>);
    let mut catalog = use_signal(|| Widgets::Loading);
    let mut retry = use_signal(|| 0_u64);
    let retry_catalog = use_callback(move |_| retry += 1);
    use_context_provider(|| WeatherState(observation));
    use_context_provider(|| WidgetCatalog {
        items: catalog,
        retry: retry_catalog,
    });

    use_effect(move || {
        let revision = (state.extension_revision)();
        let attempt = retry();
        let viewer = (state.viewer_revision)();
        let interactive = (state.interactive)();
        let account = state
            .account
            .read()
            .as_ref()
            .map(|account| account.id.clone());
        catalog.set(Widgets::Loading);
        observation.set(None);
        if !interactive || account.is_none() {
            return;
        }
        spawn(async move {
            let result = crate::api::extensions::deck_widgets().await;
            if *state.extension_revision.peek() != revision
                || *retry.peek() != attempt
                || *state.viewer_revision.peek() != viewer
                || !*state.interactive.peek()
                || state.account.peek().as_ref().map(|account| &account.id) != account.as_ref()
            {
                return;
            }
            let widgets = match result {
                Ok(items) => Widgets::Ready {
                    items: Rc::new(items),
                },
                Err(_) => Widgets::Failed,
            };
            catalog.set(widgets);
        });
    });

    let active = match &*catalog.read() {
        Widgets::Ready { items } => items.iter().any(|widget| widget.id == WEATHER_WIDGET),
        _ => false,
    };
    rsx! {
        if active { WeatherPoller {} }
        {children}
    }
}

#[component]
fn WeatherPoller() -> Element {
    let WeatherState(_observation) = use_context::<WeatherState>();
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_future(move || async move {
        use crate::models::weather::WeatherReading;
        let mut observation = _observation;
        loop {
            match crate::api::weather::observation().await {
                Ok(WeatherReading::Available(weather)) => observation.set(Some(weather)),
                Ok(WeatherReading::Disabled) => {
                    observation.set(None);
                    break;
                }
                Ok(WeatherReading::Unavailable) | Err(_) => observation.set(None),
            }
            gloo_timers::future::TimeoutFuture::new(60_000).await;
        }
    });
    rsx! {}
}

#[component]
pub(super) fn WeatherRow() -> Element {
    let WeatherState(observation) = use_context::<WeatherState>();
    rsx! {
        if let Some(weather) = observation.read().as_ref() {
            div { class: "weather-widget",
                span { class: "deck-widget-secondary", "{weather.city} · 오늘의 날씨" }
                strong { class: "deck-widget-primary", "{weather.temperature:.1}°C · {weather.description()}" }
                span { class: "deck-widget-secondary", "관측 시각 {weather.observed_at}" }
                a { href: "https://open-meteo.com/", target: "_blank", rel: "noopener noreferrer", "날씨 자료: Open-Meteo" }
            }
        } else {
            span { class: "deck-widget-secondary", "날씨 정보를 사용할 수 없어요." }
        }
    }
}

#[component]
pub(crate) fn WeatherBackdrop() -> Element {
    let WeatherState(observation) = use_context::<WeatherState>();
    let effect = observation.read().as_ref().map(|weather| weather.effect);
    rsx! {
        match effect {
            Some(WeatherEffect::Rain) => rsx! { div { class: "weather-backdrop weather-rain", aria_hidden: "true" } },
            Some(WeatherEffect::Snow) => rsx! { div { class: "weather-backdrop weather-snow", aria_hidden: "true" } },
            _ => rsx! {},
        }
    }
}
