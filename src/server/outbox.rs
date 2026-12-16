use super::{auth, db, schema::outbox};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use uuid::Uuid;

pub async fn ensure_outbox_budget(conn: &mut AsyncPgConnection) -> Result<(), ServerFnError> {
    // Only the row at the capacity boundary matters; no need to count the backlog.
    let full: bool = diesel::select(exists(
        outbox::table
            .filter(outbox::delivered_at.is_null())
            .select(outbox::id)
            .offset(super::config().outbox_limit - 1)
            .limit(1),
    ))
    .get_result(conn)
    .await
    .map_err(db::internal)?;
    if full {
        return Err(auth::error(
            503,
            "후속 처리가 밀려 있습니다. 잠시 후 다시 시도해 주세요.",
        ));
    }
    Ok(())
}

pub async fn emit_event(
    conn: &mut AsyncPgConnection,
    event_type: &str,
    object_id: &str,
    version: i64,
    payload: serde_json::Value,
) -> Result<(), ServerFnError> {
    diesel::insert_into(outbox::table)
        .values((
            outbox::id.eq(Uuid::now_v7().to_string()),
            outbox::event_type.eq(event_type),
            outbox::object_id.eq(object_id),
            outbox::object_version.eq(version),
            outbox::payload.eq(payload),
        ))
        .execute(conn)
        .await
        .map_err(db::internal)?;
    Ok(())
}
