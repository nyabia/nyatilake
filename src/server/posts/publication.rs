use super::{hydration::hydrate, redraft, renotes::lock_renote_pair};
use crate::{
    models::{
        compose::{
            CreateNote, QuoteComposerSettings, MAX_ATTACHMENTS, MAX_ATTACHMENT_ALT_CHARS,
            MAX_NOTE_BODY_CHARS, MAX_NOTE_CW_CHARS,
        },
        mentions::{mention_handles, reply_text_handles, MAX_DIRECT_RECIPIENTS, MAX_NOTE_MENTIONS},
        note::{Note, Visibility},
    },
    server::{
        accounts::UserRow,
        auth,
        db::{self, TransactionError},
        direct, federation,
        media::row::MediaRow,
        note_access::{can_view_note_with, visibility_name, visible_row},
        note_history,
        note_row::NoteRow,
        notifications::write::{notify, retract_share_notice},
        outbox::{emit_event, ensure_outbox_budget},
        polls, profile_images,
        relationships::follows::relationship_blocked,
        schema::{accounts, media, note_mentions, notes, reactions},
        text_plugin,
    },
};
use chrono::Utc;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;
use std::collections::HashSet;
use uuid::Uuid;

pub async fn create_as(input: CreateNote, user: UserRow) -> Result<Note, ServerFnError> {
    auth::ensure_local_actor(&user)?;
    let prepared = prepare(input, &user).await?;
    let mut conn = db::connection().await?;
    let id = (*conn)
        .transaction::<_, TransactionError, _>(async |conn| {
            create_prepared_locked(conn, &user.id, prepared).await
        })
        .await
        .map_err(|error| error.0)?;
    read_created(&mut conn, &user.id, &id).await
}

pub(super) async fn create_prepared_locked(
    conn: &mut AsyncPgConnection,
    user_id: &str,
    prepared: Prepared,
) -> Result<String, TransactionError> {
    lock_author(conn, user_id).await?;
    if let Some((id, deleted_at)) = notes::table
        .filter(notes::author_id.eq(user_id))
        .filter(notes::request_id.eq(&prepared.input.request_id))
        .select((notes::id, notes::deleted_at))
        .first::<(String, Option<chrono::DateTime<Utc>>)>(conn)
        .await
        .optional()?
    {
        if deleted_at.is_some() {
            return Err(auth::error(409, "이미 삭제된 작성 요청입니다.").into());
        }
        return Ok(id);
    }
    create_locked(conn, user_id, prepared, None).await
}

async fn quote_preference(conn: &mut AsyncPgConnection, user_id: &str) -> QueryResult<bool> {
    accounts::table
        .find(user_id)
        .select(accounts::last_allow_quotes)
        .first(conn)
        .await
}

pub(super) async fn quote_composer_settings(
    conn: &mut AsyncPgConnection,
    user_id: &str,
) -> QueryResult<QuoteComposerSettings> {
    let (allow_quotes, notice_dismissed) = accounts::table
        .find(user_id)
        .select((
            accounts::last_allow_quotes,
            accounts::quote_notice_dismissed,
        ))
        .first(conn)
        .await?;
    Ok(QuoteComposerSettings {
        allow_quotes,
        notice_dismissed,
    })
}

pub(super) async fn dismiss_quote_notice(
    conn: &mut AsyncPgConnection,
    user_id: &str,
) -> QueryResult<()> {
    diesel::update(
        accounts::table
            .find(user_id)
            .filter(accounts::quote_notice_dismissed.eq(false)),
    )
    .set(accounts::quote_notice_dismissed.eq(true))
    .execute(conn)
    .await?;
    Ok(())
}

pub(super) struct Prepared {
    pub(super) input: CreateNote,
    pub(super) mentions: Vec<String>,
    pub(super) execution: Option<text_plugin::Execution>,
}

