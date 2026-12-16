use crate::{models::federation_peers::PeerCounts, server::db};
use diesel::sql_types::Text;
use diesel_async::{AsyncPgConnection, RunQueryDsl, SimpleAsyncConnection};

// Preview and deletion use the same target relations in the caller's PG snapshot.
macro_rules! with_targets {
    ($select:literal) => {
        concat!(
            "WITH accounts_here AS MATERIALIZED (SELECT id FROM accounts WHERE retirement_peer_host(host) = $1),
            notes_here AS MATERIALIZED (SELECT id FROM notes WHERE author_id IN (SELECT id FROM accounts_here)),
            legacy_cache AS (",
            include_str!("purge/legacy_cache.sql"),
            "), ",
            include_str!("purge/targets.sql"),
            $select
        )
    };
}

pub(super) async fn preview(
    conn: &mut AsyncPgConnection,
    authority: &str,
) -> Result<PeerCounts, db::TransactionError> {
    const COUNTS: &str = with_targets!(
        "
        SELECT (SELECT count(*) FROM accounts_here) AS accounts,
            (SELECT count(*) FROM notes_here) + (SELECT count(*) FROM deferred_here) AS notes,
            (SELECT count(*) FROM cache_here) + (SELECT count(*) FROM native_here) +
                (SELECT count(*) FROM federation_site_profiles WHERE retirement_peer_host(host) = $1 AND icon IS NOT NULL) AS media,
            (SELECT count(*) FROM (
                SELECT follower_id, followee_id FROM follows WHERE follower_id IN (SELECT id FROM accounts_here) OR followee_id IN (SELECT id FROM accounts_here)
                UNION SELECT follower_id, followee_id FROM federation_follows WHERE follower_id IN (SELECT id FROM accounts_here) OR followee_id IN (SELECT id FROM accounts_here)
            ) pairs) AS follows,
            (SELECT count(*) FROM deliveries_here WHERE pending) AS pending"
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "Count native and imported representations in one snapshot"
    )]
    Ok(diesel::sql_query(COUNTS)
        .bind::<Text, _>(authority)
        .get_result::<PeerCounts>(conn)
        .await?)
}

#[expect(
    clippy::disallowed_methods,
    reason = "Transaction-local DDL and ordered cross-table cleanup; only the target insert accepts a bound authority"
)]
pub(super) async fn purge(
    conn: &mut AsyncPgConnection,
    authority: &str,
) -> Result<(), db::TransactionError> {
    conn.batch_execute(
        "CREATE TEMP TABLE peer_cleanup_targets (
            kind text NOT NULL, id text NOT NULL, PRIMARY KEY(kind,id)
        ) ON COMMIT DROP",
    )
    .await?;
    db::advisory_lock(conn, crate::server::remote_cache::QUOTA_LOCK).await?;
    diesel::sql_query(with_targets!(
        "
        INSERT INTO pg_temp.peer_cleanup_targets SELECT 'peer', $1
        UNION ALL SELECT 'account', id FROM accounts_here
        UNION ALL SELECT 'note', id FROM notes_here
        UNION ALL SELECT 'native', id FROM native_here
        UNION ALL SELECT 'cache', id FROM cache_here
        UNION ALL SELECT 'deferred', id FROM deferred_here
        UNION ALL SELECT 'delivery', id FROM deliveries_here"
    ))
    .bind::<Text, _>(authority)
    .execute(conn)
    .await?;
    conn.batch_execute(include_str!("purge/purge.sql")).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
