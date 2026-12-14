use super::{hydration, publication, revisions};
use crate::{
    models::{
        compose::{CreateNote, PollDraft, RedraftSeed},
        note::{Attachment, Note, Visibility},
    },
    server::{
        accounts::UserRow,
        auth,
        db::{self, TransactionError},
        media as storage,
        media::row::MediaRow,
        note_access::parse_visibility,
        note_row::NoteRow,
        schema::{
            accounts, media, misskey_media_files as legacy, misskey_note_attachments as imports,
            misskey_note_recipients, note_polls, note_redrafts, notes,
        },
    },
};
use chrono::{DateTime, TimeDelta, Utc};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::{collections::HashMap, time::Duration};
use uuid::Uuid;

#[cfg(test)]
mod tests;

const KEEP_MEDIA: TimeDelta = TimeDelta::hours(24);

pub(crate) async fn seed(
    user: &UserRow,
    original_id: String,
) -> Result<RedraftSeed, ServerFnError> {
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, TransactionError, _>(async |conn| {
            let row = notes::table
                .find(&original_id)
                .for_share()
                .select((
                    NoteRow::as_select(),
                    notes::local_author,
                    notes::reference_only,
                ))
                .first(conn)
                .await
                .optional()?;
            let source = own_source(row, &user.id)?;
            if source.deleted_at.is_some() {
                return Err(source_conflict().into());
            }
            read_seed(conn, source).await
        })
        .await
        .map_err(|error| error.0)
}

