use super::require_admin;
use crate::models::federation_peers::{valid_prefix, Observation, Outcome, PeerPage, PeerStatus};
use crate::server::{auth, db};
use chrono::{DateTime, Utc};
use diesel::{
    sql_query,
    sql_types::{BigInt, Integer, Nullable, Text, Timestamptz},
    QueryableByName,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::fullstack::FullstackContext;
use dioxus::prelude::ServerFnError;
use dioxus::server::axum::http::{header, HeaderValue};

const PAGE_SIZE: usize = 30;
// Only canonical server identifiers may leave the catalog, never a harvested
// display name or an address with credentials, path, query or fragment.
const AUTHORITY: &str = r"^([a-z0-9._-]*[a-z0-9_-]|\[[0-9a-f:]+\])(:[0-9]{1,5})?$";

pub(crate) async fn page(
    after: Option<&str>,
    query: Option<&str>,
) -> Result<PeerPage, ServerFnError> {
    if let Some(context) = FullstackContext::current() {
        context.add_response_header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    }
    require_admin().await?;
    let after = after.unwrap_or_default();
    let query = query.unwrap_or_default().trim();
    if !valid_prefix(after) || !valid_prefix(query) {
        return Err(auth::error(
            400,
            "서버 이름이나 페이지 위치가 올바르지 않습니다.",
        ));
    }
    let mut conn = db::connection().await?;
    load_page(&mut conn, after, &query.to_ascii_lowercase()).await
}

#[derive(QueryableByName)]
struct Row {
    #[diesel(sql_type = Text)]
    authority: String,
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
    after: &str,
    query: &str,
) -> Result<PeerPage, ServerFnError> {
    // Each source yields at most one page plus a lookahead authority. Joining
    // observations after pagination keeps both directions together on a page.
    #[expect(clippy::disallowed_methods, reason = "per-source keysets feed a limited UNION and observation join in one snapshot; all parameters are bound")]
    let rows = sql_query(r#"
        WITH candidates AS (
            SELECT authority
            FROM (
                (SELECT host AS authority FROM federation_site_profiles
                 WHERE host > $1 AND starts_with(host, $2)
                   AND octet_length(host) <= $4 AND host ~ $5
                 ORDER BY host LIMIT $3)
                UNION ALL
                (SELECT DISTINCT authority FROM federation_peer_traffic
                 WHERE authority > $1 AND starts_with(authority, $2)
                   AND octet_length(authority) <= $4 AND authority ~ $5
                   AND last_attempt_at >= now() - interval '7 days'
                 ORDER BY authority LIMIT $3)
            ) AS known
            GROUP BY authority
            ORDER BY authority
            LIMIT $3
        )
        SELECT candidate.authority, traffic.direction,
               coalesce(traffic.success_count, 0) AS success_count,
               coalesce(traffic.temporary_count, 0) AS temporary_count,
               coalesce(traffic.rejected_count, 0) AS rejected_count,
               traffic.last_attempt_at, traffic.last_success_at, traffic.last_result, traffic.last_status,
               CASE WHEN traffic.direction = 'send' AND traffic.resend_not_before > now()
                    THEN traffic.resend_not_before END AS next_outbound_retry_at
        FROM candidates AS candidate
        LEFT JOIN federation_peer_traffic AS traffic
          ON traffic.authority = candidate.authority
         AND traffic.last_attempt_at >= now() - interval '7 days'
        ORDER BY candidate.authority, traffic.direction
    "#)
    .bind::<Text, _>(after)
    .bind::<Text, _>(query)
    .bind::<BigInt, _>(PAGE_SIZE as i64 + 1)
    .bind::<Integer, _>(crate::models::federation_peers::MAX_AUTHORITY_BYTES as i32)
    .bind::<Text, _>(AUTHORITY)
    .load::<Row>(conn)
    .await
    .map_err(db::internal)?;

    let mut items: Vec<PeerStatus> = Vec::with_capacity(rows.len().min(PAGE_SIZE));
    let mut next_after = None;
    for row in rows {
        if items
            .last()
            .is_none_or(|peer| peer.authority != row.authority)
        {
            if items.len() == PAGE_SIZE {
                next_after = items.last().map(|peer| peer.authority.clone());
                break;
            }
            items.push(PeerStatus {
                authority: row.authority,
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
