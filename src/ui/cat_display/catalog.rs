use crate::extensions::WebDescriptor;
use dioxus::prelude::*;

#[get("/api/extensions/presentation")]
pub(crate) async fn active_display() -> Result<Vec<WebDescriptor>, ServerFnError> {
    use crate::server::{db, extensions};
    let mut conn = db::connection().await?;
    extensions::active_web_descriptors(&mut conn).await
}
