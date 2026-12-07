//! Public NodeInfo discovery and documents. Usage counts only local accounts.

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
    document_response(version, &name, registration_open, users)
}

fn document_response(version: &str, name: &str, registration_open: bool, users: i64) -> Response {
    let mut body = json!({
        "version": version,
        "software": {"name": "nyatilake", "version": env!("CARGO_PKG_VERSION")},
        "protocols": ["activitypub"],
        "services": {"inbound": [], "outbound": []},
        "openRegistrations": registration_open,
        "usage": {"users": {"total": users}},
        "metadata": {"nodeName": name},
    });
    if version == "2.1" {
        body["software"]["repository"] = env!("CARGO_PKG_REPOSITORY").into();
    }

    let mut response = Json(body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        format!("application/json; profile=\"{SCHEMA_PREFIX}{version}#\"")
            .parse()
            .expect("static content type"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::body::to_bytes;

    #[tokio::test]
    async fn nodeinfo_repository_is_only_advertised_in_2_1() {
        for version in ["2.0", "2.1"] {
            let response = document_response(version, "Lake", false, 3);
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let repository = body["software"].as_object().unwrap().get("repository");

            if version == "2.0" {
                assert!(repository.is_none());
            } else {
                assert_eq!(repository.unwrap(), "https://github.com/nyabia/nyatilake");
            }
        }
    }
}
