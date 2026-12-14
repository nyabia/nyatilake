#[cfg(test)]
mod tests;

use super::{addressed, audience, note::content_warning, note_body, FederatedActor};
use crate::models::compose::{MAX_NOTE_BODY_CHARS, MAX_NOTE_CW_CHARS};
use crate::server::{
    note_row::NoteRow,
    posts::revisions,
    schema::{federation_objects as objects, notes},
};
use anyhow::{ensure, Context};
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::Value;

const CONTENT_FIELDS: [&str; 7] = [
    "content",
    "mediaType",
    "source",
    "_misskey_content",
    "summary",
    "sensitive",
    "tag",
];

const QUOTE_POLICY_FIELDS: [&str; 2] = [
    "interactionPolicy",
    "https://gotosocial.org/ns#interactionPolicy",
];

fn addresses(value: &Value) -> anyhow::Result<Vec<String>> {
    let mut all = addressed(value, "to")?;
    all.extend(addressed(value, "cc")?);
    Ok(all)
}

pub(super) async fn update(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    resolution: super::reference::Resolution<'_>,
) -> anyhow::Result<()> {
    let object = &activity["object"];
    ensure!(
        object["attributedTo"] == actor.uri.as_str(),
        "note edit author mismatch"
    );
    let uri = object["id"].as_str().context("missing note id")?;
    ensure!(
        url::Url::parse(uri)?.origin() == actor.uri.origin(),
        "note edit origin mismatch"
    );
    let Some(at) = object["updated"].as_str() else {
        return Ok(());
    };
    let at = DateTime::parse_from_rfc3339(at)?.with_timezone(&Utc);
    let binding = objects::table
        .find(uri)
        .filter(objects::actor_id.eq(&actor.account_id));
    let Some((id, mut raw)) = binding
        .select((objects::note_id, objects::raw_json))
        .for_update()
        .first::<(String, Value)>(conn)
        .await
        .optional()?
    else {
        return Ok(());
    };
    let Some(note) = notes::table
        .find(&id)
        .filter(notes::author_id.eq(&actor.account_id))
        .filter(notes::deleted_at.is_null())
        .for_update()
        .select(NoteRow::as_select())
        .first::<NoteRow>(conn)
        .await
        .optional()?
    else {
        return Ok(());
    };
    if raw["type"] != object["type"] || object["content"].as_str().is_none() {
        return Ok(());
    }

    let stamp = raw["updated"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or(note.created_at);
    if at <= stamp {
        return Ok(());
    }
    let public = |vis: &str| matches!(vis, "public" | "home");
    let required = addresses(&raw)?;
    for envelope in [object, activity] {
        let visibility = audience(envelope, actor.followers.as_ref())?;
        if public(&note.visibility) && !public(visibility) {
            return Ok(());
        }
        if !public(&note.visibility) {
            if note.visibility != visibility {
                return Ok(());
            }
            let delivered = addresses(envelope)?;
            if required.iter().any(|uri| !delivered.contains(uri)) {
                return Ok(());
            }
        }
    }

    let fields = object.as_object().context("invalid note edit")?;
    let (mut body, is_mfm) = note_body(fields)?;
    let quoted = if note.pure_renote {
        note.renote_of.clone()
    } else {
        super::super::quotes::incoming(
            conn,
            object,
            &actor.account_id,
            &actor.uri,
            Some(resolution),
            &mut body,
        )
        .await?
    };
    let quote_changed = quoted != note.renote_of;
    let cw = content_warning(fields)?;
    ensure!(
        body.chars().count() <= MAX_NOTE_BODY_CHARS
            && cw
                .as_deref()
                .is_none_or(|s| s.chars().count() <= MAX_NOTE_CW_CHARS),
        "edited note too long"
    );
    if quote_changed
        || body != note.text
        || CONTENT_FIELDS
            .iter()
            .any(|&key| object.get(key) != raw.get(key))
    {
        let prior = revisions::latest(conn, &id).await?.map_or(0, |(n, _)| n);
        revisions::replace_locked(conn, &note, prior, at, &body, cw.as_deref(), is_mfm)
            .await
            .map_err(|_| anyhow::anyhow!(super::super::inbox::Retryable))?;
    }
    if quote_changed {
        diesel::update(notes::table.find(&id))
            .set(notes::renote_of.eq(quoted.as_deref()))
            .execute(conn)
            .await?;
    }

    let fields = raw.as_object_mut().context("invalid stored note")?;
    for key in CONTENT_FIELDS
        .into_iter()
        .chain(QUOTE_POLICY_FIELDS)
        .chain(super::super::quotes::reference_fields())
    {
        if let Some(value) = object.get(key) {
            fields.insert(key.to_owned(), value.clone());
        } else {
            fields.remove(key);
        }
    }
    raw["updated"] = object["updated"].clone();
    diesel::update(objects::table.find(uri))
        .set(objects::raw_json.eq(raw))
        .execute(conn)
        .await?;
    Ok(())
}