pub(super) async fn prepare(
    mut input: CreateNote,
    user: &UserRow,
) -> Result<Prepared, ServerFnError> {
    validate_note(&input)?;
    let execution = text_plugin::prepare(user, &mut input.text).await?;
    if execution
        .as_ref()
        .is_some_and(text_plugin::Execution::applied)
    {
        validate_note(&input)?;
    }
    let mentions = prepare_recipients(&mut input, user).await?;
    Ok(Prepared {
        input,
        mentions,
        execution,
    })
}

pub(super) async fn prepare_recipients(
    input: &mut CreateNote,
    user: &UserRow,
) -> Result<Vec<String>, ServerFnError> {
    let is_reply = input.reply_to.is_some();
    let mut mentions = if is_reply {
        reply_text_handles(&input.text)
    } else {
        mention_handles(&input.text)
    };
    direct::normalize_handles(&mut mentions);
    let sender = (is_reply && input.visibility != Visibility::Specified)
        .then(|| user.username.to_ascii_lowercase());
    if let Some(sender) = &sender {
        mentions.retain(|handle| handle != sender);
    }
    check_mention_count(&mentions)?;
    if let Some(handles) = &mut input.reply_recipient_handles {
        direct::normalize_handles(handles);
        handles.retain(|handle| sender.as_ref() != Some(handle));
        direct::resolve_handles(handles, user).await?;
        direct::normalize_handles(handles);
        handles.retain(|handle| sender.as_ref() != Some(handle));
    } else if input.visibility == Visibility::Specified {
        if input.recipient_handles.is_empty() {
            input.recipient_handles.clone_from(&mentions);
        } else {
            direct::normalize_handles(&mut input.recipient_handles);
        }
        direct::resolve_handles(&mut input.recipient_handles, user).await?;
    }
    Ok(mentions)
}

pub(super) async fn lock_author(conn: &mut AsyncPgConnection, user_id: &str) -> QueryResult<()> {
    // Serializes the author's request replay and media claims with ordinary publication.
    accounts::table
        .find(user_id)
        .for_update()
        .select(accounts::id)
        .first::<String>(conn)
        .await?;
    Ok(())
}

pub(super) async fn read_created(
    conn: &mut AsyncPgConnection,
    user_id: &str,
    id: &str,
) -> Result<Note, ServerFnError> {
    let row = visible_row(conn, Some(user_id), id).await?;
    hydrate(conn, vec![row], Some(user_id))
        .await?
        .pop()
        .ok_or_else(|| auth::error(500, "저장한 글을 읽을 수 없습니다."))
}

