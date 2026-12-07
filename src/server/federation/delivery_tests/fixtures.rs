//! Synthetic rows for the delivery tests, all inserted with typed Diesel DSL.
//!
//! `federation_deliveries` and the related tables carry `NOT NULL` columns with
//! database defaults, so the fixtures spell out only the identity fields and let
//! PostgreSQL fill the rest. Relative timestamps always come from the database
//! clock (`diesel::dsl::now` plus a Diesel interval) so a test never depends on
//! the host clock matching the server's.
use diesel::{
    dsl::now, expression::IntoSql, pg::expression::extensions::IntervalDsl, prelude::*,
    sql_types::Timestamptz, NullableExpressionMethods,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::Value;

use crate::server::schema::{
    accounts, blocks, federation_actors, federation_deliveries, federation_follows,
    federation_receipts, follows, misskey_note_recipients, note_mentions, notes,
};

/// `now()` as `timestamptz`; the bare `now` expression is `timestamp`, so its
/// interval arithmetic cannot be bound to `timestamptz` columns.
fn now_tz() -> diesel::dsl::AsExprOf<diesel::dsl::now, Timestamptz> {
    now.into_sql::<Timestamptz>()
}

pub(super) async fn insert_account(
    conn: &mut AsyncPgConnection,
    id: &str,
    username: &str,
    display_name: &str,
    host: Option<&str>,
    is_suspended: bool,
) -> QueryResult<()> {
    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(id),
            accounts::username.eq(username),
            accounts::display_name.eq(display_name),
            accounts::password_hash.eq("!"),
            accounts::host.eq(host),
            accounts::is_suspended.eq(is_suspended),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn insert_actor(
    conn: &mut AsyncPgConnection,
    account_id: &str,
    actor_uri: &str,
    inbox_uri: &str,
    shared_inbox_uri: Option<&str>,
) -> QueryResult<()> {
    diesel::insert_into(federation_actors::table)
        .values((
            federation_actors::account_id.eq(account_id),
            federation_actors::actor_uri.eq(actor_uri),
            federation_actors::inbox_uri.eq(inbox_uri),
            federation_actors::shared_inbox_uri.eq(shared_inbox_uri),
            federation_actors::public_key_id.eq("unused-key"),
            federation_actors::public_key.eq("unused"),
            federation_actors::raw_json.eq(serde_json::json!({})),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn insert_accepted_follow(
    conn: &mut AsyncPgConnection,
    follower_id: &str,
    followee_id: &str,
    follow_uri: Option<&str>,
) -> QueryResult<()> {
    diesel::insert_into(federation_follows::table)
        .values((
            federation_follows::follower_id.eq(follower_id),
            federation_follows::followee_id.eq(followee_id),
            federation_follows::follow_uri.eq(follow_uri),
            federation_follows::state.eq("accepted"),
        ))
        .execute(conn)
        .await?;
    diesel::insert_into(follows::table)
        .values((
            follows::follower_id.eq(follower_id),
            follows::followee_id.eq(followee_id),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn delete_follow(
    conn: &mut AsyncPgConnection,
    follower_id: &str,
) -> QueryResult<()> {
    diesel::delete(
        federation_follows::table.filter(federation_follows::follower_id.eq(follower_id)),
    )
    .execute(conn)
    .await?;
    diesel::delete(follows::table.filter(follows::follower_id.eq(follower_id)))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn delete_followers(
    conn: &mut AsyncPgConnection,
    followee_id: &str,
    follower_ids: &[&str],
) -> QueryResult<()> {
    diesel::delete(
        follows::table
            .filter(follows::followee_id.eq(followee_id))
            .filter(follows::follower_id.eq_any(follower_ids)),
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub(super) async fn insert_block(
    conn: &mut AsyncPgConnection,
    blocker_id: &str,
    blocked_id: &str,
) -> QueryResult<()> {
    diesel::insert_into(blocks::table)
        .values((
            blocks::blocker_id.eq(blocker_id),
            blocks::blocked_id.eq(blocked_id),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn insert_delivery(
    conn: &mut AsyncPgConnection,
    id: &str,
    inbox_uri: &str,
    activity: Value,
) -> QueryResult<()> {
    diesel::insert_into(federation_deliveries::table)
        .values((
            federation_deliveries::id.eq(id),
            federation_deliveries::activity_uri.eq(id),
            federation_deliveries::actor_id.eq("sender"),
            federation_deliveries::inbox_uri.eq(inbox_uri),
            federation_deliveries::activity.eq(activity),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

/// A worker that committed a dispatch claim and died before publishing its token.
pub(super) async fn claim_dispatch_and_die(
    conn: &mut AsyncPgConnection,
    id: &str,
    generation: i64,
) -> QueryResult<()> {
    diesel::update(federation_deliveries::table.filter(federation_deliveries::id.eq(id)))
        .set((
            federation_deliveries::dispatch_generation.eq(generation),
            federation_deliveries::dispatch_until.eq((now_tz() + 120.seconds()).nullable()),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn expire_dispatch_lease(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> QueryResult<()> {
    diesel::update(federation_deliveries::table.filter(federation_deliveries::id.eq(id)))
        .set(federation_deliveries::dispatch_until.eq((now_tz() - 1.seconds()).nullable()))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn expire_execution_lease(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> QueryResult<()> {
    diesel::update(federation_deliveries::table.filter(federation_deliveries::id.eq(id)))
        .set(federation_deliveries::leased_until.eq((now_tz() - 1.seconds()).nullable()))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn set_next_attempt_now(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> QueryResult<()> {
    diesel::update(federation_deliveries::table.filter(federation_deliveries::id.eq(id)))
        .set(federation_deliveries::next_attempt_at.eq(now_tz() - 1.seconds()))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn set_attempt_count(
    conn: &mut AsyncPgConnection,
    id: &str,
    attempt_count: i32,
) -> QueryResult<()> {
    diesel::update(federation_deliveries::table.filter(federation_deliveries::id.eq(id)))
        .set(federation_deliveries::attempt_count.eq(attempt_count))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn fail_days_ago(
    conn: &mut AsyncPgConnection,
    id: &str,
    days: i32,
) -> QueryResult<()> {
    diesel::update(federation_deliveries::table.filter(federation_deliveries::id.eq(id)))
        .set(federation_deliveries::failed_at.eq((now_tz() - days.days()).nullable()))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn insert_receipt(
    conn: &mut AsyncPgConnection,
    activity_uri: &str,
    actor_id: &str,
    digest: &str,
    days_ago: i32,
) -> QueryResult<()> {
    diesel::insert_into(federation_receipts::table)
        .values((
            federation_receipts::activity_uri.eq(activity_uri),
            federation_receipts::actor_id.eq(actor_id),
            federation_receipts::digest.eq(digest),
            federation_receipts::received_at.eq(now_tz() - days_ago.days()),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn insert_note(
    conn: &mut AsyncPgConnection,
    id: &str,
    visibility: &str,
) -> QueryResult<()> {
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(id),
            notes::author_id.eq("sender"),
            notes::audience_id.eq("sender"),
            notes::text.eq("fanout"),
            notes::visibility.eq(visibility),
            notes::request_id.eq(id),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn insert_mentions(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    account_ids: &[&str],
) -> QueryResult<()> {
    let rows = account_ids
        .iter()
        .map(|account_id| {
            (
                note_mentions::note_id.eq(note_id),
                note_mentions::account_id.eq(*account_id),
            )
        })
        .collect::<Vec<_>>();
    diesel::insert_into(note_mentions::table)
        .values(rows)
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn insert_misskey_recipients(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    account_ids: &[&str],
) -> QueryResult<()> {
    let rows = account_ids
        .iter()
        .map(|account_id| {
            (
                misskey_note_recipients::note_id.eq(note_id),
                misskey_note_recipients::account_id.eq(*account_id),
            )
        })
        .collect::<Vec<_>>();
    diesel::insert_into(misskey_note_recipients::table)
        .values(rows)
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn advance_peer_clock(
    conn: &mut AsyncPgConnection,
    authority: &str,
) -> QueryResult<usize> {
    use crate::server::federation::peer::federation_peer_traffic as p;
    diesel::update(
        p::table
            .find((authority, "send"))
            .filter(p::resend_not_before.gt(now)),
    )
    .set(p::resend_not_before.eq((now_tz() - 1.seconds()).nullable()))
    .execute(conn)
    .await
}

pub(super) fn token(id: &str, generation: i64) -> super::super::Dispatch {
    super::super::Dispatch {
        id: id.into(),
        generation,
    }
}

pub(super) async fn deliveries_for_note(
    conn: &mut AsyncPgConnection,
    note_id: &str,
) -> QueryResult<Vec<(String, Value, bool)>> {
    federation_deliveries::table
        .filter(federation_deliveries::activity_uri.eq(note_id))
        .select((
            federation_deliveries::inbox_uri,
            federation_deliveries::activity,
            federation_deliveries::public_shared,
        ))
        .load::<(String, Value, bool)>(conn)
        .await
}

pub(super) async fn fanout_totals(conn: &mut AsyncPgConnection) -> QueryResult<(i64, i64, i64)> {
    federation_deliveries::table
        .filter(federation_deliveries::activity_uri.like("%/fanout-%"))
        .select((
            diesel::dsl::count(federation_deliveries::delivered_at),
            diesel::dsl::count(federation_deliveries::failed_at),
            diesel::dsl::sum(federation_deliveries::attempt_count),
        ))
        .first::<(i64, i64, Option<i64>)>(conn)
        .await
        .map(|(delivered, failed, attempts)| (delivered, failed, attempts.unwrap_or(0)))
}
