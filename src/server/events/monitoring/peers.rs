use crate::models::federation_peers::{
    valid_prefix, Observation, Outcome, PeerPage, PeerStatus, MAX_AUTHORITY_BYTES,
};
use crate::server::auth::request::Admin;
use crate::server::{auth, db};
use chrono::{DateTime, Utc};
use diesel::{
    pg::data_types::PgInterval,
    sql_query,
    sql_types::{BigInt, Bool, Integer, Interval, Nullable, Text, Timestamptz},
    QueryableByName,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde::{Deserialize, Serialize};

const PAGE_SIZE: usize = 30;
const TRAFFIC_RETENTION_DAYS: i32 = 7;
const AUTHORITY: &str = r"^([a-z0-9._-]*[a-z0-9_-]|\[[0-9a-f:]+\])(:[0-9]{1,5})?$";

pub(crate) async fn page(
    _admin: Admin,
    after: Option<&str>,
    query: Option<&str>,
    filter: Option<&str>,
    sort: Option<&str>,
) -> Result<PeerPage, ServerFnError> {
    let mut conn = db::connection().await?;
    load_page(
        &mut conn,
        after,
        query.unwrap_or_default().trim(),
        filter,
        sort,
    )
    .await
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    authority: String,
    priority: i32,
    activity: Option<DateTime<Utc>>,
}

#[derive(QueryableByName)]
struct Row {
    #[diesel(sql_type = Text)]
    authority: String,
    #[diesel(sql_type = Bool)]
    closed: bool,
    #[diesel(sql_type = Integer)]
    priority: i32,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    activity: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Text>)]
    direction: Option<String>,
    #[diesel(sql_type = BigInt)]
    success_count: i64,
    #[diesel(sql_type = BigInt)]
    temporary_count: i64,
    #[diesel(sql_type = BigInt)]
    rejected_count: i64,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    last_attempt_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    last_success_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Text>)]
    last_result: Option<String>,
    #[diesel(sql_type = Nullable<Integer>)]
    last_status: Option<i32>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    next_outbound_retry_at: Option<DateTime<Utc>>,
}

