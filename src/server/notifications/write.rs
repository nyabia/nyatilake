use crate::server::{
    accounts::UserRow,
    auth,
    db::{self, TransactionError},
    outbox::{emit_event, ensure_outbox_budget},
    relationships::follows::relationship_blocked,
    schema::{accounts, mutes, notes, notifications as notices, renote_mutes},
};
use chrono::{DateTime, Utc};
use diesel::{dsl::exists, prelude::*, sql_types::Bool};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;
use uuid::Uuid;

pub(crate) async fn welcome_follower(
    conn: &mut AsyncPgConnection,
    follower: &str,
    author: &str,
) -> Result<(), ServerFnError> {
    let props: serde_json::Value = accounts::table
        .find(author)
        .select(accounts::extension_properties)
        .first(conn)
        .await
        .map_err(db::internal)?;
    if let Some(message) = props
        .get(crate::models::account::FOLLOW_WELCOME)
        .and_then(crate::models::account::follow_welcome)
    {
        notify(conn, follower, author, "follow_welcome", None, message).await?;
    }
    Ok(())
}

pub(crate) async fn notify(
    conn: &mut AsyncPgConnection,
    recipient: &str,
    actor: &str,
    kind: &str,
    note: Option<&str>,
    detail: &str,
) -> Result<(), ServerFnError> {
    if recipient == actor {
        return Ok(());
    }

    let eligible = accounts::table
        .find(recipient)
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .select(accounts::id)
        .first::<String>(conn)
        .await
        .optional()
        .map_err(db::internal)?;
    if eligible.is_none() || relationship_blocked(conn, recipient, actor).await? {
        return Ok(());
    }
    let muted = exists(mutes::table.find((recipient, actor)));
    let renote_muted = exists(renote_mutes::table.find((recipient, actor)));
    if diesel::select(muted.or(renote_muted.and((kind == "renote").into_sql::<Bool>())))
        .get_result::<bool>(conn)
        .await
        .map_err(db::internal)?
    {
        return Ok(());
    }

    let insert = diesel::insert_into(notices::table)
        .values((
            notices::id.eq(Uuid::now_v7().to_string()),
            notices::account_id.eq(recipient),
            notices::actor_id.eq(actor),
            notices::kind.eq(kind),
            notices::note_id.eq(note),
            notices::detail.eq(detail),
        ))
        .on_conflict((
            notices::account_id,
            notices::actor_id,
            notices::kind,
            notices::note_id,
        ));
    let notification_id = if kind == "renote" {
        // Distinct remote Announce IDs for the same actor and target share
        // one notice. They must not mark that notice unread again.
        insert
            .do_nothing()
            .returning(notices::id)
            .get_result::<String>(conn)
            .await
            .optional()
    } else {
        insert
            .do_update()
            .set((
                notices::detail.eq(detail),
                notices::read_at.eq(None::<DateTime<Utc>>),
            ))
            .returning(notices::id)
            .get_result::<String>(conn)
            .await
            .map(Some)
    }
    .map_err(db::internal)?;
    if let Some(id) = notification_id {
        notice_changed(conn, recipient, actor, &id).await?;
    }
    Ok(())
}

async fn notice_changed(
    conn: &mut AsyncPgConnection,
    recipient: &str,
    actor: &str,
    notification_id: &str,
) -> Result<(), ServerFnError> {
    emit_event(
        conn,
        "notification.changed",
        notification_id,
        1,
        json!({"account_id":recipient,"actor_id":actor,"notification_id":notification_id}),
    )
    .await
}

/// Called in the deletion transaction after tombstoning the share.
pub(crate) async fn retract_share_notice(
    conn: &mut AsyncPgConnection,
    share: &str,
    actor: &str,
    pure: bool,
    original: &str,
) -> Result<(), ServerFnError> {
    let (kind, subject) = if pure {
        // A peer can announce the same original under more than one AP ID.
        let still_shared = diesel::select(exists(
            notes::table
                .filter(notes::author_id.eq(actor))
                .filter(notes::renote_of.eq(original))
                .filter(notes::pure_renote)
                .filter(notes::deleted_at.is_null()),
        ))
        .get_result::<bool>(conn)
        .await
        .map_err(db::internal)?;
        if still_shared {
            return Ok(());
        }
        ("renote", original)
    } else {
        ("quote", share)
    };
    let removed = diesel::delete(
        notices::table
            .filter(
                notices::account_id.eq_any(notes::table.find(original).select(notes::author_id)),
            )
            .filter(notices::actor_id.eq(actor))
            .filter(notices::kind.eq(kind))
            .filter(notices::note_id.eq(subject)),
    )
    .returning((notices::account_id, notices::id))
    .get_result::<(String, String)>(conn)
    .await
    .optional()
    .map_err(db::internal)?;
    if let Some((recipient, id)) = removed {
        notice_changed(conn, &recipient, actor, &id).await?;
    }
    Ok(())
}

pub async fn read_notifications() -> Result<(), ServerFnError> {
    read_notifications_as(auth::mutation_user().await?).await
}

pub async fn read_notifications_as(user: UserRow) -> Result<(), ServerFnError> {
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), TransactionError, _>(async |conn| {
            ensure_outbox_budget(conn).await?;
            let changed = diesel::update(
                notices::table
                    .filter(notices::account_id.eq(&user.id))
                    .filter(notices::read_at.is_null()),
            )
            .set(notices::read_at.eq(Utc::now()))
            .execute(conn)
            .await
            .map_err(db::internal)?;
            if changed > 0 {
                emit_event(
                    conn,
                    "notifications.read",
                    &user.id,
                    1,
                    json!({"account_id":user.id}),
                )
                .await?;
            }
            Ok(())
        })
        .await
        .map_err(|e| e.0)
}
