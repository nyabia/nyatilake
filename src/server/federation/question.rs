use super::{actor::FederatedActor, identity, receive};
use crate::models::mentions::MAX_DIRECT_RECIPIENTS;
use crate::server::{
    outbox, polls,
    schema::{
        accounts, federation_local_keys, federation_objects, misskey_note_recipients, note_polls,
        notes,
    },
};
use anyhow::{ensure, Context};
use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{Array, Bool, Integer, Nullable, Text, Timestamptz},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::Value;

diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, federation_local_keys);

struct Question {
    choices: Vec<String>,
    votes: Vec<i32>,
    multiple: bool,
    end: Option<DateTime<Utc>>,
    hidden: bool,
}

fn time(value: &Value) -> anyhow::Result<DateTime<Utc>> {
    Ok(
        DateTime::parse_from_rfc3339(value.as_str().context("invalid poll timestamp")?)?
            .with_timezone(&Utc),
    )
}

fn parse(obj: &Value) -> anyhow::Result<Question> {
    let multiple = obj.get("anyOf").is_some();
    ensure!(
        multiple != obj.get("oneOf").is_some(),
        "invalid poll choices"
    );
    let list = obj[if multiple { "anyOf" } else { "oneOf" }]
        .as_array()
        .context("missing poll choices")?;
    ensure!(
        (2..=64).contains(&list.len()),
        "poll choice count out of range"
    );
    let mut choices = Vec::with_capacity(list.len());
    let mut votes = Vec::with_capacity(list.len());
    let hidden = list.iter().any(|v| v["replies"]["totalItems"].is_null());

    for item in list {
        let name = item["name"].as_str().context("missing poll choice name")?;
        ensure!(
            !name.trim().is_empty()
                && name.chars().count() <= 500
                && !choices.iter().any(|s| s == name),
            "invalid or ambiguous poll choice"
        );
        let count = match item.get("replies") {
            Some(replies) if !replies["totalItems"].is_null() => i32::try_from(
                replies["totalItems"]
                    .as_u64()
                    .context("invalid poll total")?,
            )?,
            _ => 0,
        };
        choices.push(name.to_owned());
        votes.push(count);
    }

    let end_time = obj
        .get("endTime")
        .filter(|v| !v.is_null())
        .map(time)
        .transpose()?;
    let end = match obj.get("closed") {
        None | Some(Value::Null | Value::Bool(false)) => end_time,
        Some(Value::Bool(true)) => Some(end_time.unwrap_or_else(Utc::now).min(Utc::now())),
        Some(v) => Some(time(v)?),
    };
    Ok(Question {
        choices,
        votes,
        hidden,
        multiple,
        end,
    })
}

