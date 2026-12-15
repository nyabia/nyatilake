use super::{operations_capacity_open, statement_timestamp, tables::*};
use crate::{
    contracts::operations::{FleetSnapshot, Limits, Node, Status},
    extensions::{Manifest, OperationsPoint, SERVER_STATUS_PACK},
    server::{
        auth, db,
        extensions::{self, extension_packages as e, extension_registry},
        schema::site_settings as site,
    },
};
use chrono::{DateTime, Utc};
use diesel::{dsl::count, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

async fn authorize(
    conn: &mut AsyncPgConnection,
    id: &str,
    digest: &str,
    point: OperationsPoint,
) -> Result<i64, db::TransactionError> {
    let cap = point.capability();
    let row = e::table
        .find(id)
        .filter(e::enabled)
        .filter(e::digest.eq(digest))
        .filter(e::approved.contains(vec![cap.to_owned()]))
        .select((e::manifest, e::generation))
        .first::<(serde_json::Value, i64)>(conn)
        .await
        .optional()?;
    if let Some((json, generation)) = row {
        let manifest: Manifest = serde_json::from_value(json).map_err(db::internal)?;
        if manifest.grants(cap) && manifest.operations.contains(&point) {
            return Ok(generation);
        }
    }
    Err(auth::error(404, "사용할 수 없는 확장입니다.").into())
}

pub(crate) async fn configure(
    id: &str,
    digest: &str,
    limits: Option<Limits>,
) -> Result<(), ServerFnError> {
    use operations_policy as p;
    if limits.as_ref().is_some_and(|v| !v.valid()) {
        return Err(auth::error(400, "수용량 범위를 확인해 주세요."));
    }
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        // Also fences admission when creating the first policy (no row to lock yet).
        extension_registry::table
            .find(true)
            .select(extension_registry::singleton)
            .for_update()
            .first::<bool>(conn)
            .await?;
        authorize(conn, id, digest, OperationsPoint::Capacity).await?;
        let existing = p::table
            .find(id)
            .select((p::users_per_web, p::jobs_per_worker, p::max_age_seconds))
            .first::<(i32, i32, i32)>(conn)
            .await
            .optional()?;
        if existing
            == limits
                .as_ref()
                .map(|v| (v.users_per_web, v.jobs_per_worker, v.max_age_seconds))
        {
            return Ok(());
        }
        diesel::delete(p::table.find(id)).execute(conn).await?;
        if let Some(v) = limits {
            diesel::insert_into(p::table)
                .values((
                    p::package_id.eq(id),
                    p::users_per_web.eq(v.users_per_web),
                    p::jobs_per_worker.eq(v.jobs_per_worker),
                    p::max_age_seconds.eq(v.max_age_seconds),
                ))
                .execute(conn)
                .await?;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.0)
}

async fn fleet_snapshot(conn: &mut AsyncPgConnection) -> QueryResult<(FleetSnapshot, bool)> {
    use operations_node_health as n;
    use operations_sample as s;
    let (sampled_at, active_users, queue_depth, queue_age, now) = s::table
        .find(true)
        .select((
            s::observed_at,
            s::active_users,
            s::queue_depth,
            s::queue_age,
            statement_timestamp(),
        ))
        .first::<(DateTime<Utc>, i64, i64, i64, DateTime<Utc>)>(conn)
        .await?;
    let current = sampled_at.timestamp() > 0 && (now - sampled_at).num_seconds() < 30;
    let (web, workers) = n::table
        .filter(n::fresh.and(n::responsive))
        .select((
            count(n::role).aggregate_filter(n::role.ne("worker")),
            count(n::role).aggregate_filter(n::role.ne("web")),
        ))
        .first::<(i64, i64)>(conn)
        .await?;
    Ok((
        FleetSnapshot {
            sampled_at,
            active_users,
            queue_depth,
            queue_age,
            web,
            workers,
        },
        current,
    ))
}

pub(crate) async fn widget_snapshot(digest: &str) -> Result<Option<FleetSnapshot>, ServerFnError> {
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        extensions::lock_catalog(conn).await?;
        authorize(conn, SERVER_STATUS_PACK, digest, OperationsPoint::NodeLoad).await?;
        let (snapshot, current) = fleet_snapshot(conn).await?;
        Ok(current.then_some(snapshot))
    })
    .await
    .map_err(|e| e.0)
}

