use crate::models::monitoring::{QueueFailure, QueueFailurePage};
use crate::server::auth::request::Admin;
use crate::server::{auth, db, schema::federation_deliveries as f};
use chrono::{DateTime, TimeDelta, Utc};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use url::Url;

const PAGE_SIZE: i64 = 30;

/// Columns shared by the page and single-row reads. No payload, activity URI,
/// actor ID or signature leaves the database.
type FailureRow = (
    i64,
    i64,
    i32,
    String,
    Option<String>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<String>,
    bool,
);

pub(crate) async fn failures(
    _admin: Admin,
    before: Option<i64>,
) -> Result<QueueFailurePage, ServerFnError> {
    let mut conn = db::connection().await?;
    page(&mut conn, before).await
}

async fn page(
    conn: &mut AsyncPgConnection,
    before: Option<i64>,
) -> Result<QueueFailurePage, ServerFnError> {
    let rows = load(conn, before).await?;
    let has_more = rows.len() > PAGE_SIZE as usize;
    let now = Utc::now();
    let items: Vec<QueueFailure> = rows
        .into_iter()
        .take(PAGE_SIZE as usize)
        .map(|row| present(row, now))
        .collect();
    let next_before = has_more
        .then(|| items.last().map(|item| item.sequence))
        .flatten();
    Ok(QueueFailurePage { items, next_before })
}

/// Reads the current state even after a retry or successful delivery cleared
/// the failure marker.
pub(crate) async fn failure(_admin: Admin, sequence: i64) -> Result<QueueFailure, ServerFnError> {
    let mut conn = db::connection().await?;
    one(&mut conn, sequence).await
}

async fn one(conn: &mut AsyncPgConnection, sequence: i64) -> Result<QueueFailure, ServerFnError> {
    let row = single(conn, sequence)
        .await?
        .ok_or_else(|| auth::error(404, "발송 기록이 없거나 보관 기간이 지났습니다."))?;
    Ok(present(row, Utc::now()))
}

/// A terminal failure releases successors, so retry must check for any later intent in the lane.
macro_rules! failure_select {
    ($rows:ident, $newer:ident) => {
        $rows.select((
            $rows.field(f::sequence),
            $rows.field(f::dispatch_generation),
            $rows.field(f::attempt_count),
            $rows.field(f::inbox_uri),
            $rows.field(f::activity).retrieve_as_text("type").nullable(),
            $rows.field(f::delivered_at),
            $rows.field(f::failed_at),
            $rows.field(f::next_attempt_at),
            $rows.field(f::leased_until),
            $rows.field(f::dispatch_until),
            $rows.field(f::last_error),
            exists(
                $newer
                    .filter($newer.field(f::actor_id).eq($rows.field(f::actor_id)))
                    .filter($newer.field(f::inbox_uri).eq($rows.field(f::inbox_uri)))
                    .filter($newer.field(f::sequence).gt($rows.field(f::sequence)))
                    .select($newer.field(f::id)),
            ),
        ))
    };
}

async fn load(
    conn: &mut AsyncPgConnection,
    before: Option<i64>,
) -> Result<Vec<FailureRow>, ServerFnError> {
    let (rows, newer) = diesel::alias!(f as failure_row, f as newer_lane);
    // Sequence is unique and positive; "before" is exclusive.
    let floor = before.unwrap_or(i64::MAX);
    failure_select!(rows, newer)
        .filter(rows.field(f::delivered_at).is_null())
        .filter(rows.field(f::last_error).is_not_null())
        .filter(rows.field(f::sequence).lt(floor))
        .order(rows.field(f::sequence).desc())
        .limit(PAGE_SIZE + 1)
        .load::<FailureRow>(conn)
        .await
        .map_err(db::internal)
}

async fn single(
    conn: &mut AsyncPgConnection,
    sequence: i64,
) -> Result<Option<FailureRow>, ServerFnError> {
    let (rows, newer) = diesel::alias!(f as failure_row, f as newer_lane);
    failure_select!(rows, newer)
        .filter(rows.field(f::sequence).eq(sequence))
        .first::<FailureRow>(conn)
        .await
        .optional()
        .map_err(db::internal)
}

fn present(row: FailureRow, now: DateTime<Utc>) -> QueueFailure {
    let (
        sequence,
        generation,
        attempts,
        inbox,
        activity,
        delivered_at,
        failed_at,
        next_attempt_at,
        leased_until,
        dispatch_until,
        last_error,
        has_newer,
    ) = row;
    QueueFailure {
        sequence,
        generation,
        attempts,
        peer_host: peer_host(&inbox),
        activity_kind: activity_kind(activity.as_deref()),
        reason: safe_reason(last_error.as_deref()),
        state: state(
            delivered_at,
            failed_at,
            leased_until,
            last_error.as_deref(),
            now,
        ),
        failed_at,
        next_attempt_at: (delivered_at.is_none() && failed_at.is_none()).then_some(next_attempt_at),
        can_retry: can_retry(
            delivered_at,
            failed_at,
            leased_until,
            dispatch_until,
            last_error.as_deref(),
            has_newer,
            now,
        ),
    }
}

