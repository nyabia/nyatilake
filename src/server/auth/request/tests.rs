use super::*;
use crate::server::{config, db, schema, CONFIG};
use chrono::{Duration, Utc};
use clap::Parser;
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::server::{
    axum::{self, http::Request, Router},
    DioxusRouterExt, FullstackState,
};
use serde_json::{json, Value};
use tokio::task::JoinHandle;
use uuid::Uuid;

async fn http_router() -> (String, reqwest::Client, JoinHandle<()>) {
    let app = Router::new()
        .register_server_functions()
        .with_state(FullstackState::headless());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(4))
        .build()
        .unwrap();
    (base, client, task)
}

async fn private_json(request: reqwest::RequestBuilder, status: StatusCode) -> Value {
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), status, "{}", response.url());
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
}

fn ssr_context(cookie: &str) -> FullstackContext {
    FullstackContext::new(
        Request::builder()
            .header(header::COOKIE, cookie)
            .body(())
            .unwrap()
            .into_parts()
            .0,
    )
}

#[tokio::test]
async fn server_fns_reject_missing_auth_and_cross_origin_without_db() {
    CONFIG.get_or_init(|| config::Config::parse_from(["test"]));
    let (base, client, task) = http_router().await;
    let body = private_json(
        client.get(format!("{base}/api/mentions/suggestions?query=alice")),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    assert_eq!(body["data"]["ServerError"]["code"], 401);
    assert_eq!(
        body["data"]["ServerError"]["message"],
        "로그인이 필요합니다."
    );

    for path in [
        "/api/notes/lookup",
        "/api/stream",
        "/api/admin/site",
        "/api/admin/monitoring/peer-retirement?authority=retired.example",
        "/api/extensions/deck-widgets",
        "/api/extensions/server-status?digest=unknown",
    ] {
        let request = if path == "/api/notes/lookup" {
            client
                .post(format!("{base}{path}"))
                .json(&json!({"ids": []}))
        } else {
            client.get(format!("{base}{path}"))
        };
        private_json(request, StatusCode::UNAUTHORIZED).await;
    }

    let origin = config().public_url.trim_end_matches('/');
    for (request_origin, status) in [
        (None, StatusCode::FORBIDDEN),
        (Some("null"), StatusCode::FORBIDDEN),
        (Some(origin), StatusCode::UNAUTHORIZED),
    ] {
        let mut request = client.post(format!("{base}/api/media/upload"));
        if let Some(value) = request_origin {
            request = request.header(header::ORIGIN, value);
        }
        // Authentication must reject the request before attempting to read the file.
        private_json(request, status).await;
    }

    let retire = || {
        client
            .post(format!("{base}/api/admin/monitoring/peer-retirement"))
            .json(&json!({"authority": "retired.example", "action": "Stop"}))
    };
    private_json(retire(), StatusCode::FORBIDDEN).await;
    private_json(
        retire().header(header::ORIGIN, origin),
        StatusCode::UNAUTHORIZED,
    )
    .await;

    let withdraw = || {
        client
            .post(format!("{base}/api/settings/withdraw"))
            .json(&json!({
                "expected_account": "member",
                "current_password": "not an actual credential",
                "code": null,
                "confirmed": true
            }))
    };
    private_json(withdraw(), StatusCode::FORBIDDEN).await;
    private_json(
        withdraw().header(header::ORIGIN, origin),
        StatusCode::UNAUTHORIZED,
    )
    .await;

    let request = || {
        client
            .post(format!("{base}/api/signup/invitation/check"))
            .json(&json!({"token": "bad"}))
    };
    private_json(request(), StatusCode::FORBIDDEN).await;
    assert_eq!(
        private_json(request().header(header::ORIGIN, origin), StatusCode::OK).await,
        false
    );
    assert!(private_json(
        client
            .get(format!("{base}/api/session"))
            .header(header::COOKIE, "nyatilake_session=bad"),
        StatusCode::OK,
    )
    .await
    .is_null());

    let ctx = ssr_context("nyatilake_session=bad");
    assert!(matches!(
        ctx.clone()
            .scope(FullstackContext::extract::<(Member,), _>())
            .await,
        Err(ServerFnError::ServerError { code: 401, .. }),
    ));
    assert_eq!(
        ctx.take_response_headers().unwrap()[header::CACHE_CONTROL],
        "private, no-store"
    );
    task.abort();
}

async fn fixture(conn: &mut diesel_async::AsyncPgConnection, admin: bool) -> (String, String) {
    use schema::{accounts, sessions};
    let id = Uuid::new_v4().simple().to_string();
    let token = format!("{id}{}", Uuid::new_v4().simple());
    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(&id),
            accounts::username.eq(&id),
            accounts::display_name.eq(&id),
            accounts::password_hash.eq("!"),
            accounts::is_admin.eq(admin),
        ))
        .execute(conn)
        .await
        .unwrap();
    diesel::insert_into(sessions::table)
        .values((
            sessions::token_hash.eq(super::super::token_hash(&token)),
            sessions::account_id.eq(&id),
            sessions::expires_at.eq(Utc::now() + Duration::minutes(5)),
        ))
        .execute(conn)
        .await
        .unwrap();
    (id, format!("nyatilake_session={token}"))
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn server_fns_keep_session_and_admin_gates_on_http_and_ssr() {
    CONFIG.get_or_init(|| config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    db::init_pool(&url, 1).await.unwrap();
    let mut conn = db::connection().await.unwrap();
    let (user, cookie) = fixture(&mut conn, false).await;
    let (admin, admin_cookie) = fixture(&mut conn, true).await;
    drop(conn);

    let (base, client, task) = http_router().await;
    let request = |path: &str, cookie: &str| {
        client
            .get(format!("{base}{path}"))
            .header(header::COOKIE, cookie)
    };
    assert_eq!(
        private_json(request("/api/session", &cookie), StatusCode::OK).await["id"],
        user
    );
    private_json(
        request("/api/admin/members", &cookie),
        StatusCode::FORBIDDEN,
    )
    .await;
    private_json(request("/api/admin/members", &admin_cookie), StatusCode::OK).await;

    let create = |cookie: &str, origin: &str| {
        client
            .post(format!("{base}/api/admin/invitations"))
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, origin)
            .json(&json!({"max_uses": 1}))
    };
    let origin = config().public_url.trim_end_matches('/');
    private_json(create(&cookie, origin), StatusCode::FORBIDDEN).await;
    private_json(create(&admin_cookie, "null"), StatusCode::FORBIDDEN).await;
    let invite = private_json(create(&admin_cookie, origin), StatusCode::OK).await;

    let ctx = ssr_context(&cookie);
    let account = ctx
        .clone()
        .scope(FullstackContext::extract::<(Member,), _>())
        .await
        .unwrap()
        .0;
    assert_eq!(account.user().id, user);
    assert!(matches!(
        ctx.clone()
            .scope(FullstackContext::extract::<(Admin,), _>())
            .await,
        Err(ServerFnError::ServerError { code: 403, .. }),
    ));
    assert_eq!(
        ctx.take_response_headers().unwrap()[header::CACHE_CONTROL],
        "private, no-store"
    );

    check_server_status_deck(&base, &client, &user, &cookie, &admin, &admin_cookie).await;
    task.abort();

    let mut conn = db::connection().await.unwrap();
    diesel::delete(schema::signup_invitations::table.find(invite["id"].as_str().unwrap()))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::delete(schema::accounts::table.filter(schema::accounts::id.eq_any([user, admin])))
        .execute(&mut conn)
        .await
        .unwrap();
}

