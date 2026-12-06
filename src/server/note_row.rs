use super::schema::notes;
use chrono::{DateTime, Utc};
use diesel::{Queryable, Selectable};

#[derive(Clone, Debug, Queryable, Selectable)]
#[diesel(table_name = notes)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct NoteRow {
    pub id: String,
    pub author_id: String,
    pub audience_id: String,
    pub is_mfm: bool,
    pub misskey_id: Option<String>,
    pub renote_of: Option<String>,
    pub pure_renote: bool,
    pub allow_quotes: bool,
    pub text: String,
    pub cw: Option<String>,
    pub visibility: String,
    pub reply_to: Option<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i64,
    pub reply_recipient_ids: Option<Vec<String>>,
}
