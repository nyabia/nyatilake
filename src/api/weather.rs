#[cfg(feature = "server")]
use crate::server::auth::request::Member;
use dioxus::prelude::*;

#[get("/api/weather", _: Member)]
pub async fn observation() -> Result<crate::models::weather::WeatherReading, ServerFnError> {
    crate::server::weather::observation().await
}