async fn load_page(
    conn: &mut AsyncPgConnection,
    after: Option<&str>,
    query: &str,
    filter: Option<&str>,
    sort: Option<&str>,
) -> Result<PeerPage, ServerFnError> {
    let invalid = || auth::error(400, "서버 주소, 필터 또는 페이지 위치가 올바르지 않습니다.");
    let cursor = match after {
        Some(value) if value.len() <= MAX_AUTHORITY_BYTES + 100 => {
            let cursor: Cursor = serde_json::from_str(value).map_err(|_| invalid())?;
            if cursor.authority.is_empty()
                || !valid_prefix(&cursor.authority)
                || !(0..=1).contains(&cursor.priority)
            {
                return Err(invalid());
            }
            Some(cursor)
        }
        Some(_) => return Err(invalid()),
        None => None,
    };
    let filter = match filter {
        Some("problems") => 1,
        Some("successful") => 2,
        Some("unobserved") => 3,
        Some("closed") => 4,
        Some("all") | None => 0,
        _ => return Err(invalid()),
    };
    let sort = match sort {
        Some("recent") => 1,
        Some("address") => 2,
        Some("problems") | None => 0,
        _ => return Err(invalid()),
    };
    if !valid_prefix(query) {
        return Err(invalid());
    }

    #[expect(clippy::disallowed_methods, reason = "combine ranked activity with a limited catalog keyset, then fetch both directions at once; all parameters are bound")]
    let rows = sql_query(r#"
        WITH seen AS (
            SELECT authority, max(last_attempt_at) AS latest,
                   max(last_attempt_at) FILTER (WHERE last_result <> 'success') AS problem_at
            FROM federation_peer_traffic
            WHERE $7 <> 3 AND starts_with(authority, $2) AND last_attempt_at >= now() - $6
            GROUP BY authority
        ), ranked AS (
            SELECT authority, CASE WHEN $8 = 0 AND problem_at IS NOT NULL THEN 0 ELSE 1 END AS priority,
                   CASE WHEN $8 = 0 THEN coalesce(problem_at, latest) WHEN $8 = 1 THEN latest END AS activity
            FROM seen WHERE $7 = 0 OR ($7 = 1 AND problem_at IS NOT NULL) OR ($7 = 2 AND problem_at IS NULL)
                OR ($7 = 4 AND EXISTS (SELECT FROM federation_retired_peers p WHERE p.authority = seen.authority))
        ), candidates AS (
            (SELECT authority, priority, activity FROM ranked
             WHERE $1 = '' OR priority > $9 OR (priority = $9 AND (
                    ($10 IS NOT NULL AND (activity < $10 OR activity IS NULL))
                    OR (activity IS NOT DISTINCT FROM $10 AND authority > $1)))
             ORDER BY priority, activity DESC NULLS LAST, authority LIMIT $3)
            UNION ALL
            (SELECT host AS authority, 1 AS priority, NULL::timestamptz AS activity
             FROM federation_site_profiles AS site
             WHERE $7 IN (0, 3) AND starts_with(host, $2) AND octet_length(host) <= $4 AND host ~ $5
                 AND ($1 = '' OR $9 = 0 OR $10 IS NOT NULL OR host > $1)
                 AND NOT EXISTS (SELECT FROM federation_peer_traffic AS traffic
                     WHERE traffic.authority = site.host AND last_attempt_at >= now() - $6)
             ORDER BY host LIMIT $3)
            UNION ALL
            (SELECT authority, 1 AS priority, NULL::timestamptz AS activity
             FROM federation_retired_peers p
             WHERE $7 IN (0, 3, 4) AND starts_with(authority, $2)
                 AND ($1 = '' OR $9 = 0 OR $10 IS NOT NULL OR authority > $1)
                 AND ($7 = 4 OR NOT EXISTS (SELECT FROM federation_site_profiles WHERE host = p.authority))
                 AND NOT EXISTS (SELECT FROM federation_peer_traffic AS traffic
                     WHERE traffic.authority = p.authority AND last_attempt_at >= now() - $6)
             ORDER BY authority LIMIT $3)
            ORDER BY priority, activity DESC NULLS LAST, authority LIMIT $3
        )
        SELECT candidate.authority, candidate.priority, candidate.activity, traffic.direction,
               stopped.authority IS NOT NULL AS closed,
               coalesce(traffic.success_count, 0) AS success_count,
               coalesce(traffic.temporary_count, 0) AS temporary_count,
               coalesce(traffic.rejected_count, 0) AS rejected_count,
               traffic.last_attempt_at, traffic.last_success_at, traffic.last_result, traffic.last_status,
               CASE WHEN traffic.direction = 'send' AND traffic.resend_not_before > now()
                    THEN traffic.resend_not_before END AS next_outbound_retry_at
        FROM candidates AS candidate
        LEFT JOIN federation_retired_peers stopped ON stopped.authority = candidate.authority
        LEFT JOIN federation_peer_traffic AS traffic
          ON traffic.authority = candidate.authority AND traffic.last_attempt_at >= now() - $6
        ORDER BY candidate.priority, candidate.activity DESC NULLS LAST, candidate.authority, traffic.direction
    "#)
    .bind::<Text, _>(cursor.as_ref().map_or("", |c| c.authority.as_str()))
    .bind::<Text, _>(query.to_ascii_lowercase())
    .bind::<BigInt, _>(PAGE_SIZE as i64 + 1)
    .bind::<Integer, _>(MAX_AUTHORITY_BYTES as i32)
    .bind::<Text, _>(AUTHORITY)
    .bind::<Interval, _>(PgInterval::from_days(TRAFFIC_RETENTION_DAYS))
    .bind::<Integer, _>(filter)
    .bind::<Integer, _>(sort)
    .bind::<Integer, _>(cursor.as_ref().map_or(1, |c| c.priority))
    .bind::<Nullable<Timestamptz>, _>(cursor.as_ref().and_then(|c| c.activity))
    .load::<Row>(conn)
    .await
    .map_err(db::internal)?;

    let mut items: Vec<PeerStatus> = Vec::with_capacity(rows.len().min(PAGE_SIZE));
    let mut last_rank = (1, None);
    let mut next_after = None;
    for row in rows {
        if items
            .last()
            .is_none_or(|peer| peer.authority != row.authority)
        {
            if items.len() == PAGE_SIZE {
                next_after = items
                    .last()
                    .map(|last| Cursor {
                        authority: last.authority.clone(),
                        priority: last_rank.0,
                        activity: last_rank.1,
                    })
                    .map(|cursor| serde_json::to_string(&cursor))
                    .transpose()
                    .map_err(db::internal)?;
                break;
            }
            last_rank = (row.priority, row.activity);
            items.push(PeerStatus {
                authority: row.authority,
                closed: row.closed,
                outbound: None,
                inbound: None,
                next_outbound_retry_at: None,
            });
        }

        let peer = items
            .last_mut()
            .expect("authority precedes its observations");
        let Some(direction) = row.direction.as_deref() else {
            continue;
        };
        let last_result = match row.last_result.as_deref() {
            Some("success") => Outcome::Success,
            Some("temporary") => Outcome::Temporary,
            Some("rejected") => Outcome::Rejected,
            _ => return Err(db::internal("invalid peer observation outcome")),
        };
        let observation = Observation {
            success_count: row.success_count,
            temporary_count: row.temporary_count,
            rejected_count: row.rejected_count,
            last_attempt_at: row
                .last_attempt_at
                .ok_or_else(|| db::internal("peer observation time missing"))?,
            last_success_at: row.last_success_at,
            last_result,
            last_status: row.last_status,
        };
        match direction {
            "send" => {
                peer.outbound = Some(observation);
                peer.next_outbound_retry_at = row.next_outbound_retry_at;
            }
            "receive" => peer.inbound = Some(observation),
            _ => return Err(db::internal("invalid peer observation direction")),
        }
    }
    Ok(PeerPage { items, next_after })
}

#[cfg(test)]
mod tests;