pub(super) async fn create_locked(
    conn: &mut AsyncPgConnection,
    user_id: &str,
    prepared: Prepared,
    original: Option<&NoteRow>,
) -> Result<String, TransactionError> {
    let Prepared {
        mut input,
        mentions,
        execution,
    } = prepared;
    text_plugin::check_publication(conn, user_id, execution).await?;
    ensure_outbox_budget(conn).await?;
    let parent = if let Some(parent) = &input.reply_to {
        Some(visible_row(conn, Some(user_id), parent).await?)
    } else {
        None
    };
    let direct_parent = parent.as_ref().filter(|n| n.visibility == "specified");
    let recipients = if input.visibility == Visibility::Specified {
        let handles = input
            .reply_recipient_handles
            .as_deref()
            .unwrap_or(&input.recipient_handles);
        if input.reply_to.is_some() && handles.is_empty() {
            return Err(auth::error(400, "지정 공개 답글의 수신자를 선택해 주세요.").into());
        }
        direct::select(conn, user_id, handles, direct_parent.map(|n| n.id.as_str())).await?
    } else {
        Vec::new()
    };

    let audience = parent
        .as_ref()
        .filter(|n| n.visibility == "followers" && input.visibility == Visibility::Followers)
        .map_or(user_id, |n| n.audience_id.as_str());
    let private_scope_changed = parent.as_ref().is_some_and(|n| {
        matches!(n.visibility.as_str(), "specified" | "followers")
            && n.visibility != visibility_name(input.visibility)
    });
    let reply_recipients = match (input.visibility, input.reply_recipient_handles.as_deref()) {
        (Visibility::Specified, _) => None,
        (_, None) if private_scope_changed => Some(Vec::new()),
        (_, None) => None,
        (visibility, Some(handles)) => Some(
            direct::select_reply(
                conn,
                user_id,
                handles,
                (visibility == Visibility::Followers).then_some(audience),
            )
            .await?,
        ),
    };
    if let Some(source) = original {
        redraft::check_audience(conn, source, input.visibility, audience, &recipients).await?;
    }
    let (quote, quote_author) = if let Some(target_id) = &input.quote_id {
        if input.reply_to.is_some() || !input.visibility.supports_quotes() {
            return Err(
                auth::error(400, "인용은 공개 또는 홈 범위의 독립 글로 작성해 주세요.").into(),
            );
        }
        let target = federation::quotes::target(conn, target_id, user_id)
            .await?
            .ok_or_else(|| {
                auth::error(404, "인용할 수 있는 공개 또는 홈 글을 찾을 수 없습니다.")
            })?;
        if target.permits_local_author(conn, user_id).await? {
            (Some(target_id.as_str()), Some(target.author))
        } else {
            federation::quotes::append_link(&mut input.text, &target.link);
            validate_note(&input)?;
            (None, None)
        }
    } else {
        (None, None)
    };
    let can_allow_quotes = input.visibility.supports_quotes();
    let allow_quotes = if can_allow_quotes {
        match input
            .allow_quotes
            .or_else(|| original.map(|source| source.allow_quotes))
        {
            Some(choice) => choice,
            None => quote_preference(conn, user_id).await?,
        }
    } else {
        false
    };

    let source_id = original.map(|source| source.id.as_str());
    let attached = claimable(conn, user_id, source_id, &input.attachment_ids).await?;
    if let Some(source) = original {
        redraft::verify_attachments(conn, source, &attached).await?;
    }
    let id = Uuid::now_v7().to_string();
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(&id),
            notes::author_id.eq(user_id),
            notes::local_author.eq(true),
            notes::audience_id.eq(audience),
            notes::text.eq(&input.text),
            notes::cw.eq(input.cw.filter(|cw| !cw.is_empty())),
            notes::visibility.eq(visibility_name(input.visibility)),
            notes::reply_to.eq(&input.reply_to),
            notes::reply_recipient_ids.eq(reply_recipients.as_deref()),
            notes::request_id.eq(if original.is_some() {
                &id
            } else {
                &input.request_id
            }),
            notes::renote_of.eq(quote),
            notes::allow_quotes.eq(allow_quotes),
        ))
        .execute(conn)
        .await?;
    if let Some(poll) = &input.poll {
        polls::create(conn, &id, poll).await?;
    }
    store_attachments(
        conn,
        user_id,
        &id,
        source_id,
        &input.attachment_ids,
        &input.sensitive_attachment_ids,
        input.attachment_alts,
    )
    .await?;
    if !recipients.is_empty() {
        direct::store(conn, &id, &recipients).await?;
        for recipient in &recipients {
            if !parent.as_ref().is_some_and(|p| p.author_id == *recipient) {
                notify(conn, recipient, user_id, "mention", Some(&id), "").await?;
            }
        }
    }
    let explicit = reply_recipients.as_deref().unwrap_or(&recipients);
    let mut parent_recipient = parent.as_ref().filter(|parent| {
        (input.visibility != Visibility::Specified && reply_recipients.is_none())
            || explicit.contains(&parent.author_id)
    });
    if input.visibility == Visibility::Followers {
        if let Some(parent) = parent_recipient {
            if !can_view_note_with(conn, Some(&parent.author_id), &id).await? {
                parent_recipient = None;
            }
        }
    }
    for recipient in reply_recipients.as_deref().unwrap_or_default() {
        if parent_recipient.is_none_or(|parent| parent.author_id != *recipient) {
            notify(conn, recipient, user_id, "mention", Some(&id), "").await?;
        }
    }
    let primary_recipient = quote_author
        .as_deref()
        .or_else(|| parent_recipient.map(|note| note.author_id.as_str()));
    store_mentions(
        conn,
        &id,
        user_id,
        &mentions,
        MentionNotifications::Except {
            primary: primary_recipient,
            explicit,
        },
    )
    .await?;
    if let Some(author) = quote_author {
        notify(conn, &author, user_id, "quote", Some(&id), "").await?;
    }
    federation::outgoing::enqueue_note_created(conn, &id).await?;
    if let Some(parent) = parent_recipient {
        notify(conn, &parent.author_id, user_id, "reply", Some(&id), "").await?;
    }

    emit_event(
        conn,
        "note.created",
        &id,
        1,
        json!({"note_id":id,"author_id":user_id,"audience_id":audience,
            "visibility":visibility_name(input.visibility),"reply_to":input.reply_to,"author_local":true}),
    )
    .await?;
    if can_allow_quotes {
        // Both create and redraft hold the author lock; replays never reach this write.
        diesel::update(
            accounts::table
                .find(user_id)
                .filter(accounts::last_allow_quotes.ne(allow_quotes)),
        )
        .set(accounts::last_allow_quotes.eq(allow_quotes))
        .execute(conn)
        .await?;
    }
    Ok(id)
}

