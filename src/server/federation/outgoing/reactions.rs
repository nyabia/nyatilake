use super::{activity_id, blocked_by_either, budget, insert_deliveries, internal};
use crate::{
    models::local_emoji_name,
    server::{
        auth, config, emojis,
        federation::identity,
        schema::{
            accounts, custom_emojis, federation_actors, federation_deliveries as deliveries,
            federation_local_reactions as local, federation_objects, follows,
            misskey_note_recipients as recipients, notes,
        },
        sql::{federation_contact_allowed, federation_has_rule},
    },
};
use diesel::{dsl::{case_when, exists, not}, prelude::*, sql_types::{Array, Integer, Nullable, Text}};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::{json, Value};

diesel::define_sql_function! {
    fn array_append(value: Nullable<Array<Text>>, element: Text) -> Nullable<Array<Text>>;
}
diesel::define_sql_function! {
    fn array_position(value: Nullable<Array<Text>>, element: Text) -> Nullable<Integer>;
}

/// Record only authorized delivery attempts. Taking the live row's lock
/// fences replacement/cancellation even if the worker already claimed a job.
pub(in crate::server::federation) async fn record_reaction_attempt(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    actor_id: &str,
    activity: &str,
    inbox: &str,
) -> QueryResult<bool> {
    let already_recorded = array_position(local::inboxes, inbox).is_not_null();
    let changed = diesel::update(local::table.find((note_id, actor_id)).filter(local::activity_uri.eq(activity)))
        .set(local::inboxes.eq(case_when(already_recorded, local::inboxes)
            .otherwise(array_append(local::inboxes, inbox))))
        .execute(conn).await?;
    Ok(changed != 0)
}

/// Send directly to a remote author, and to the reactor's remote followers
/// only where they may read the original. Never address a shared inbox.
pub(in crate::server::federation) async fn reaction_destinations(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    actor_id: &str,
    inbox: Option<&str>,
) -> QueryResult<Vec<String>> {
    let note = notes::table
        .inner_join(accounts::table)
        .filter(notes::id.eq(note_id))
        .filter(notes::deleted_at.is_null())
        .filter(not(notes::pure_renote))
        .filter(not(accounts::is_suspended))
        .filter(not(federation_has_rule(accounts::host, "blocked")))
        .filter(accounts::host.is_null().or(exists(federation_objects::table
            .filter(federation_objects::note_id.eq(note_id))
            .select(federation_objects::note_id))))
        .select((notes::author_id, notes::audience_id, notes::visibility))
        .first::<(String, String, String)>(conn)
        .await
        .optional()?;
    let Some((author, audience, visibility)) = note else { return Ok(Vec::new()) };
    let follows_reactor = exists(follows::table.filter(
        follows::follower_id.eq(accounts::id).and(follows::followee_id.eq(actor_id)),
    ));
    let mut destinations = federation_actors::table
        .inner_join(accounts::table)
        .filter(accounts::host.is_not_null())
        .filter(not(accounts::is_suspended))
        .filter(federation_contact_allowed(accounts::host, true))
        .filter(not(blocked_by_either(actor_id)))
        .filter(not(blocked_by_either(&author)))
        .into_boxed();
    destinations = match visibility.as_str() {
        "public" | "home" => destinations.filter(accounts::id.eq(&author).or(follows_reactor)),
        "followers" => {
            let can_read = accounts::id.eq(&audience)
                .or(exists(follows::table.filter(
                    follows::follower_id.eq(accounts::id).and(follows::followee_id.eq(&audience)),
                )))
                .or(exists(recipients::table.filter(
                    recipients::note_id.eq(note_id).and(recipients::account_id.eq(accounts::id)),
                )));
            destinations.filter(accounts::id.eq(&author).or(follows_reactor.and(can_read)))
        }
        // The reaction mutation is read-only for direct notes.
        _ => return Ok(Vec::new()),
    };
    if let Some(inbox) = inbox {
        destinations = destinations.filter(federation_actors::inbox_uri.eq(inbox));
    }
    destinations.select(federation_actors::inbox_uri).distinct().load(conn).await
}