pub(super) async fn create(
    conn: &mut AsyncPgConnection,
    id: &str,
    obj: &Value,
) -> anyhow::Result<()> {
    let p = parse(obj)?;
    let updated = obj.get("updated").map(time).transpose()?;
    diesel::insert_into(note_polls::table)
        .values((
            note_polls::note_id.eq(id),
            note_polls::choices.eq(p.choices),
            note_polls::votes.eq(p.votes),
            note_polls::multiple.eq(p.multiple),
            note_polls::expires_at.eq(p.end),
            note_polls::remote_updated_at.eq(updated),
            note_polls::totals_hidden.eq(p.hidden),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn update(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
) -> anyhow::Result<()> {
    let obj = &activity["object"];
    ensure!(
        obj["type"] == "Question" && obj["attributedTo"] == actor.uri.as_str(),
        "unsupported poll update"
    );
    let uri = obj["id"].as_str().context("missing poll id")?;
    let vis = receive::audience(obj, actor.followers.as_ref())?;
    let envelope = receive::audience(activity, actor.followers.as_ref())?;
    if (envelope == "specified" && vis != "specified")
        || (envelope == "followers" && matches!(vis, "public" | "home"))
    {
        return Ok(());
    }

    if vis == "specified" {
        let recipients = federation_objects::table
            .inner_join(
                misskey_note_recipients::table
                    .on(misskey_note_recipients::note_id.eq(federation_objects::note_id)),
            )
            .inner_join(accounts::table.on(accounts::id.eq(misskey_note_recipients::account_id)))
            .left_join(
                federation_local_keys::table.on(federation_local_keys::account_id.eq(accounts::id)),
            )
            .filter(federation_objects::actor_id.eq(&actor.account_id))
            .filter(federation_objects::object_uri.eq(uri))
            .filter(accounts::host.is_null())
            .select((accounts::id, federation_local_keys::misskey_id.nullable()))
            .limit(33)
            .load::<(String, Option<String>)>(conn)
            .await?;
        if recipients.is_empty() || recipients.len() > MAX_DIRECT_RECIPIENTS {
            return Ok(());
        }
        let object_to = [
            receive::addressed(obj, "to")?,
            receive::addressed(obj, "cc")?,
        ]
        .concat();
        let activity_to = [
            receive::addressed(activity, "to")?,
            receive::addressed(activity, "cc")?,
        ]
        .concat();
        let origin = super::origin();
        for (id, misskey_id) in recipients {
            // Match identity::actor's native and imported routes in one batch.
            let local = match misskey_id {
                Some(old) => format!("{origin}/users/{old}"),
                None => format!("{origin}/ap/actors/{id}"),
            };
            if !object_to.contains(&local)
                || (envelope == "specified" && !activity_to.contains(&local))
            {
                return Ok(());
            }
        }
    }

    let p = parse(obj)?;
    let stamp = obj
        .get("updated")
        .or_else(|| activity.get("published"))
        .map(time)
        .transpose()?;

    #[expect(clippy::disallowed_methods, reason = "the conditional update zips old and incoming vote arrays with multi-argument UNNEST and rebuilds them in the same guarded write")]
    let changed=diesel::sql_query(
        "UPDATE note_polls p SET
            totals_hidden=$9,
            votes=CASE WHEN $9 THEN p.votes
                WHEN $8::timestamptz IS NULL THEN ARRAY(SELECT greatest(x,y) FROM unnest(p.votes,$4::int[]) u(x,y))
                ELSE $4 END,
            expires_at=CASE WHEN p.expires_at<=now() THEN p.expires_at ELSE coalesce($5,p.expires_at) END,
            remote_updated_at=coalesce($8,p.remote_updated_at)
         FROM federation_objects f JOIN notes n ON n.id=f.note_id
         WHERE f.object_uri=$1 AND f.actor_id=$2 AND n.author_id=$2 AND n.deleted_at IS NULL
           AND p.note_id=f.note_id AND (n.visibility=$3 OR (n.visibility='home' AND $3='public'))
           AND p.choices=$6 AND p.multiple=$7 AND ($8 IS NULL OR p.remote_updated_at IS NULL OR $8>p.remote_updated_at)
           AND NOT ($8 IS NULL AND p.remote_updated_at IS NOT NULL AND p.totals_hidden AND NOT $9)
         RETURNING p.note_id AS id")
        .bind::<Text,_>(uri)
        .bind::<Text,_>(&actor.account_id)
        .bind::<Text,_>(vis)
        .bind::<Array<Integer>,_>(p.votes)
        .bind::<Nullable<Timestamptz>,_>(p.end)
        .bind::<Array<Text>,_>(p.choices)
        .bind::<Bool,_>(p.multiple)
        .bind::<Nullable<Timestamptz>,_>(stamp)
        .bind::<Bool,_>(p.hidden)
        .get_result::<identity::Id>(conn).await.optional()?;

    if let Some(row) = changed {
        outbox::ensure_outbox_budget(conn)
            .await
            .map_err(|_| anyhow::anyhow!(super::inbox::Retryable))?;
        polls::changed(conn, &row.id)
            .await
            .map_err(|_| anyhow::anyhow!(super::inbox::Retryable))?;
    }
    Ok(())
}

pub(super) async fn receive_vote(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
) -> anyhow::Result<bool> {
    let obj = &activity["object"];
    let (Some(name), Some(parent)) = (obj["name"].as_str(), obj["inReplyTo"].as_str()) else {
        return Ok(false);
    };
    let Some(id) = identity::resolve_note(conn, parent).await? else {
        return Ok(false);
    };
    let owner = note_polls::table
        .inner_join(notes::table)
        .inner_join(accounts::table.on(accounts::id.eq(notes::author_id)))
        .filter(notes::id.eq(&id))
        .filter(accounts::host.is_null())
        .select(notes::author_id)
        .get_result::<String>(conn)
        .await
        .optional()?;
    let Some(owner) = owner else {
        return Ok(false);
    };
    let owner = identity::actor(conn, &owner).await?.uri;

    for envelope in [activity, obj] {
        ensure!(
            receive::addressed(envelope, "to")? == [owner.as_str()]
                && ["cc", "bcc", "bto"]
                    .iter()
                    .all(|field| receive::addressed(envelope, field).is_ok_and(|v| v.is_empty())),
            "invalid poll vote addressing"
        );
    }
    polls::vote(
        conn,
        &id,
        &actor.account_id,
        polls::Choice::RemoteName(name),
    )
    .await
    .map_err(|e| match &e {
        dioxus::prelude::ServerFnError::ServerError { code, .. } if *code >= 500 => {
            anyhow::anyhow!(super::inbox::Retryable)
        }
        _ => anyhow::anyhow!(e.to_string()),
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_totals_hide_all_choices_without_losing_a_zero_count() {
        let mut object = json!({"oneOf":[
            {"name":"First","replies":{"type":"Collection","totalItems":0}},
            {"name":"Second","replies":{"type":"Collection","totalItems":7}}
        ]});
        let visible = parse(&object).unwrap();
        assert!(!visible.hidden);
        assert_eq!(visible.votes, [0, 7]);
        object["oneOf"][0]
            .as_object_mut()
            .unwrap()
            .remove("replies");
        assert!(parse(&object).unwrap().hidden);
    }
}