pub(super) async fn claimable(
    conn: &mut AsyncPgConnection,
    owner: &str,
    source_id: Option<&str>,
    ids: &[String],
) -> Result<Vec<MediaRow>, ServerFnError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let attached = media::table
        .filter(media::id.eq_any(ids))
        .filter(media::owner_id.eq(owner))
        .filter(profile_images::unclaimed())
        .filter(
            media::note_id
                .is_null()
                .or(media::note_id.is_not_distinct_from(source_id)),
        )
        .order(media::id.asc())
        .for_update()
        .select(MediaRow::as_select())
        .load::<MediaRow>(conn)
        .await
        .map_err(db::internal)?;
    if attached.len() != ids.len() {
        return Err(auth::error(400, "첨부 파일을 사용할 수 없습니다."));
    }
    Ok(attached)
}

async fn store_attachments(
    conn: &mut AsyncPgConnection,
    owner: &str,
    id: &str,
    source_id: Option<&str>,
    ids: &[String],
    sensitive: &[String],
    alts: std::collections::BTreeMap<String, String>,
) -> Result<(), TransactionError> {
    if ids.is_empty() {
        return Ok(());
    }
    use diesel::{
        dsl::array_position,
        sql_types::{Array, Text},
    };
    let position = array_position::<Array<Text>, Text, _, _>(ids, media::id);
    let claimed = diesel::update(
        media::table
            .filter(media::id.eq_any(ids))
            .filter(media::owner_id.eq(owner))
            .filter(profile_images::unclaimed())
            .filter(
                media::note_id
                    .is_null()
                    .or(media::note_id.is_not_distinct_from(source_id)),
            ),
    )
    .set((
        media::note_id.eq(id),
        media::note_position.eq(position),
        media::sensitive.eq(media::id.eq_any(sensitive)),
    ))
    .execute(conn)
    .await?;
    if claimed != ids.len() {
        return Err(auth::error(409, "첨부 파일이 변경되었습니다. 다시 시도해 주세요.").into());
    }
    for (attachment_id, alt) in alts {
        diesel::update(
            media::table
                .find(attachment_id)
                .filter(media::owner_id.eq(owner))
                .filter(media::note_id.eq(id)),
        )
        .set(media::alt.eq(alt))
        .execute(conn)
        .await?;
    }
    Ok(())
}

pub async fn delete_as(id: String, user: UserRow) -> Result<(), ServerFnError> {
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, TransactionError, _>(async |conn| {
            let note = notes::table
                .find(&id)
                .for_update()
                .select(NoteRow::as_select())
                .first::<NoteRow>(conn)
                .await
                .optional()?
                .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))?;
            if note.author_id != user.id {
                return Err(auth::error(403, "본인의 글만 삭제할 수 있습니다.").into());
            }
            if note.deleted_at.is_some() {
                return Ok(());
            }
            delete_locked(conn, &note).await
        })
        .await
        .map_err(|error| error.0)
}

