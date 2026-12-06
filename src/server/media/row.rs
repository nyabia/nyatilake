use crate::server::schema::media;
use diesel::{Queryable, Selectable};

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
    pub fn attachment(&self) -> crate::models::note::Attachment {
        crate::models::note::Attachment {
            id: self.id.clone(),
            url: format!("/media/{}", self.id),
            download_url: Some(format!("/media/{}/download", self.id)),
            preview_url: self
                .preview_storage_key
                .as_ref()
                .map(|_| format!("/media/{}/preview", self.id)),
            mime_type: self.mime_type.clone(),
            width: self.width,
            height: self.height,
            sensitive: self.sensitive,
            size_bytes: Some(self.size_bytes),
            unavailable: false,
            alt: self.alt.clone(),
            blurhash: self.blurhash.clone(),
        }
    }
}
