mod dashboard;
mod resources;
mod tables;
use super::{config::Role, db, extensions, schema::site_settings as site};
pub(crate) use dashboard::{configure, status, widget_snapshot};
use diesel::{
    prelude::*,
    sql_types::{Bool, Text, Timestamptz},
    upsert::excluded,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use std::{sync::Once, time::Duration};
use tokio::time::Instant;

diesel::define_sql_function! { fn operations_activity_due(subject: Text) -> Bool; }
diesel::define_sql_function! { fn operations_capacity_open() -> Bool; }
diesel::define_sql_function! { fn operations_admit() -> Bool; }
diesel::define_sql_function! { fn operations_touch(subject: Text) -> Bool; }
diesel::define_sql_function! { fn operations_sample_fleet() -> Bool; }
diesel::define_sql_function! { fn statement_timestamp() -> Timestamptz; }

pub(super) async fn touch(conn: &mut AsyncPgConnection, id: &str) -> QueryResult<()> {
    diesel::select(operations_touch(id))
        .get_result::<bool>(conn)
        .await?;
    Ok(())
}

pub(super) async fn ordinary_registration_allowed(
    conn: &mut AsyncPgConnection,
) -> Result<bool, db::TransactionError> {
    if !site::table
        .find(true)
        .select(site::registration_open)
        .for_share()
        .first::<bool>(conn)
        .await?
    {
        return Ok(false);
    }
    extensions::lock_catalog(conn).await?;
    Ok(diesel::select(operations_admit()).get_result(conn).await?)
}

pub(super) fn spawn_reporter(role: Role) {
    static START: Once = Once::new();
    START.call_once(|| {
        let id = uuid::Uuid::new_v4().to_string();
        tokio::spawn(async move {
            let role = match role {
                Role::Web => "web",
                Role::Worker => "worker",
                Role::All => "all",
            };
            let parallelism = std::thread::available_parallelism().map_or(1, |n| n.get()) as i32;
            let mut timer = tokio::time::interval(Duration::from_secs(10));
            let mut previous = None;
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let due = timer.tick().await;
                let cpu = resources::utilization(&mut previous, parallelism);
                if heartbeat(&id, role, parallelism, cpu, due).await.is_err() {
                    tracing::warn!("operations heartbeat not recorded");
                }
            }
        });
    });
}

async fn heartbeat(
    id: &str,
    role: &str,
    parallelism: i32,
    cpu: Option<i32>,
    due: Instant,
) -> Result<(), db::TransactionError> {
    use tables::operations_nodes as n;
    let rss = resources::resident_kib().await;
    let pool = db::pool()?.status();
    let used = pool.size.saturating_sub(pool.available) as i32;
    let mut conn = db::connection().await?;
    let delay = due.elapsed().as_millis().min(i64::MAX as u128) as i64;
    let streams = super::events::stream_metrics::snapshot();
    conn.transaction(async |conn| {
        extensions::lock_catalog(conn).await?;
        diesel::insert_into(n::table)
            .values((
                n::node_id.eq(id),
                n::role.eq(role),
                n::observed_at.eq(statement_timestamp()),
                n::scheduler_ms.eq(delay),
                n::parallelism.eq(parallelism),
                n::pool_used.eq(used),
                n::pool_limit.eq(pool.max_size as i32),
                n::pool_waiting.eq(pool.waiting as i32),
                n::resident_kib.eq(rss),
                n::cpu_percent.eq(cpu),
            ))
            .on_conflict(n::node_id)
            .do_update()
            .set((
                n::observed_at.eq(excluded(n::observed_at)),
                n::scheduler_ms.eq(excluded(n::scheduler_ms)),
                n::pool_used.eq(excluded(n::pool_used)),
                n::pool_waiting.eq(excluded(n::pool_waiting)),
                n::resident_kib.eq(excluded(n::resident_kib)),
                n::cpu_percent.eq(excluded(n::cpu_percent)),
            ))
            .execute(conn)
            .await?;
        use diesel::query_dsl::methods::FilterDsl;
        use tables::operations_node_streams as streams_table;
        diesel::insert_into(streams_table::table)
            .values((
                streams_table::node_id.eq(id),
                streams_table::connections.eq(streams.connections),
                streams_table::accounts.eq(streams.accounts),
                streams_table::peak.eq(streams.peak),
            ))
            .on_conflict(streams_table::node_id)
            .do_update()
            .set((
                streams_table::connections.eq(excluded(streams_table::connections)),
                streams_table::accounts.eq(excluded(streams_table::accounts)),
                streams_table::peak.eq(excluded(streams_table::peak)),
            ))
            .filter(
                streams_table::connections
                    .is_distinct_from(excluded(streams_table::connections))
                    .or(streams_table::accounts.is_distinct_from(excluded(streams_table::accounts)))
                    .or(streams_table::peak.is_distinct_from(excluded(streams_table::peak))),
            )
            .execute(conn)
            .await?;
        diesel::select(operations_sample_fleet())
            .get_result::<bool>(conn)
            .await?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests;