/// Mirrors the retry endpoint's eligibility without repeating its writes.
fn can_retry(
    delivered_at: Option<DateTime<Utc>>,
    failed_at: Option<DateTime<Utc>>,
    leased_until: Option<DateTime<Utc>>,
    dispatch_until: Option<DateTime<Utc>>,
    last_error: Option<&str>,
    has_newer: bool,
    now: DateTime<Utc>,
) -> bool {
    delivered_at.is_none()
        && last_error.is_some()
        && last_error != Some("recipient no longer permitted")
        && leased_until.is_none_or(|until| until < now)
        && dispatch_until.is_none_or(|until| until < now)
        && failed_at.is_none_or(|failed| failed > now - TimeDelta::days(7) && !has_newer)
}

fn state(
    delivered_at: Option<DateTime<Utc>>,
    failed_at: Option<DateTime<Utc>>,
    leased_until: Option<DateTime<Utc>>,
    last_error: Option<&str>,
    now: DateTime<Utc>,
) -> String {
    let token = if delivered_at.is_some() {
        "delivered"
    } else if last_error == Some("recipient no longer permitted") {
        "cancelled"
    } else if failed_at.is_some() {
        "failed"
    } else if leased_until.is_some_and(|until| until > now) {
        "leased"
    } else if last_error.is_some() {
        "retrying"
    } else {
        "queued"
    };
    token.to_owned()
}

/// Only hostnames; the inbox path, port and query stay server-side.
fn peer_host(inbox: &str) -> Option<String> {
    Url::parse(inbox)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
}

fn activity_kind(kind: Option<&str>) -> String {
    match kind {
        Some(
            kind @ ("Create" | "Update" | "Delete" | "Announce" | "Follow" | "Accept" | "Reject"
            | "Undo" | "Like" | "EmojiReact" | "Add" | "Remove"),
        ) => kind.to_owned(),
        _ => "Other".to_owned(),
    }
}

/// A recorded error is reduced to a fixed code; anything unrecognised never
/// leaks its raw text. An empty reason means no error is recorded.
fn safe_reason(error: Option<&str>) -> String {
    match error {
        None => String::new(),
        Some("delivery unavailable") => "delivery unavailable".to_owned(),
        Some("recipient no longer permitted") => "recipient no longer permitted".to_owned(),
        Some(error) if http_status(error).is_some() => error.to_owned(),
        Some(_) => "delivery error".to_owned(),
    }
}