pub(super) async fn delete_locked(
    conn: &mut AsyncPgConnection,
    note: &NoteRow,
) -> Result<(), TransactionError> {
    let id = &note.id;
    let author = &note.author_id;
    if let Some(original) = note.renote_of.as_deref().filter(|_| note.pure_renote) {
        lock_renote_pair(conn, author, original).await?;
    }
    ensure_outbox_budget(conn).await?;
    federation::outgoing::enqueue_note_deleted(conn, id).await?;

    diesel::update(notes::table.find(id))
        .set((
            notes::deleted_at.eq(Utc::now()),
            notes::text.eq(""),
            notes::cw.eq(None::<String>),
            notes::version.eq(note.version + 1),
        ))
        .execute(conn)
        .await?;
    crate::server::profile_pins::note_deleted(conn, author, id).await?;
    if let Some(original) = note.renote_of.as_deref() {
        retract_share_notice(conn, id, author, note.pure_renote, original).await?;
    }
    note_history::clear(conn, id).await?;
    diesel::delete(reactions::table.filter(reactions::note_id.eq(id)))
        .execute(conn)
        .await?;

    emit_event(
        conn,
        "note.deleted",
        id,
        note.version + 1,
        json!({"note_id":id,"author_id":author,"audience_id":note.audience_id,
            "visibility":note.visibility,"reply_to":note.reply_to,"author_local":true}),
    )
    .await?;
    Ok(())
}

pub(super) fn check_mention_count(handles: &[String]) -> Result<(), ServerFnError> {
    if handles.len() > MAX_NOTE_MENTIONS {
        return Err(auth::error(
            400,
            format!("멘션은 글 하나에 {MAX_NOTE_MENTIONS}명까지 가능합니다."),
        ));
    }
    Ok(())
}

pub(super) fn check_body_size(body: &str, cw: Option<&str>) -> Result<(), ServerFnError> {
    if body.chars().nth(MAX_NOTE_BODY_CHARS).is_some()
        || cw.is_some_and(|s| s.chars().nth(MAX_NOTE_CW_CHARS).is_some())
    {
        return Err(auth::error(400, format!("본문은 {MAX_NOTE_BODY_CHARS}자, 내용 경고는 {MAX_NOTE_CW_CHARS}자까지 작성할 수 있습니다.")));
    }
    Ok(())
}

pub(super) fn validate_note(input: &CreateNote) -> Result<(), ServerFnError> {
    if input.recipient_handles.len() > MAX_DIRECT_RECIPIENTS
        || input.visibility != Visibility::Specified && !input.recipient_handles.is_empty()
        || input
            .reply_recipient_handles
            .as_ref()
            .is_some_and(|handles| {
                handles.len() > MAX_DIRECT_RECIPIENTS
                    || input.reply_to.is_none()
                    || !input.recipient_handles.is_empty()
            })
    {
        return Err(auth::error(400, "수신자와 공개 범위를 확인해 주세요."));
    }
    check_body_size(&input.text, input.cw.as_deref())?;

    if let Some(poll) = &input.poll {
        polls::validate(poll)?;
    }
    if input.text.trim().is_empty() && input.attachment_ids.is_empty() && input.poll.is_none() {
        return Err(auth::error(400, "본문 또는 첨부 파일을 넣어 주세요."));
    }
    if input.attachment_ids.len() > MAX_ATTACHMENTS
        || input.attachment_ids.iter().collect::<HashSet<_>>().len() != input.attachment_ids.len()
    {
        return Err(auth::error(
            400,
            format!("첨부는 중복 없이 {MAX_ATTACHMENTS}개까지 가능합니다."),
        ));
    }

    let sensitive = &input.sensitive_attachment_ids;
    if sensitive.len() > input.attachment_ids.len()
        || sensitive.iter().collect::<HashSet<_>>().len() != sensitive.len()
        || sensitive
            .iter()
            .any(|id| !input.attachment_ids.contains(id))
    {
        return Err(auth::error(
            400,
            "민감 표시할 파일은 이 글의 첨부에서 중복 없이 선택해 주세요.",
        ));
    }

    if input.attachment_alts.len() > MAX_ATTACHMENTS
        || input.attachment_alts.iter().any(|(id, alt)| {
            !input.attachment_ids.contains(id)
                || alt.chars().nth(MAX_ATTACHMENT_ALT_CHARS).is_some()
        })
    {
        return Err(auth::error(
            400,
            format!(
                "첨부한 파일의 대체 텍스트는 {MAX_ATTACHMENT_ALT_CHARS}자까지 작성할 수 있습니다."
            ),
        ));
    }
    if input.request_id.is_empty() || input.request_id.len() > 128 {
        return Err(auth::error(400, "작성 요청 식별자가 올바르지 않습니다."));
    }
    Ok(())
}