async fn read_seed(
    conn: &mut AsyncPgConnection,
    source: NoteRow,
) -> Result<RedraftSeed, TransactionError> {
    let revision = current_revision(conn, &source.id).await?;
    let attachments = original_attachments(conn, &source).await?;
    let visibility = parse_visibility(&source.visibility);
    let recipient_handles = if visibility == Visibility::Specified {
        hydration::recipient_handles(conn, &[&source.id])
            .await?
            .remove(&source.id)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let reply_recipient_handles = if let Some(ids) = source
        .reply_recipient_ids
        .as_ref()
        .filter(|_| source.reply_to.is_some())
    {
        let rows = accounts::table
            .filter(accounts::id.eq_any(ids))
            .select((accounts::username, accounts::host))
            .order((accounts::host, accounts::username))
            .load::<(String, Option<String>)>(conn)
            .await?;
        Some(
            rows.into_iter()
                .map(|(username, host)| match host {
                    Some(host) => format!("{username}@{host}"),
                    None => username,
                })
                .collect(),
        )
    } else {
        None
    };
    let poll = note_polls::table
        .find(&source.id)
        .select((
            note_polls::choices,
            note_polls::multiple,
            note_polls::expires_at,
        ))
        .first::<(Vec<String>, bool, Option<DateTime<Utc>>)>(conn)
        .await
        .optional()?
        .map(|(choices, multiple, expires_at)| PollDraft {
            choices,
            multiple,
            expires_in_seconds: expires_at.map(|end| {
                (end - source.created_at)
                    .num_seconds()
                    .clamp(1, 315_360_000)
            }),
        });
    let input = CreateNote {
        recipient_handles,
        reply_recipient_handles,
        quote_id: source.renote_of,
        allow_quotes: visibility.supports_quotes().then_some(source.allow_quotes),
        poll,
        text: source.text,
        cw: source.cw,
        visibility,
        reply_to: source.reply_to,
        attachment_ids: attachments.iter().map(|file| file.id.clone()).collect(),
        sensitive_attachment_ids: attachments
            .iter()
            .filter(|file| file.sensitive)
            .map(|file| file.id.clone())
            .collect(),
        attachment_alts: attachments
            .iter()
            .filter(|file| !file.alt.is_empty())
            .map(|file| (file.id.clone(), file.alt.clone()))
            .collect(),
        request_id: format!("{}:{revision}:{}", source.id, Uuid::new_v4()),
    };
    Ok(RedraftSeed { input, attachments })
}

async fn original_attachments(
    conn: &mut AsyncPgConnection,
    source: &NoteRow,
) -> Result<Vec<Attachment>, TransactionError> {
    let rows = media::table
        .filter(media::note_id.eq(&source.id))
        .order((
            media::note_position.asc().nulls_last(),
            media::created_at,
            media::id,
        ))
        .select(MediaRow::as_select())
        .load::<MediaRow>(conn)
        .await?;
    let restricted = unowned_imports(conn, source).await?;
    let files = rows
        .iter()
        .map(|row| {
            let mut attachment = row.attachment()?;
            if row.owner_id != source.author_id || restricted.contains(&row.id) {
                attachment.url.clear();
                attachment.download_url = None;
                attachment.preview_url = None;
                attachment.blurhash = None;
                attachment.alt.clear();
                attachment.unavailable = true;
            }
            Ok(attachment)
        })
        .collect::<Result<_, ServerFnError>>()?;
    let mut grouped = HashMap::from([(source.id.clone(), files)]);
    storage::append_imported(conn, vec![&source.id], &mut grouped).await?;
    Ok(grouped.remove(&source.id).unwrap_or_default())
}

async fn unowned_imports(
    conn: &mut AsyncPgConnection,
    source: &NoteRow,
) -> QueryResult<Vec<String>> {
    if source.misskey_id.is_none() {
        return Ok(Vec::new());
    }
    imports::table
        .inner_join(legacy::table.on(legacy::old_id.eq(imports::file_id)))
        .filter(imports::note_id.eq(&source.id))
        .filter(legacy::owner_id.is_distinct_from(&source.author_id))
        .select(imports::media_id)
        .load(conn)
        .await
}

pub(super) async fn verify_attachments(
    conn: &mut AsyncPgConnection,
    source: &NoteRow,
    files: &[MediaRow],
) -> Result<(), TransactionError> {
    let reusing = files
        .iter()
        .any(|file| file.note_id.as_deref() == Some(&source.id));
    if reusing && source.deleted_at.is_some() {
        let expired = receipt(conn, &source.id)
            .await?
            .and_then(|row| row.keep_media_until)
            .is_some_and(|deadline| deadline <= Utc::now());
        if expired {
            return Err(auth::error(
                409,
                "원글 첨부의 보관 기간이 끝났습니다. 해당 첨부를 빼거나 다시 올려 주세요.",
            )
            .into());
        }
    }
    let restricted = if reusing {
        unowned_imports(conn, source).await?
    } else {
        Vec::new()
    };
    for file in files {
        if restricted.contains(&file.id) {
            return Err(
                auth::error(403, "본인이 소유한 원글의 첨부만 다시 쓸 수 있습니다.").into(),
            );
        }
        let object = tokio::time::timeout(
            Duration::from_secs(5),
            storage::storage().stat(&file.storage_key),
        )
        .await;
        if !matches!(object, Ok(Ok(metadata)) if metadata.is_file() && metadata.content_length() == file.size_bytes as u64)
        {
            return Err(auth::error(
                503,
                "첨부를 읽을 수 없습니다. 파일을 확인한 뒤 다시 시도해 주세요.",
            )
            .into());
        }
    }
    Ok(())
}

pub(super) async fn check_audience(
    conn: &mut AsyncPgConnection,
    source: &NoteRow,
    visibility: Visibility,
    audience: &str,
    recipients: &[String],
) -> Result<(), TransactionError> {
    let allowed = match source.visibility.as_str() {
        "followers" => visibility == Visibility::Followers && audience == source.audience_id,
        "specified" if visibility == Visibility::Specified => {
            let original_count = misskey_note_recipients::table
                .filter(misskey_note_recipients::note_id.eq(&source.id))
                .filter(misskey_note_recipients::account_id.eq_any(recipients))
                .count()
                .get_result::<i64>(conn)
                .await?;
            original_count as usize == recipients.len()
        }
        "specified" => false,
        "home" => visibility != Visibility::Public,
        _ => true,
    };
    if !allowed {
        return Err(auth::error(403, "원글보다 공개 범위나 수신자를 넓힐 수 없습니다.").into());
    }
    Ok(())
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = note_redrafts)]
struct Receipt {
    request_id: String,
    replacement_id: Option<String>,
    keep_media_until: Option<DateTime<Utc>>,
}

