use crate::extensions::WebDescriptor;
#[cfg(feature = "server")]
use crate::server::auth::request::Public;
use dioxus::prelude::*;

#[get("/api/extensions/presentation", _: Public)]
pub(crate) async fn active_display() -> Result<Vec<WebDescriptor>, ServerFnError> {
    use crate::server::{db, extensions};
    let mut conn = db::connection().await?;
    extensions::active_web_descriptors(&mut conn).await
}
