use crate::server::schema::{
    federation_parent_lookup_pace as pace, federation_parent_lookups as jobs,
};
use chrono::{DateTime, Utc};
use diesel::{
    dsl::{exists, now},
    prelude::*,
    sql_types::Timestamptz,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use std::time::Duration;
use tokio::time::Instant;

pub(super) const MIN_GROUP_INTERVAL: Duration = Duration::from_secs(5);
const GROUP_SECONDS: i64 = MIN_GROUP_INTERVAL.as_secs() as i64;
const GROUP_TIMEOUT: Duration = Duration::from_secs(25);
const LEASE_SECONDS: i64 = 30;
const MAX_ATTEMPTS: i32 = 3;
const QUEUE_CAPACITY: i64 = 1024;

diesel::define_sql_function! { fn clock_timestamp() -> Timestamptz; }

pub(super) struct Job {
    pub(super) child_id: String,
    pub(super) parent_uri: String,
    pub(super) deadline: Instant,
    attempt_count: i32,
    lease_until: DateTime<Utc>,
}

pub(super) async fn enqueue(
    conn: &mut AsyncPgConnection,
    child_id: &str,
    parent_uri: &str,
) -> QueryResult<()> {
    // Admission is best-effort without locking unrelated inbox transactions. Concurrent
    // inserts can overshoot this soft cap; the DB expiry also bounds each row's lifetime.
    let unavailable = diesel::select(
        exists(jobs::table.find(parent_uri)).or(exists(
            jobs::table
                .select(jobs::parent_uri)
                .offset(QUEUE_CAPACITY - 1),
        )),
    )
    .get_result::<bool>(conn)
    .await?;
    if unavailable {
        return Ok(());
    }

    diesel::insert_into(jobs::table)
        .values((jobs::parent_uri.eq(parent_uri), jobs::child_id.eq(child_id)))
        .on_conflict_do_nothing()
        .execute(conn)
        .await?;
    Ok(())
}

fn retry_at(after: DateTime<Utc>, attempt: i32) -> Option<DateTime<Utc>> {
    let delay = match attempt {
        1 => 15,
        2 => 60,
        _ => return None,
    };
    Some(after + chrono::Duration::seconds(delay))
}

pub(super) async fn claim(conn: &mut AsyncPgConnection) -> QueryResult<Option<Job>> {
    let due = jobs::table.filter(jobs::next_attempt_at.le(now).or(jobs::expires_at.le(now)));
    if !diesel::select(exists(due)).get_result::<bool>(conn).await? {
        return Ok(None);
    }

    let deadline = Instant::now() + GROUP_TIMEOUT;
    conn.transaction(async move |conn| {
        let slot = pace::table
            .find(true)
            .filter(pace::next_claim_at.le(clock_timestamp()))
            .select(pace::singleton)
            .for_update()
            .skip_locked()
            .first::<bool>(conn)
            .await
            .optional()?;
        if slot.is_none() {
            return Ok(None);
        }

        let claimed_at = diesel::select(clock_timestamp())
            .get_result::<DateTime<Utc>>(conn)
            .await?;
        diesel::delete(jobs::table.filter(jobs::expires_at.le(claimed_at)))
            .execute(conn)
            .await?;
        let lease_until = claimed_at + chrono::Duration::seconds(LEASE_SECONDS);
        let candidate = jobs::table
            .filter(jobs::next_attempt_at.le(claimed_at))
            .filter(jobs::expires_at.gt(lease_until))
            .filter(jobs::attempt_count.lt(MAX_ATTEMPTS))
            .order((jobs::next_attempt_at, jobs::parent_uri))
            .select((jobs::child_id, jobs::parent_uri, jobs::attempt_count))
            .first::<(String, String, i32)>(conn)
            .await
            .optional()?;

        let job = if let Some((child_id, parent_uri, previous_attempts)) = candidate {
            let attempt_count = previous_attempts + 1;
            diesel::update(jobs::table.find(&parent_uri))
                .set((
                    jobs::attempt_count.eq(attempt_count),
                    jobs::lease_until.eq(lease_until),
                    jobs::next_attempt_at.eq(retry_at(lease_until, attempt_count)),
                ))
                .execute(conn)
                .await?;
            Some(Job {
                child_id,
                parent_uri,
                deadline,
                attempt_count,
                lease_until,
            })
        } else {
            None
        };

        // Leave a gap after the full lease even if the worker crashes.
        let blocked_until = job.as_ref().map_or(claimed_at, |job| job.lease_until);
        diesel::update(pace::table.find(true))
            .set(pace::next_claim_at.eq(blocked_until + chrono::Duration::seconds(GROUP_SECONDS)))
            .execute(conn)
            .await?;
        Ok(job)
    })
    .await
}

pub(super) async fn finish(
    conn: &mut AsyncPgConnection,
    job: &Job,
    retry: bool,
) -> QueryResult<()> {
    conn.transaction(async |conn| {
        let spacing = chrono::Duration::seconds(GROUP_SECONDS);
        let fence = job.lease_until + spacing;
        let finished_at = diesel::select(clock_timestamp())
            .get_result::<DateTime<Utc>>(conn)
            .await?;
        let released = diesel::update(
            pace::table
                .find(true)
                .filter(pace::next_claim_at.eq(fence))
                .filter(clock_timestamp().lt(job.lease_until)),
        )
        .set(pace::next_claim_at.eq(finished_at + spacing))
        .execute(conn)
        .await?;
        if released == 0 {
            return Ok(());
        }

        let next_attempt = if retry {
            retry_at(finished_at, job.attempt_count)
        } else {
            None
        };
        diesel::update(
            jobs::table
                .find(&job.parent_uri)
                .filter(jobs::lease_until.eq(job.lease_until)),
        )
        .set((
            jobs::lease_until.eq(None::<DateTime<Utc>>),
            jobs::next_attempt_at.eq(next_attempt),
        ))
        .execute(conn)
        .await?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        db,
        schema::{
            accounts, federation_actors, federation_objects, federation_pending_replies, notes,
        },
    };
    use diesel_async::SimpleAsyncConnection;
    use serde_json::json;
    use url::Url;

    const FIRST: &str = "https://queue.invalid/parent/first";
    const SECOND: &str = "https://queue.invalid/parent/second";

    #[tokio::test]
    #[ignore = "requires a fresh isolated loopback NYATILAKE_TEST_DATABASE_URL; run alone"]
    async fn parent_queue_seeds_deduplicates_and_paces_across_connections() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let url = Url::parse(&database).unwrap();
        assert!(
            matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                && url.path().contains("_test"),
            "use a disposable, local test database"
        );
        db::migrate(database.clone(), None).await.unwrap();
        check_legacy_seed(&database).await;

        let mut a = AsyncPgConnection::establish(&database).await.unwrap();
        let mut b = AsyncPgConnection::establish(&database).await.unwrap();
        assert!(
            !diesel::select(exists(jobs::table.select(jobs::parent_uri)))
                .get_result::<bool>(&mut a)
                .await
                .unwrap()
        );
        open_gate(&mut a).await;
        enqueue(&mut a, "one", FIRST).await.unwrap();
        enqueue(&mut b, "duplicate", FIRST).await.unwrap();
        enqueue(&mut a, "two", SECOND).await.unwrap();

        let (left, right) = tokio::join!(claim(&mut a), claim(&mut b));
        let first = match (left.unwrap(), right.unwrap()) {
            (Some(job), None) | (None, Some(job)) => job,
            _ => panic!("one worker must claim the first request group"),
        };
        assert_eq!(
            (first.parent_uri.as_str(), first.child_id.as_str()),
            (FIRST, "one")
        );
        assert!(claim(&mut b).await.unwrap().is_none());
        let crash_retry = jobs::table
            .find(FIRST)
            .select(jobs::next_attempt_at)
            .first::<Option<DateTime<Utc>>>(&mut a)
            .await
            .unwrap();
        assert!(crash_retry.is_some_and(|ready| ready > first.lease_until));

        // Model a lost worker and the passage of the lease/backoff without sleeping.
        diesel::update(jobs::table.find(FIRST))
            .set(jobs::lease_until.eq(first.lease_until - chrono::Duration::days(2)))
            .execute(&mut a)
            .await
            .unwrap();
        make_first_due(&mut a).await;
        open_gate(&mut a).await;
        let second_attempt = claim(&mut b).await.unwrap().unwrap();
        assert_eq!(
            (
                second_attempt.parent_uri.as_str(),
                second_attempt.attempt_count
            ),
            (FIRST, 2)
        );
        finish(&mut a, &first, false).await.unwrap();
        let leased_until = jobs::table
            .find(FIRST)
            .select(jobs::lease_until)
            .first::<Option<DateTime<Utc>>>(&mut a)
            .await
            .unwrap();
        assert_eq!(leased_until, Some(second_attempt.lease_until));

        let finishing_at = diesel::select(clock_timestamp())
            .get_result::<DateTime<Utc>>(&mut a)
            .await
            .unwrap();
        finish(&mut b, &second_attempt, true).await.unwrap();
        let next_group = pace::table
            .find(true)
            .select(pace::next_claim_at)
            .first::<DateTime<Utc>>(&mut a)
            .await
            .unwrap();
        assert!(next_group >= finishing_at + chrono::Duration::seconds(5));

        enqueue(&mut a, "other-child", FIRST).await.unwrap();
        assert!(
            claim(&mut a).await.unwrap().is_none(),
            "finish must leave a five-second gap"
        );
        open_gate(&mut a).await;
        let other = claim(&mut a).await.unwrap().unwrap();
        assert_eq!(
            other.parent_uri, SECOND,
            "a duplicate must not bypass backoff"
        );
        finish(&mut a, &other, false).await.unwrap();

        make_first_due(&mut a).await;
        open_gate(&mut a).await;
        let last = claim(&mut b).await.unwrap().unwrap();
        assert_eq!((last.child_id.as_str(), last.attempt_count), ("one", 3));
        finish(&mut b, &last, true).await.unwrap();
        enqueue(&mut a, "after-exhaustion", FIRST).await.unwrap();
        open_gate(&mut a).await;
        assert!(
            claim(&mut a).await.unwrap().is_none(),
            "the attempt budget is exhausted"
        );

        diesel::update(jobs::table.filter(jobs::parent_uri.eq_any([FIRST, SECOND])))
            .set(jobs::expires_at.eq(finishing_at - chrono::Duration::seconds(1)))
            .execute(&mut a)
            .await
            .unwrap();
        open_gate(&mut a).await;
        assert!(claim(&mut b).await.unwrap().is_none());
        assert!(
            !diesel::select(exists(jobs::table.select(jobs::parent_uri)))
                .get_result::<bool>(&mut a)
                .await
                .unwrap()
        );
    }

    async fn open_gate(conn: &mut AsyncPgConnection) {
        diesel::update(pace::table.find(true))
            .set(pace::next_claim_at.eq(clock_timestamp()))
            .execute(conn)
            .await
            .unwrap();
    }

    async fn make_first_due(conn: &mut AsyncPgConnection) {
        diesel::update(jobs::table.find(FIRST))
            .set(jobs::next_attempt_at.eq(DateTime::<Utc>::UNIX_EPOCH))
            .execute(conn)
            .await
            .unwrap();
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "test the exact transactional migration against pre-existing data"
    )]
    async fn check_legacy_seed(database: &str) {
        const OWNER: &str = "queue-owner";
        const ACTOR: &str = "https://queue.invalid/actor";
        const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
        let mut conn = AsyncPgConnection::establish(database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        conn.batch_execute(include_str!(
            "../../../../migrations/2026-12-14-000001_parent_lookups/down.sql"
        ))
        .await
        .unwrap();

        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq(OWNER),
                accounts::username.eq(OWNER),
                accounts::display_name.eq(OWNER),
                accounts::password_hash.eq("!"),
                accounts::host.eq("queue.invalid"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_actors::table)
            .values((
                federation_actors::account_id.eq(OWNER),
                federation_actors::actor_uri.eq(ACTOR),
                federation_actors::inbox_uri.eq("https://queue.invalid/inbox"),
                federation_actors::public_key_id.eq("https://queue.invalid/actor#key"),
                federation_actors::public_key.eq("fixture key"),
                federation_actors::raw_json.eq(json!({"id": ACTOR})),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        for (child, parent) in [("renoted", FIRST), ("only-a-parent", SECOND)] {
            insert_note(&mut conn, child, OWNER, true, None).await;
            let uri = format!("https://queue.invalid/notes/{child}");
            diesel::insert_into(federation_objects::table)
                .values((
                    federation_objects::object_uri.eq(&uri),
                    federation_objects::note_id.eq(child),
                    federation_objects::actor_id.eq(OWNER),
                    federation_objects::raw_json.eq(json!({
                        "id": uri, "type": "Note", "attributedTo": ACTOR, "to": [PUBLIC], "inReplyTo": parent
                    })),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
            diesel::insert_into(federation_pending_replies::table)
                .values((
                    federation_pending_replies::note_id.eq(child),
                    federation_pending_replies::parent_uri.eq(parent),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        insert_note(&mut conn, "live-renote", OWNER, false, Some("renoted")).await;
        conn.batch_execute(include_str!(
            "../../../../migrations/2026-12-14-000001_parent_lookups/up.sql"
        ))
        .await
        .unwrap();
        let seeded = jobs::table
            .select((jobs::child_id, jobs::parent_uri))
            .load::<(String, String)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(seeded, [("renoted".to_owned(), FIRST.to_owned())]);
    }

    async fn insert_note(
        conn: &mut AsyncPgConnection,
        id: &str,
        owner: &str,
        reference_only: bool,
        renote_of: Option<&str>,
    ) {
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(id),
                notes::request_id.eq(id),
                notes::author_id.eq(owner),
                notes::audience_id.eq(owner),
                notes::visibility.eq("public"),
                notes::text.eq(""),
                notes::local_author.eq(false),
                notes::reference_only.eq(reference_only),
                notes::pure_renote.eq(renote_of.is_some()),
                notes::renote_of.eq(renote_of),
            ))
            .execute(conn)
            .await
            .unwrap();
    }
}
