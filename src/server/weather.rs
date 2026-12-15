use crate::{
    extensions::WidgetValue,
    models::weather::{WeatherEffect, WeatherObservation, WeatherReading},
    server::extensions,
};
use dioxus::prelude::ServerFnError;
use serde::Deserialize;
use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const PACKAGE: &str = "io.github.nyabia.weather/today";
const MAX_RESPONSE: usize = 32 * 1024;
const CACHE_TIME: Duration = Duration::from_secs(600);
const FAILURE_TIME: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq)]
struct Configuration {
    city: String,
    latitude: f64,
    longitude: f64,
    effect: String,
}

impl Configuration {
    fn from_environment() -> Option<Self> {
        let city = std::env::var("NYATILAKE_WEATHER_CITY").ok()?;
        let city = city.trim();
        if city.is_empty() || city.len() > 100 || city.chars().any(char::is_control) {
            return None;
        }
        let latitude: f64 = std::env::var("NYATILAKE_WEATHER_LATITUDE")
            .ok()?
            .parse()
            .ok()?;
        let longitude: f64 = std::env::var("NYATILAKE_WEATHER_LONGITUDE")
            .ok()?
            .parse()
            .ok()?;
        if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
            return None;
        }
        let effect = std::env::var("NYATILAKE_WEATHER_EFFECT").unwrap_or_else(|_| "off".into());
        if !matches!(effect.as_str(), "off" | "auto" | "rain" | "snow") {
            return None;
        }
        Some(Self {
            city: city.to_owned(),
            latitude,
            longitude,
            effect,
        })
    }
}

struct Cache {
    config: Configuration,
    until: Instant,
    value: Option<WeatherObservation>,
}

static CACHE: LazyLock<Mutex<Option<Cache>>> = LazyLock::new(|| Mutex::new(None));

async fn enabled() -> Result<bool, ServerFnError> {
    Ok(extensions::deck_widgets(false).await?.iter().any(|widget| {
        widget.id == PACKAGE
            && widget
                .module
                .rows
                .iter()
                .any(|row| matches!(&row.value, WidgetValue::Weather {}))
    }))
}

pub(crate) async fn observation() -> Result<WeatherReading, ServerFnError> {
    let Some(config) = Configuration::from_environment() else {
        return Ok(WeatherReading::Disabled);
    };
    let mut cache = CACHE.lock().await;
    if !enabled().await? {
        return Ok(WeatherReading::Disabled);
    }
    if let Some(entry) = cache
        .as_ref()
        .filter(|entry| entry.config == config && entry.until > Instant::now())
    {
        return Ok(reading(entry.value.clone()));
    }
    let value = fetch(&config).await;
    let ttl = if value.is_some() {
        CACHE_TIME
    } else {
        FAILURE_TIME
    };
    *cache = Some(Cache {
        config,
        until: Instant::now() + ttl,
        value: value.clone(),
    });
    drop(cache);
    if enabled().await? {
        Ok(reading(value))
    } else {
        Ok(WeatherReading::Disabled)
    }
}

fn reading(value: Option<WeatherObservation>) -> WeatherReading {
    value.map_or(WeatherReading::Unavailable, WeatherReading::Available)
}

#[derive(Deserialize)]
struct ProviderResponse {
    current: Current,
}
#[derive(Deserialize)]
struct Current {
    temperature_2m: f64,
    weather_code: u16,
    time: String,
}

async fn fetch(config: &Configuration) -> Option<WeatherObservation> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let mut response = client
        .get("https://api.open-meteo.com/v1/forecast")
        .query(&[
            ("latitude", config.latitude.to_string()),
            ("longitude", config.longitude.to_string()),
            ("current", "temperature_2m,weather_code".to_owned()),
            ("timezone", "auto".to_owned()),
        ])
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    if response
        .content_length()
        .is_some_and(|size| size > MAX_RESPONSE as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_RESPONSE {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    let current: Current = serde_json::from_slice::<ProviderResponse>(&bytes)
        .ok()?
        .current;
    if !current.temperature_2m.is_finite() || current.time.len() > 40 {
        return None;
    }
    let effect = selected_effect(&config.effect, current.weather_code);
    Some(WeatherObservation {
        city: config.city.clone(),
        temperature: current.temperature_2m,
        code: current.weather_code,
        observed_at: current.time,
        effect,
    })
}

fn selected_effect(selection: &str, code: u16) -> WeatherEffect {
    let precipitation = match code {
        51 | 53 | 55 | 56 | 57 | 61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 | 95 | 96 | 99 => {
            WeatherEffect::Rain
        }
        71 | 73 | 75 | 77 | 85 | 86 => WeatherEffect::Snow,
        _ => WeatherEffect::None,
    };
    match (selection, precipitation) {
        ("auto", effect) => effect,
        ("rain", WeatherEffect::Rain) => WeatherEffect::Rain,
        ("snow", WeatherEffect::Snow) => WeatherEffect::Snow,
        _ => WeatherEffect::None,
    }
}

#[cfg(test)]
mod tests {
    use super::{selected_effect, WeatherEffect};

    #[test]
    fn effect_follows_observation_and_selection() {
        assert_eq!(selected_effect("auto", 0), WeatherEffect::None);
        assert_eq!(selected_effect("auto", 61), WeatherEffect::Rain);
        assert_eq!(selected_effect("auto", 73), WeatherEffect::Snow);
        assert_eq!(selected_effect("rain", 73), WeatherEffect::None);
        assert_eq!(selected_effect("snow", 61), WeatherEffect::None);
        assert_eq!(selected_effect("off", 73), WeatherEffect::None);
        assert_eq!(selected_effect("auto", 60), WeatherEffect::None);
    }
}
