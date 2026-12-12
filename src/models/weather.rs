use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WeatherReading {
    Disabled,
    Unavailable,
    Available(WeatherObservation),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherObservation {
    pub city: String,
    pub temperature: f64,
    pub code: u16,
    pub observed_at: String,
    pub effect: WeatherEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WeatherEffect {
    None,
    Rain,
    Snow,
}

impl WeatherObservation {
    pub fn description(&self) -> &'static str {
        match self.code {
            0 => "맑음",
            1..=3 => "구름",
            45 | 48 => "안개",
            51..=57 => "이슬비",
            61..=67 | 80..=82 => "비",
            71..=77 | 85 | 86 => "눈",
            95 | 96 | 99 => "뇌우",
            _ => "날씨 정보",
        }
    }
}
