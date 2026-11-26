use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use url::{Position, Url};

use super::super::schema::federation_suspensions;
use super::super::sql::{federation_contact_allowed, federation_has_rule, lower, rtrim};

pub(in crate::server) async fn allowed(
    conn: &mut AsyncPgConnection,
    url: &Url,
    delivery: bool,
) -> QueryResult<bool> {
    let host = &url[Position::BeforeHost..Position::AfterPort];
    diesel::select(federation_contact_allowed(host, delivery))
        .get_result(conn)
        .await
}

pub(super) async fn silenced(conn: &mut AsyncPgConnection, url: &Url) -> QueryResult<bool> {
    let host = &url[Position::BeforeHost..Position::AfterPort];
    diesel::select(federation_has_rule(host, "silenced"))
        .get_result(conn)
        .await
}

pub(super) async fn resume_responsive_peer(
    conn: &mut AsyncPgConnection,
    url: &Url,
) -> QueryResult<usize> {
    let host = &url[Position::BeforeHost..Position::AfterPort];
    diesel::delete(
        federation_suspensions::table
            .filter(federation_suspensions::host.eq(lower(rtrim(host, "."))))
            .filter(federation_suspensions::reason.eq("autoSuspendedForNotResponding")),
    )
    .execute(conn)
    .await
}