async fn receipt(conn: &mut AsyncPgConnection, source: &str) -> QueryResult<Option<Receipt>> {
    note_redrafts::table
        .find(source)
        .select(Receipt::as_select())
        .first(conn)
        .await
        .optional()
}

async fn current_revision(conn: &mut AsyncPgConnection, source: &str) -> QueryResult<i32> {
    Ok(revisions::latest(conn, source)
        .await?
        .map_or(0, |(revision, _)| revision))
}

fn request_revision(source: &str, request_id: &str) -> Result<i32, ServerFnError> {
    if request_id.len() <= 128 {
        if let Some((revision, nonce)) = request_id
            .strip_prefix(source)
            .and_then(|request| request.strip_prefix(':'))
            .and_then(|request| request.split_once(':'))
        {
            if let Ok(revision) = revision.parse::<i32>() {
                if revision >= 0 && Uuid::parse_str(nonce).is_ok() {
                    return Ok(revision);
                }
            }
        }
    }
    Err(auth::error(400, "이 원글의 다시쓰기 요청이 아닙니다."))
}

fn source_conflict() -> ServerFnError {
    auth::error(
        409,
        "원글이 삭제되었거나 다른 곳에서 다시쓰기를 시작했습니다.",
    )
}

fn own_source(row: Option<(NoteRow, bool, bool)>, user: &str) -> Result<NoteRow, ServerFnError> {
    let Some((source, true, false)) = row else {
        return Err(auth::error(404, "다시 쓸 수 있는 원글을 찾을 수 없습니다."));
    };
    if source.author_id != user || source.pure_renote {
        return Err(auth::error(403, "본인이 작성한 글만 다시 쓸 수 있습니다."));
    }
    Ok(source)
}

async fn locked_source(
    conn: &mut AsyncPgConnection,
    id: &str,
    user: &str,
) -> Result<NoteRow, TransactionError> {
    let row = notes::table
        .find(id)
        .for_update()
        .select((
            NoteRow::as_select(),
            notes::local_author,
            notes::reference_only,
        ))
        .first(conn)
        .await
        .optional()?;
    Ok(own_source(row, user)?)
}

async fn check_revision(
    conn: &mut AsyncPgConnection,
    source: &str,
    expected: i32,
) -> Result<(), TransactionError> {
    if current_revision(conn, source).await? != expected {
        return Err(auth::error(
            409,
            "원글이 수정되었습니다. 다시쓰기 창을 다시 열어 주세요.",
        )
        .into());
    }
    Ok(())
}

pub(crate) async fn delete_original(
    user: &UserRow,
    original_id: String,
    request_id: String,
    expected_account_id: Option<&str>,
) -> Result<(), ServerFnError> {
    auth::require_expected_account(&user.id, expected_account_id)?;
    let revision = request_revision(&original_id, &request_id)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, TransactionError, _>(async |conn| {
            delete_original_locked(conn, &user.id, &original_id, &request_id, revision).await
        })
        .await
        .map_err(|error| error.0)
}

