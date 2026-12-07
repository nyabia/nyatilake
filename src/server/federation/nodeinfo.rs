//! Public NodeInfo discovery and documents. Only facts the database already
//! stores are published: no active-user estimate, no remote cache accounts.

use super::super::{
    db,
    schema::{accounts, site_settings as site},
};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

const SCHEMA_PREFIX: &str = "http://nodeinfo.diaspora.software/ns/schema/";

pub async fn discovery() -> Response {
    let base = super::origin();
    let href = |version: &str| format!("{base}/nodeinfo/{version}");
    Json(json!({
        "links": [
            {"rel": format!("{SCHEMA_PREFIX}2.0"), "href": href("2.0")},
            {"rel": format!("{SCHEMA_PREFIX}2.1"), "href": href("2.1")},
        ]
    }))
    .into_response()
}

pub async fn schema_2_0() -> Response {
    document("2.0").await
}

pub async fn schema_2_1() -> Response {
    document("2.1").await
}

async fn document(version: &str) -> Response {
    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let site = site::table
        .find(true)
        .select((
            site::name,
            site::registration_open.and(crate::server::operations::operations_capacity_open()),
        ))
        .first::<(String, bool)>(&mut conn)
        .await;
    let users = accounts::table
        .filter(accounts::host.is_null())
        .count()
        .get_result::<i64>(&mut conn)
        .await;
    let (Ok((name, registration_open)), Ok(users)) = (site, users) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut response = Json(json!({
        "version": version,
        "software": {"name": "nyatilake", "version": env!("CARGO_PKG_VERSION")},
        "protocols": ["activitypub"],
        "services": {"inbound": [], "outbound": []},
        "openRegistrations": registration_open,
        "usage": {"users": {"total": users}},
        "metadata": {"nodeName": name},
    }))
    .into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        format!("application/json; profile=\"{SCHEMA_PREFIX}{version}#\"")
            .parse()
            .expect("static content type"),
    );
    response
}