pub(crate) async fn status(
    id: &str,
    digest: &str,
    point: OperationsPoint,
) -> Result<Status, ServerFnError> {
    use operations_node_health as n;
    use operations_policy as p;
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        extensions::lock_catalog(conn).await?;
        let generation = authorize(conn, id, digest, point).await?;
        let (fleet, current) = fleet_snapshot(conn).await?;
        let (manual, automatic) = site::table
            .find(true)
            .select((site::registration_open, operations_capacity_open()))
            .first::<(bool, bool)>(conn)
            .await?;
        let mut status = Status {
            sampled: (fleet.sampled_at.timestamp() > 0).then_some(fleet.sampled_at),
            current,
            active_users: fleet.active_users,
            queue_depth: fleet.queue_depth,
            queue_age: fleet.queue_age,
            web: fleet.web,
            workers: fleet.workers,
            nodes: vec![],
            limits: None,
            reason: "metrics".into(),
            ordinary_open: manual && automatic,
        };
        if point == OperationsPoint::NodeLoad {
            use operations_node_streams as streams;
            let measurements: std::collections::HashMap<_, _> = streams::table
                .select((
                    streams::node_id,
                    streams::connections,
                    streams::accounts,
                    streams::peak,
                ))
                .load::<(String, i64, Option<i64>, Option<i64>)>(conn)
                .await?
                .into_iter()
                .map(|(id, connections, accounts, peak)| (id, (connections, accounts, peak)))
                .collect();
            status.nodes = n::table
                .order((n::fresh.desc(), n::role, n::node_id))
                .select((
                    n::node_id,
                    n::role,
                    n::observed_at,
                    n::fresh,
                    n::responsive,
                    n::scheduler_ms,
                    n::parallelism,
                    n::pool_used,
                    n::pool_limit,
                    n::pool_waiting,
                    n::resident_kib,
                    n::cpu_percent,
                ))
                .load::<(
                    String,
                    String,
                    DateTime<Utc>,
                    bool,
                    bool,
                    i64,
                    i32,
                    i32,
                    i32,
                    i32,
                    Option<i64>,
                    Option<i32>,
                )>(conn)
                .await?
                .into_iter()
                .map(
                    |(
                        id,
                        role,
                        seen,
                        fresh,
                        responsive,
                        scheduler_ms,
                        parallelism,
                        pool_used,
                        pool_limit,
                        pool_waiting,
                        resident_kib,
                        cpu_percent,
                    )| {
                        let (stream_connections, stream_accounts, stream_peak) = measurements
                            .get(&id)
                            .map_or((None, None, None), |&(connections, accounts, peak)| {
                                (Some(connections), accounts, peak)
                            });
                        Node {
                            id,
                            role,
                            seen,
                            fresh,
                            responsive,
                            scheduler_ms,
                            parallelism,
                            pool_used,
                            pool_limit,
                            pool_waiting,
                            resident_kib,
                            cpu_percent,
                            stream_connections,
                            stream_accounts,
                            stream_peak,
                        }
                    },
                )
                .collect();
        } else if let Some((
            users_per_web,
            jobs_per_worker,
            max_age_seconds,
            evaluated,
            valid,
            why,
        )) = p::table
            .find(id)
            .select((
                p::users_per_web,
                p::jobs_per_worker,
                p::max_age_seconds,
                p::evaluated_generation,
                p::valid_until.gt(statement_timestamp()),
                p::reason,
            ))
            .first::<(i32, i32, i32, Option<i64>, bool, String)>(conn)
            .await
            .optional()?
        {
            status.limits = Some(Limits {
                users_per_web,
                jobs_per_worker,
                max_age_seconds,
            });
            status.reason = if evaluated != Some(generation) {
                "warming".into()
            } else if !valid {
                "stale".into()
            } else {
                why
            };
        }
        if !manual {
            status.reason = "manual".into();
        } else if !automatic && matches!(status.reason.as_str(), "metrics" | "open") {
            status.reason = "other".into();
        }
        Ok(status)
    })
    .await
    .map_err(|e| e.0)
}
