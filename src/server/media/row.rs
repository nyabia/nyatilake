use crate::{
    models::note::Attachment,
    server::{db, schema::media},
};
use diesel::{Queryable, Selectable};
use dioxus::prelude::ServerFnError;

#[derive(Clone, Debug, Queryable, Selectable)]
#[diesel(table_name = media)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct MediaRow {
    pub id: String,
    pub owner_id: String,
    pub storage_key: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub sensitive: bool,
    pub alt: String,
    pub note_id: Option<String>,
    pub preview_storage_key: Option<String>,
    pub preview_size_bytes: Option<i64>,
    pub preview_width: Option<i32>,
    pub preview_height: Option<i32>,
    pub blurhash: Option<String>,
}

impl MediaRow {
    pub(super) fn preview(&self) -> Option<(&str, u64)> {
        self.preview_storage_key
            .as_deref()
            .zip(self.preview_size_bytes.filter(|&size| size > 0))
            .map(|(key, size)| (key, size as u64))
    }

    pub fn attachment(&self) -> Result<Attachment, ServerFnError> {
        let (url, download_url) =
            match super::direct_object_url(&self.storage_key).map_err(db::internal)? {
                Some(url) => (url.to_string(), url.into()),
                None => (
                    format!("/media/{}", self.id),
                    format!("/media/{}/download", self.id),
                ),
            };
        let preview_url = if let Some((key, _)) = self.preview() {
            Some(match super::direct_object_url(key).map_err(db::internal)? {
                Some(url) => url.into(),
                None => format!("/media/{}/preview", self.id),
            })
        } else {
            None
        };

        Ok(Attachment {
            id: self.id.clone(),
            url,
            download_url: Some(download_url),
            preview_url,
            mime_type: self.mime_type.clone(),
            width: self.width,
            height: self.height,
            sensitive: self.sensitive,
            size_bytes: Some(self.size_bytes),
            unavailable: false,
            alt: self.alt.clone(),
            blurhash: self.blurhash.clone(),
        })
    }
}
