use super::fetch::Metadata;
use crate::server::db;
use chrono::{Duration, Utc};
use diesel::{
    dsl::{exists, now},
    prelude::*,
    sql_types::{Array, Text},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use std::collections::{HashMap, HashSet};
use url::{Position, Url};

diesel::table! {
    link_cards (url) {
        url -> Text,
        title -> Nullable<Text>,
        description -> Text,
        thumbnail -> Nullable<Bytea>,
        expires_at -> Timestamptz,
    }
}

const CAPACITY: i64 = 1024;

pub(super) async fn reserve(conn: &mut AsyncPgConnection, url: &str) -> QueryResult<bool> {
    use link_cards as c;
    conn.transaction(async |conn| {
        // Serialize admission across replicas. Never hold the lock over a fetch.
        db::advisory_lock(conn, 0x4c494e4b43415244).await?;
        if diesel::select(exists(c::table.find(url).filter(c::expires_at.gt(now))))
            .get_result::<bool>(conn)
            .await?
        {
            return Ok(false);
        }
        diesel::delete(c::table.filter(c::expires_at.le(now)))
            .execute(conn)
            .await?;
        let oldest = c::table
            .order((c::expires_at.desc(), c::url.asc()))
            .offset(CAPACITY - 1)
            .select(c::url)
            .load::<String>(conn)
            .await?;
        if !oldest.is_empty() {
            diesel::delete(c::table.filter(c::url.eq_any(oldest)))
                .execute(conn)
                .await?;
        }
        diesel::insert_into(c::table)
            .values((
                c::url.eq(url),
                c::expires_at.eq(Utc::now() + Duration::minutes(10)),
            ))
            .execute(conn)
            .await?;
        Ok(true)
    })
    .await
}

pub(super) async fn save(
    conn: &mut AsyncPgConnection,
    url: &str,
    data: Metadata,
) -> QueryResult<()> {
    use link_cards as c;
    diesel::update(c::table.find(url).filter(c::expires_at.gt(now)))
        .set((
            c::title.eq(data.title),
            c::description.eq(data.description),
            c::thumbnail.eq(data.thumbnail),
            c::expires_at.eq(Utc::now() + Duration::hours(24)),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

pub(super) async fn load(
    conn: &mut AsyncPgConnection,
    urls: Vec<&str>,
) -> QueryResult<HashMap<String, Metadata>> {
    use link_cards as c;
    let rows = c::table
        .filter(c::url.eq_any(urls))
        .filter(c::title.is_not_null())
        .filter(c::expires_at.gt(now))
        .select((
            c::url,
            c::title.assume_not_null(),
            c::description,
            c::thumbnail,
        ))
        .load::<(String, String, String, Option<Vec<u8>>)>(conn)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(url, title, description, thumbnail)| {
            (
                url,
                Metadata {
                    title,
                    description,
                    thumbnail,
                },
            )
        })
        .collect())
}

pub(super) async fn allowed_hosts(
    conn: &mut AsyncPgConnection,
    candidates: &[(usize, Url)],
) -> QueryResult<HashSet<String>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        host: String,
    }
    let hosts: HashSet<_> = candidates
        .iter()
        .map(|(_, u)| &u[Position::BeforeHost..Position::AfterPort])
        .collect();
    #[expect(clippy::disallowed_methods, reason = "evaluate current moderation for one unnest batch, including offline provider matches")]
    let rows = diesel::sql_query("SELECT host FROM unnest($1::text[]) AS x(host) WHERE federation_contact_allowed(host, false)")
        .bind::<Array<Text>, _>(hosts.into_iter().collect::<Vec<_>>()).load::<Row>(conn).await?;
    Ok(rows.into_iter().map(|r| r.host).collect())
}
