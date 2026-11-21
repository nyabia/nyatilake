use crate::models::Attachment;
use dioxus::fullstack::FileStream;
use dioxus::prelude::*;

#[post("/api/media/upload")]
pub async fn upload_media(file: FileStream) -> Result<Attachment, ServerFnError> {
    crate::server::media::upload(file).await
}

#[post("/api/admin/emojis/{name}?category")]
pub async fn register_emoji(
    name: String,
    category: Option<String>,
    file: FileStream,
) -> Result<(), ServerFnError> {
    crate::server::emojis::upload(name, category, file).await
}
