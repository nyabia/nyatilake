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
) -> diesel::QueryResult<()> {
    conn.batch_execute(
        "CREATE TEMP TABLE peer_cleanup_targets (
            kind text NOT NULL, id text NOT NULL, PRIMARY KEY(kind,id)
        ) ON COMMIT DROP",
    )
    .await?;
    // The repeatable-read caller's cache deletes cannot cascade over a new
    // remote_cache_peers owner unseen by its snapshot: PostgreSQL aborts the purge.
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

#[cfg(test)]
#[tokio::test]
#[ignore = "requires an isolated loopback NYATILAKE_TEST_DATABASE_URL"]
#[expect(
    clippy::disallowed_methods,
    reason = "Seed and check an attributed shared icon across two real transactions"
)]
async fn retirement_purge_rejects_a_snapshot_with_a_late_shared_cache_owner() {
    use diesel::{dsl::exists, result::DatabaseErrorKind, QueryDsl};
    use diesel_async::AsyncConnection;

    use crate::server::{
        remote_cache::public_id,
        schema::{emoji_object_cleanup, remote_cache},
    };

    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    let url = url::Url::parse(&database).unwrap();
    assert!(
        matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            && url.path().contains("_test")
    );
    db::migrate(database.clone(), None).await.unwrap();
    let mut admin = AsyncPgConnection::establish(&database).await.unwrap();
    let mut writer = AsyncPgConnection::establish(&database).await.unwrap();

    let run = uuid::Uuid::new_v4().simple().to_string();
    let retired = format!("retired-{run}.example");
    let source = format!("https://cdn.example/{run}");
    let id = public_id("site-icons", &source);
    let key = format!("remote-cache/public/site-icons/{run}.webp");
    diesel::sql_query(
        "WITH seeded AS (
            INSERT INTO remote_cache(id,storage_key,mime,size_bytes,refresh_after)
            VALUES ($1,$2,'image/webp',1,now()+interval '1 day') RETURNING id
         )
         INSERT INTO remote_cache_peers(cache_id,authority) SELECT id,$3 FROM seeded",
    )
    .bind::<Text, _>(&id)
    .bind::<Text, _>(&key)
    .bind::<Text, _>(&retired)
    .execute(&mut writer)
    .await
    .unwrap();

    let stale = admin
        .build_transaction()
        .repeatable_read()
        .run::<_, diesel::result::Error, _>(async |conn| {
            assert_eq!(preview(conn, &retired).await.unwrap().media, 1);
            diesel::sql_query(
                "INSERT INTO remote_cache_peers(cache_id,authority) VALUES($1,'healthy.example')",
            )
            .bind::<Text, _>(&id)
            .execute(&mut writer)
            .await?;
            purge(conn, &retired).await
        })
        .await;
    assert!(matches!(
        stale,
        Err(diesel::result::Error::DatabaseError(
            DatabaseErrorKind::SerializationFailure,
            _
        ))
    ));

    admin
        .build_transaction()
        .repeatable_read()
        .run::<_, diesel::result::Error, _>(async |conn| {
            assert_eq!(preview(conn, &retired).await.unwrap().media, 0);
            purge(conn, &retired).await
        })
        .await
        .unwrap();
    assert!(diesel::select(exists(remote_cache::table.find(&id)))
        .get_result::<bool>(&mut writer)
        .await
        .unwrap());
    assert!(
        !diesel::select(exists(emoji_object_cleanup::table.find(&key)))
            .get_result::<bool>(&mut writer)
            .await
            .unwrap()
    );
    diesel::delete(remote_cache::table.find(&id))
        .execute(&mut writer)
        .await
        .unwrap();
}
