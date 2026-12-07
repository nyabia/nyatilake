use super::{activity_id, blocked_by_either, budget, identity, insert_deliveries, internal};
use crate::server::{
    config,
    schema::{accounts, federation_actors, federation_object_recipients as sent, follows},
    sql::federation_contact_allowed,
};
use diesel::{dsl::not, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;

pub(in crate::server) async fn enqueue_profile_pin(
    conn: &mut AsyncPgConnection,
    owner: &str,
    note: &str,
    legacy: Option<&str>,
    pinned: bool,
) -> Result<(), ServerFnError> {
    if !config().federation_enabled {
        return Ok(());
    }
    let followers = || {
        follows::table
            .inner_join(
                federation_actors::table.on(federation_actors::account_id.eq(follows::follower_id)),
            )
            .inner_join(accounts::table.on(accounts::id.eq(follows::follower_id)))
            .filter(follows::followee_id.eq(owner))
            .filter(not(accounts::is_suspended))
            .filter(federation_contact_allowed(accounts::host, true))
            .filter(not(blocked_by_either(owner)))
    };
    let recipients = followers()
        .select(federation_actors::inbox_uri)
        .distinct()
        .limit(config().outbox_limit.saturating_add(1))
        .load::<String>(conn)
        .await
        .map_err(internal)?;
    if recipients.is_empty() {
        return Ok(());
    }
    budget(conn, recipients.len()).await?;

    if pinned {
        // A current follower can discover an old note through Add even if they
        // never received its Create. Its eventual Delete must reach them too.
        diesel::insert_into(sent::table)
            .values(
                followers()
                    .filter(federation_actors::inbox_uri.eq_any(&recipients))
                    .select((
                        note.into_sql::<diesel::sql_types::Text>(),
                        follows::follower_id,
                        federation_actors::inbox_uri,
                    )),
            )
            .into_columns((sent::note_id, sent::account_id, sent::inbox_uri))
            .on_conflict_do_nothing()
            .execute(conn)
            .await
            .map_err(internal)?;
    }

    let actor = identity::actor(conn, owner).await.map_err(internal)?.uri;
    let id = activity_id();
    let payload = json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": id,
        "type": if pinned { "Add" } else { "Remove" },
        "actor": actor,
        "object": identity::note_uri(note, legacy),
        "target": super::super::featured::uri(&actor),
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "cc": [format!("{actor}/followers")],
    });
    let inboxes: Vec<_> = recipients.iter().map(String::as_str).collect();
    insert_deliveries(conn, &id, owner, &inboxes, &payload, false).await
}