async fn delete_original_locked(
    conn: &mut AsyncPgConnection,
    user: &str,
    id: &str,
    request_id: &str,
    revision: i32,
) -> Result<(), TransactionError> {
    publication::lock_author(conn, user).await?;
    let source = locked_source(conn, id, user).await?;
    if source.deleted_at.is_some() {
        let same_early_delete = receipt(conn, id)
            .await?
            .is_some_and(|r| r.request_id == request_id && r.keep_media_until.is_some());
        return if same_early_delete {
            Ok(())
        } else {
            Err(source_conflict().into())
        };
    }
    check_revision(conn, id, revision).await?;
    publication::delete_locked(conn, &source).await?;
    diesel::insert_into(note_redrafts::table)
        .values((
            note_redrafts::source_id.eq(id),
            note_redrafts::request_id.eq(request_id),
            note_redrafts::keep_media_until.eq(Utc::now() + KEEP_MEDIA),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

fn checked_receipt(
    receipt: Option<Receipt>,
    request_id: &str,
    deleted: bool,
) -> Result<Option<String>, ServerFnError> {
    match receipt {
        Some(receipt)
            if receipt.request_id == request_id
                && receipt.keep_media_until.is_some() == deleted =>
        {
            if let Some(id) = receipt.replacement_id {
                return Ok(Some(id));
            }
            Ok(None)
        }
        None if !deleted => Ok(None),
        _ => Err(source_conflict()),
    }
}

pub(crate) async fn publish(
    user: UserRow,
    original_id: String,
    input: CreateNote,
    original_deleted: bool,
    expected_account_id: Option<&str>,
) -> Result<Note, ServerFnError> {
    auth::require_expected_account(&user.id, expected_account_id)?;
    let revision = request_revision(&original_id, &input.request_id)?;
    {
        let mut conn = db::connection().await?;
        let deleted = notes::table
            .find(&original_id)
            .filter(notes::author_id.eq(&user.id))
            .filter(notes::local_author)
            .filter(notes::reference_only.eq(false))
            .filter(notes::pure_renote.eq(false))
            .select(notes::deleted_at.is_not_null())
            .first::<bool>(&mut *conn)
            .await
            .optional()
            .map_err(db::internal)?
            .ok_or_else(|| auth::error(404, "다시 쓸 수 있는 원글을 찾을 수 없습니다."))?;
        if let Some(id) = checked_receipt(
            receipt(&mut conn, &original_id)
                .await
                .map_err(db::internal)?,
            &input.request_id,
            original_deleted,
        )? {
            return publication::read_created(&mut conn, &user.id, &id).await;
        }
        if deleted && !original_deleted {
            return Err(source_conflict());
        }
    }
    let prepared = publication::prepare(input, &user).await?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, TransactionError, _>(async |conn| {
            let id = publish_locked(
                conn,
                &user.id,
                &original_id,
                prepared,
                original_deleted,
                revision,
            )
            .await?;
            Ok(publication::read_created(conn, &user.id, &id).await?)
        })
        .await
        .map_err(|error| error.0)
}

async fn publish_locked(
    conn: &mut AsyncPgConnection,
    user: &str,
    id: &str,
    prepared: publication::Prepared,
    original_deleted: bool,
    revision: i32,
) -> Result<String, TransactionError> {
    publication::lock_author(conn, user).await?;
    let source = locked_source(conn, id, user).await?;
    if let Some(existing) = checked_receipt(
        receipt(conn, id).await?,
        &prepared.input.request_id,
        original_deleted,
    )? {
        return Ok(existing);
    }
    if source.deleted_at.is_some() != original_deleted {
        return Err(source_conflict().into());
    }
    if !original_deleted {
        check_revision(conn, id, revision).await?;
        publication::delete_locked(conn, &source).await?;
    }
    let request_id = prepared.input.request_id.clone();
    let fresh = publication::create_locked(conn, user, prepared, Some(&source)).await?;
    if original_deleted {
        diesel::update(note_redrafts::table.find(id))
            .set(note_redrafts::replacement_id.eq(&fresh))
            .execute(conn)
            .await?;
    } else {
        diesel::insert_into(note_redrafts::table)
            .values((
                note_redrafts::source_id.eq(id),
                note_redrafts::request_id.eq(request_id),
                note_redrafts::replacement_id.eq(&fresh),
            ))
            .execute(conn)
            .await?;
    }
    Ok(fresh)
}