async fn check_server_status_deck(
    base: &str,
    client: &reqwest::Client,
    member: &str,
    member_cookie: &str,
    admin: &str,
    admin_cookie: &str,
) {
    let status = || {
        client.get(format!(
            "{base}/api/extensions/server-status?digest=unknown"
        ))
    };
    private_json(
        status().header(header::COOKIE, member_cookie),
        StatusCode::FORBIDDEN,
    )
    .await;
    private_json(
        status().header(header::COOKIE, admin_cookie),
        StatusCode::NOT_FOUND,
    )
    .await;

    let key = format!("{}/fleet", crate::extensions::SERVER_STATUS_PACK);
    let unavailable = "org.example.disabled/chart";
    let cell = |id: &str, widgets: &[&str]| {
        json!([{
            "id": id, "height": "fit", "kind": {"widgets": {"name": null, "widgets": widgets}}
        }])
    };
    let save = |account: &str, cookie: &str, revision: i64, stacks: Vec<Value>| {
        client
            .post(format!("{base}/api/settings/deck"))
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, config().public_url.trim_end_matches('/'))
            .json(&json!({
                "expected_account": account,
                "expected_revision": revision,
                "layout": {"stacks": stacks}
            }))
    };
    let layout = vec![cell("status", &[&key, unavailable])];
    private_json(
        save(member, member_cookie, 0, layout.clone()),
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(
        private_json(save(admin, admin_cookie, 0, layout), StatusCode::OK).await["revision"],
        1
    );

    let mut conn = db::connection().await.unwrap();
    diesel::update(schema::accounts::table.find(admin))
        .set(schema::accounts::is_admin.eq(false))
        .execute(&mut conn)
        .await
        .unwrap();
    drop(conn);

    private_json(
        status().header(header::COOKIE, admin_cookie),
        StatusCode::FORBIDDEN,
    )
    .await;
    let moved = cell("restored", &[unavailable, &key]);
    private_json(
        save(
            admin,
            admin_cookie,
            1,
            vec![moved.clone(), cell("duplicate", &[&key])],
        ),
        StatusCode::FORBIDDEN,
    )
    .await;
    private_json(
        save(
            admin,
            admin_cookie,
            1,
            vec![cell("changed", &["io.github.nyabia.server-status/another"])],
        ),
        StatusCode::FORBIDDEN,
    )
    .await;
    let receipt = private_json(save(admin, admin_cookie, 1, vec![moved]), StatusCode::OK).await;
    assert_eq!(receipt["revision"], 2);
    assert_eq!(
        receipt["layout"]["stacks"][0][0]["kind"]["widgets"]["widgets"],
        json!([unavailable, &key])
    );

    assert_eq!(
        private_json(
            save(
                admin,
                admin_cookie,
                2,
                vec![cell("restored", &[unavailable])]
            ),
            StatusCode::OK,
        )
        .await["revision"],
        3
    );
    private_json(
        save(
            admin,
            admin_cookie,
            3,
            vec![cell("restored", &[unavailable, &key])],
        ),
        StatusCode::FORBIDDEN,
    )
    .await;
}