async fn undo_destinations(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    activity: &str,
    stored: Option<Vec<String>>,
) -> QueryResult<Vec<String>> {
    if let Some(inboxes) = stored {
        return Ok(inboxes);
    }
    let jobs = deliveries::table
        .filter(deliveries::activity_uri.eq(activity))
        .select((deliveries::inbox_uri, deliveries::attempt_count, deliveries::last_error))
        .for_update()
        .load::<(String, i32, Option<String>)>(conn)
        .await?;
    let was_attempted = |attempts, error: Option<&str>| {
        attempts != 0 && error != Some("recipient no longer permitted")
    };
    if !jobs.is_empty() {
        return Ok(jobs.into_iter().filter_map(|(inbox, attempts, error)| {
            was_attempted(attempts, error.as_deref()).then_some(inbox)
        }).collect());
    }
    // Older records were delivered only to the note author's personal inbox.
    notes::table
        .inner_join(federation_actors::table.on(federation_actors::account_id.eq(notes::author_id)))
        .filter(notes::id.eq(note_id))
        .select(federation_actors::inbox_uri)
        .load(conn)
        .await
}

fn reaction_context() -> Value {
    let mut extension = emojis::context();
    extension["_misskey_reaction"] = json!("misskey:_misskey_reaction");
    json!(["https://www.w3.org/ns/activitystreams", extension])
}

pub(crate) async fn enqueue_reaction(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    actor_id: &str,
    current: Option<&str>,
) -> Result<(), ServerFnError> {
    if !config().federation_enabled {
        return Ok(());
    }
    // The caller holds the note lock for the reaction mutation.
    let old = local::table.find((note_id, actor_id))
        .select((local::activity_uri, local::emoji, local::inboxes))
        .for_update()
        .first::<(String, String, Option<Vec<String>>)>(conn)
        .await.optional().map_err(internal)?;
    let undo = if let Some((id, emoji, inboxes)) = old {
        let inboxes = undo_destinations(conn, note_id, &id, inboxes).await.map_err(internal)?;
        diesel::delete(local::table.find((note_id, actor_id))).execute(conn).await.map_err(internal)?;
        (!inboxes.is_empty()).then_some((id, emoji, inboxes))
    } else {
        None
    };
    let inboxes = if current.is_some() {
        reaction_destinations(conn, note_id, actor_id, None).await.map_err(internal)?
    } else {
        Vec::new()
    };
    if undo.is_none() && inboxes.is_empty() {
        return Ok(());
    }
    budget(conn, undo.as_ref().map_or(0, |(_, _, inboxes)| inboxes.len()) + inboxes.len()).await?;
    let object = identity::object_uri(conn, note_id).await.map_err(internal)?;
    let sender = identity::actor(conn, actor_id).await.map_err(internal)?.uri;
    if let Some((liked, emoji, inboxes)) = undo {
        let id = activity_id();
        let payload = json!({"@context":reaction_context(), "id":id,"type":"Undo","actor":sender,
            "object":{"id":liked,"type":"Like","actor":sender,"object":object,
                "content":emoji,"_misskey_reaction":emoji}});
        let targets: Vec<_> = inboxes.iter().map(String::as_str).collect();
        insert_deliveries(conn, &id, actor_id, &targets, &payload, false).await?;
    }
    if let Some(emoji) = current.filter(|_| !inboxes.is_empty()) {
        let id = activity_id();
        let mut payload = json!({"@context":reaction_context(), "id":id,"type":"Like","actor":sender,
            "object":object,"content":emoji,"_misskey_reaction":emoji});
        if let Some(name) = local_emoji_name(emoji) {
            let local_only = custom_emojis::table.find(name).select(custom_emojis::local_only)
                .first::<bool>(conn).await.optional().map_err(internal)?.unwrap_or(false);
            if !local_only {
                let tag = emojis::published_tag(conn, name).await
                    .map_err(|_| auth::error(500, "이모지 주소를 만들 수 없습니다."))?
                    .ok_or_else(|| auth::error(404, "이모지를 찾을 수 없습니다."))?;
                payload["tag"] = json!([tag]);
            }
        }
        let targets: Vec<_> = inboxes.iter().map(String::as_str).collect();
        insert_deliveries(conn, &id, actor_id, &targets, &payload, false).await?;
        diesel::insert_into(local::table).values((
            local::note_id.eq(note_id), local::account_id.eq(actor_id), local::activity_uri.eq(id),
            local::emoji.eq(emoji), local::inboxes.eq(Vec::<String>::new()),
        )).execute(conn).await.map_err(internal)?;
    }
    Ok(())
}