pub(super) enum MentionNotifications<'a> {
    Silent,
    Except {
        primary: Option<&'a str>,
        explicit: &'a [String],
    },
}

pub(super) async fn store_mentions(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    author_id: &str,
    handles: &[String],
    notifications: MentionNotifications<'_>,
) -> Result<(), ServerFnError> {
    if handles.is_empty() {
        return Ok(());
    }
    let usernames: Vec<_> = handles
        .iter()
        .map(|s| s.split('@').next().unwrap_or_default())
        .collect();
    let users = accounts::table
        .filter(accounts::username.eq_any(usernames))
        .filter(accounts::is_suspended.eq(false))
        .select((accounts::id, accounts::username, accounts::host))
        .load::<(String, String, Option<String>)>(conn)
        .await
        .map_err(db::internal)?;

    for (id, username, host) in users {
        let handle = match host {
            Some(host) => format!("{username}@{host}"),
            None => username,
        };
        if !handles.contains(&handle.to_ascii_lowercase())
            || relationship_blocked(conn, author_id, &id).await?
            || !can_view_note_with(conn, Some(&id), note_id).await?
        {
            continue;
        }
        diesel::insert_into(note_mentions::table)
            .values((
                note_mentions::note_id.eq(note_id),
                note_mentions::account_id.eq(&id),
            ))
            .on_conflict_do_nothing()
            .execute(conn)
            .await
            .map_err(db::internal)?;
        if matches!(notifications, MentionNotifications::Except { primary, explicit }
            if primary != Some(id.as_str()) && !explicit.contains(&id))
        {
            notify(conn, &id, author_id, "mention", Some(note_id), "").await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_contract_requires_content_and_unique_bounded_attachments() {
        let mut note = CreateNote {
            recipient_handles: Vec::new(),
            request_id: "test".into(),
            ..Default::default()
        };
        assert!(validate_note(&note).is_err());
        note.text = "안녕 $[tada 고양이]".into();
        assert!(validate_note(&note).is_ok());
        note.attachment_ids = vec!["first".into(), "second".into()];
        note.sensitive_attachment_ids = vec!["first".into()];
        assert!(validate_note(&note).is_ok());
        note.sensitive_attachment_ids.push("first".into());
        assert!(validate_note(&note).is_err());
        note.sensitive_attachment_ids = vec!["other".into()];
        assert!(validate_note(&note).is_err());
        note.sensitive_attachment_ids.clear();
        note.attachment_ids = vec!["same".into(), "same".into()];
        assert!(validate_note(&note).is_err());
    }

    #[test]
    fn note_limits_count_unicode_scalars_and_bound_recipients() {
        let mut note = CreateNote {
            text: "글".repeat(MAX_NOTE_BODY_CHARS),
            cw: Some("𐐀".repeat(MAX_NOTE_CW_CHARS)),
            visibility: Visibility::Specified,
            recipient_handles: (0..MAX_DIRECT_RECIPIENTS)
                .map(|n| format!("user{n}"))
                .collect(),
            request_id: "boundary".into(),
            ..Default::default()
        };
        assert!(validate_note(&note).is_ok());
        note.text.push('글');
        assert!(validate_note(&note).is_err());
        note.text.pop();
        note.cw.as_mut().unwrap().push('𐐀');
        assert!(validate_note(&note).is_err());

        note.cw = None;
        note.recipient_handles.push("one_more".into());
        assert!(validate_note(&note).is_err());
    }
}