fn http_status(error: &str) -> Option<u16> {
    let code = error.strip_prefix("HTTP ")?;
    (code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| code.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_never_echo_arbitrary_errors() {
        assert_eq!(safe_reason(None), "");
        assert_eq!(safe_reason(Some("HTTP 503")), "HTTP 503");
        assert_eq!(safe_reason(Some("HTTP 429")), "HTTP 429");
        assert_eq!(
            safe_reason(Some("delivery unavailable")),
            "delivery unavailable"
        );
        assert_eq!(
            safe_reason(Some("recipient no longer permitted")),
            "recipient no longer permitted"
        );
        assert_eq!(
            safe_reason(Some("connection refused by 10.0.0.2:443")),
            "delivery error"
        );
        assert_eq!(safe_reason(Some("HTTP 5000")), "delivery error");
        assert_eq!(safe_reason(Some("HTTP abc")), "delivery error");
    }

    #[test]
    fn unknown_activity_kinds_collapse() {
        assert_eq!(activity_kind(Some("Create")), "Create");
        assert_eq!(activity_kind(Some("EmojiReact")), "EmojiReact");
        assert_eq!(activity_kind(Some("Move")), "Other");
        assert_eq!(activity_kind(None), "Other");
    }

    #[test]
    fn peer_host_keeps_only_the_hostname() {
        assert_eq!(
            peer_host("https://peer.example/users/a/inbox"),
            Some("peer.example".to_owned())
        );
        assert_eq!(
            peer_host("https://peer.example:8443/inbox?x=1"),
            Some("peer.example".to_owned())
        );
        assert_eq!(peer_host("not a url"), None);
    }

    #[test]
    fn states_are_stable_tokens() {
        let now = Utc::now();
        assert_eq!(state(Some(now), None, None, None, now), "delivered");
        assert_eq!(
            state(
                None,
                Some(now),
                None,
                Some("recipient no longer permitted"),
                now
            ),
            "cancelled"
        );
        assert_eq!(
            state(None, Some(now), None, Some("HTTP 500"), now),
            "failed"
        );
        assert_eq!(
            state(
                None,
                None,
                Some(now + TimeDelta::minutes(1)),
                Some("HTTP 500"),
                now
            ),
            "leased"
        );
        assert_eq!(state(None, None, None, Some("HTTP 500"), now), "retrying");
        assert_eq!(state(None, None, None, None, now), "queued");
    }

    #[test]
    fn retry_eligibility_matches_the_endpoint() {
        let now = Utc::now();
        assert!(can_retry(
            None,
            Some(now),
            None,
            None,
            Some("HTTP 500"),
            false,
            now
        ));
        assert!(!can_retry(
            None,
            Some(now),
            None,
            None,
            Some("recipient no longer permitted"),
            false,
            now
        ));
        assert!(!can_retry(
            Some(now),
            Some(now),
            None,
            None,
            Some("HTTP 500"),
            false,
            now
        ));
        assert!(!can_retry(
            None,
            Some(now),
            Some(now + TimeDelta::minutes(1)),
            None,
            Some("HTTP 500"),
            false,
            now
        ));
        assert!(!can_retry(
            None,
            Some(now),
            None,
            Some(now + TimeDelta::seconds(30)),
            Some("HTTP 500"),
            false,
            now
        ));
        assert!(!can_retry(
            None,
            Some(now),
            None,
            None,
            Some("HTTP 500"),
            true,
            now
        ));
        assert!(!can_retry(
            None,
            Some(now - TimeDelta::days(8)),
            None,
            None,
            Some("HTTP 500"),
            false,
            now
        ));
        assert!(!can_retry(None, None, None, None, None, false, now));
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn page_is_keyset_ordered_and_hides_payload_and_uris() {
        use crate::server::{
            db,
            schema::{accounts, federation_deliveries as d},
        };
        use diesel_async::{AsyncConnection, AsyncPgConnection};

        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq("failure_actor"),
                accounts::username.eq("failure_actor"),
                accounts::display_name.eq("Actor"),
                accounts::password_hash.eq("!"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let now = Utc::now();
        let mut sequences = Vec::new();
        for (id, inbox, error, failed) in [
            (
                "older",
                "https://old.example:8443/users/a/inbox?x=1",
                "HTTP 500",
                Some(now),
            ),
            (
                "cancelled",
                "https://gone.example/inbox",
                "recipient no longer permitted",
                Some(now),
            ),
            (
                "retryable",
                "https://peer.example/inbox",
                "connection refused by 10.0.0.2",
                Some(now),
            ),
            ("later", "https://peer.example/inbox", "HTTP 502", None),
        ] {
            let seq = diesel::insert_into(d::table)
                .values((
                    d::id.eq(id),
                    d::actor_id.eq("failure_actor"),
                    d::inbox_uri.eq(inbox),
                    d::activity_uri.eq(id),
                    d::activity
                        .eq(serde_json::json!({"type": "Create", "object": {"content": "x"}})),
                    d::last_error.eq(error),
                    d::failed_at.eq(failed),
                    d::attempt_count.eq(2),
                ))
                .returning(d::sequence)
                .get_result::<i64>(&mut conn)
                .await
                .unwrap();
            sequences.push(seq);
        }

        let first_page = page(&mut conn, None).await.unwrap();
        assert_eq!(
            first_page
                .items
                .iter()
                .take(4)
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![sequences[3], sequences[2], sequences[1], sequences[0]],
        );
        assert_eq!(first_page.items[0].state, "retrying");
        let older = &first_page.items[3];
        assert_eq!(older.peer_host.as_deref(), Some("old.example"));
        assert_eq!(older.activity_kind, "Create");
        assert_eq!(older.reason, "HTTP 500");
        assert_eq!(older.state, "failed");
        assert!(older.can_retry);

        let cancelled = &first_page.items[2];
        assert_eq!(cancelled.state, "cancelled");
        assert_eq!(cancelled.reason, "recipient no longer permitted");
        assert!(!cancelled.can_retry);

        // The later pending delivery to the same inbox blocks reordering.
        let blocked = &first_page.items[1];
        assert_eq!(blocked.state, "failed");
        assert_eq!(blocked.reason, "delivery error");
        assert!(!blocked.can_retry);

        let older_only = page(&mut conn, Some(sequences[1])).await.unwrap();
        assert_eq!(older_only.items[0].sequence, sequences[0]);

        // After a retry clears the marker, the live state is still readable.
        diesel::update(d::table.find("retryable"))
            .set((
                d::failed_at.eq(None::<DateTime<Utc>>),
                d::last_error.eq("HTTP 503"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let retrying = one(&mut conn, sequences[2]).await.unwrap();
        assert_eq!(retrying.state, "retrying");
        assert_eq!(retrying.reason, "HTTP 503");
        assert!(retrying.can_retry);

        assert!(matches!(
            one(&mut conn, i64::MAX).await,
            Err(ServerFnError::ServerError { code: 404, .. })
        ));
    }
}
