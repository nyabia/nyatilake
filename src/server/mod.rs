pub(crate) mod accounts;
mod attachment_editor;
pub mod auth;
pub mod bookmarks;
pub mod config;
pub mod db;
mod direct;
pub mod emojis;
pub mod events;
pub(crate) mod extensions;
pub mod federation;
pub mod feeds;
mod link_cards;
pub mod media;
mod media_restore;
pub mod membership;
pub mod note_access;
mod note_history;
#[cfg(test)]
mod note_routes_tests;
pub(crate) mod note_row;
pub mod notifications;
pub(crate) mod operations;
mod original_media;
pub mod outbox;
mod polls;
pub mod posts;
pub(crate) mod profile_fields;
pub(crate) mod profile_images;
pub(crate) mod profile_pins;
pub mod profiles;
pub mod relationships;
mod remote_cache;
pub(crate) mod reports;
pub mod schema;
pub mod search;
pub mod settings;
pub(crate) mod signup_captcha;
pub(crate) mod signup_quiz;
pub mod site;
pub(crate) mod site_icon;
pub(crate) mod sql;
pub(crate) mod text_plugin;
pub(crate) mod weather;

use clap::Parser;
use config::{Command, Config, Role};
use std::sync::OnceLock;

static CONFIG: OnceLock<Config> = OnceLock::new();

pub fn config() -> &'static Config {
    CONFIG
        .get()
        .expect("server configuration initialized before serving")
}

fn spawn_workers() {
    events::spawn_worker();
    tokio::spawn(events::monitoring::collect_history());
    federation::delivery::spawn_worker();
    extensions::avatar_decorations::spawn_worker();
}

pub fn launch() {
    dotenvy::dotenv().ok();
    let parsed = Config::parse();
    if let Err(error) = parsed.validate() {
        eprintln!("Invalid server configuration: {error}");
        std::process::exit(1);
    }
    CONFIG
        .set(parsed)
        .ok()
        .expect("configuration initialized once");

    if config().command.is_some() || config().role == Role::Worker {
        if config().command.is_none() {
            dioxus::logger::initialize_default();
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        if let Err(error) = runtime.block_on(run_cli()) {
            eprintln!("NyatiLake: {error}");
            std::process::exit(1);
        }
        return;
    }

    dioxus::serve(|| async {
        use dioxus::server::axum::{
            middleware,
            routing::{get, post},
        };

        initialize().await?;
        events::initialize().await?;
        operations::spawn_reporter(config().role);
        if config().role == Role::All {
            spawn_workers();
        }

        let router = dioxus::server::router(crate::ui::App)
            .route("/launch", get(launch_page))
            .route("/extensions/wasm/{digest}", get(extensions::serve_web))
            .route(
                "/admin/addins/{id}/{digest}/{*path}",
                get(extensions::serve_admin_asset),
            )
            .route(
                "/extensions/attachment-editor/{id}/{session}",
                get(attachment_editor::frame),
            )
            .route("/media/{id}", get(media::serve))
            .route("/ap/media/{id}", get(media::serve))
            .route("/media/{id}/download", get(media::serve_download))
            .route("/media/{id}/preview", get(media::serve_preview))
            .route("/avatar/{account}", get(profile_images::avatar))
            .route("/media/{id}/avatar", get(profile_images::avatar_thumbnail))
            .route(
                "/avatar-decoration/{account}/{version}",
                get(extensions::avatar_decorations::image),
            )
            .route("/identicon/{account}", get(profile_images::identicon))
            .route("/site-icon/{version}", get(site_icon::serve))
            .route("/site-icons/{host}", get(federation::site_profile::icon))
            .route(
                "/site-icons/{host}/cached",
                get(federation::site_profile::cached_icon),
            )
            .route("/remote-media/{id}", get(federation::attachments::serve))
            .route(
                "/remote-media/{id}/preview",
                get(federation::attachments::serve_preview),
            )
            .route(
                "/remote-media/{id}/download",
                get(federation::attachments::serve_download),
            )
            .route(
                "/profile-media/{account}/{slot}",
                get(federation::actor::profile_media),
            )
            .route(
                "/profile-media/{account}/avatar/preview",
                get(federation::actor::avatar_preview),
            )
            .route(
                "/profile-media/{account}/avatar/cached",
                get(federation::actor::cached_avatar),
            )
            .route("/emoji-icons/{name}", get(emojis::icon))
            .route("/emoji/{name}", get(emojis::legacy_icon))
            .route("/remote-emoji-icons/{id}", get(emojis::remote_icon))
            .route(
                "/remote-note-emoji-icons/{id}/{name}",
                get(emojis::body::icon),
            )
            .route(
                "/remote-name-emoji-icons/{account}/{name}",
                get(emojis::name::icon),
            )
            .route(
                "/known-remote-emoji-icons/{host}/{name}",
                get(emojis::known_remote::preview),
            );

        let router = if config().federation_enabled {
            router
                .route("/emojis/{name}", get(emojis::object))
                .route(
                    "/api/users/show",
                    post(extensions::avatar_decorations::users_show),
                )
                .route(
                    federation::instance::ACTOR_PATH,
                    get(federation::instance::actor),
                )
                .route(
                    federation::instance::OUTBOX_PATH,
                    get(federation::instance::outbox),
                )
                .route("/ap/actors/{id}", get(federation::actor))
                .route("/.well-known/webfinger", get(federation::webfinger))
                .route(
                    "/.well-known/nodeinfo",
                    get(federation::nodeinfo::discovery),
                )
                .route("/nodeinfo/2.0", get(federation::nodeinfo::schema_2_0))
                .route("/nodeinfo/2.1", get(federation::nodeinfo::schema_2_1))
                .route(
                    "/ap/quote-authorizations/{id}",
                    get(federation::quotes::authorization),
                )
                .route(
                    "/ap/actors/{id}/followers",
                    get(federation::public::followers),
                )
                .route("/ap/actors/{id}/outbox", get(federation::public::outbox))
                .route(
                    "/ap/actors/{id}/collections/featured",
                    get(federation::featured::collection),
                )
                .route("/inbox", post(federation::inbox::receive))
                .route("/users/{id}/inbox", post(federation::inbox::receive))
                .route("/users/{id}/publickey", get(federation::legacy::key))
                .route("/users/{id}/followers", get(federation::legacy::followers))
                .route("/users/{id}/outbox", get(federation::legacy::outbox))
                .route(
                    "/users/{id}/collections/featured",
                    get(federation::featured::legacy_collection),
                )
                .route("/ap/inbox", post(federation::inbox::receive))
                .route("/ap/actors/{id}/inbox", post(federation::inbox::receive))
        } else {
            router
        };

        let router = note_routes(router, config().federation_enabled)
            .layer(middleware::from_fn(request_limits))
            .layer(middleware::map_response(private_responses))
            .layer(middleware::from_fn(signup_captcha::isolate_widget_host));

        Ok(router)
    });
}

fn note_routes(
    router: dioxus::server::axum::Router,
    federation_enabled: bool,
) -> dioxus::server::axum::Router {
    use dioxus::server::axum::{middleware, routing::get};
    let router = if federation_enabled {
        router
            .route("/ap/notes/{id}", get(federation::public::note))
            .route(
                "/ap/activities/create/{id}",
                get(federation::public::create_activity),
            )
            .route(
                "/ap/activities/announce/{id}",
                get(federation::public::announce_activity),
            )
            .route("/notes/{id}/activity", get(federation::legacy::create))
    } else {
        router
    };
    router.layer(middleware::from_fn_with_state(
        federation_enabled,
        federation::legacy::negotiate,
    ))
}

async fn launch_page(
    headers: dioxus::server::axum::http::HeaderMap,
) -> impl dioxus::server::axum::response::IntoResponse {
    use dioxus::server::axum::{
        http::{header, StatusCode},
        response::{IntoResponse, Redirect},
    };

    let response = match auth::current_user_from_headers(&headers).await {
        Ok(Some(_)) => Redirect::temporary("/app").into_response(),
        Ok(None) => Redirect::temporary("/").into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::VARY, "Cookie"),
        ],
        response,
    )
}

/// Wire cap for one ActivityPub document request. The shared inbox, the
/// per-user inbox routes and every `/ap/` route carry ActivityStreams JSON, so
/// they all share the one document cap. Other routes keep their own limits.
fn request_limit(path: &str) -> usize {
    let ap_document = path.starts_with("/ap/")
        || path == "/inbox"
        || path
            .strip_prefix("/users/")
            .is_some_and(|rest| rest.ends_with("/inbox"));
    if ap_document {
        federation::context::MAX_DOCUMENT_BYTES
    } else if path == "/api/admin/site/icon" {
        site_icon::upload_limit() + 16 * 1024
    } else if path == "/api/media/upload" || path.starts_with("/api/admin/emojis/") {
        config().upload_limit_bytes as usize
    } else {
        128 * 1024
    }
}

async fn request_limits(
    mut request: dioxus::server::axum::extract::Request,
    next: dioxus::server::axum::middleware::Next,
) -> dioxus::server::axum::response::Response {
    let path = request.uri().path();
    let unversioned_asset = path.starts_with("/wasm/");
    let compressible_asset = (path.starts_with("/assets/") || unversioned_asset)
        && [".wasm", ".js", ".css"]
            .iter()
            .any(|suffix| path.ends_with(suffix));
    let limit = request_limit(request.uri().path());
    dioxus::server::axum::extract::DefaultBodyLimit::max(limit).apply(&mut request);
    // FileStream's upstream extractor logs Request at INFO, including header Debug values.
    for value in request.headers_mut().values_mut() {
        value.set_sensitive(true);
    }
    let mut response = next.run(request).await;
    if compressible_asset {
        response.headers_mut().append(
            dioxus::server::axum::http::header::VARY,
            dioxus::server::axum::http::HeaderValue::from_static("Accept-Encoding"),
        );
    }
    if unversioned_asset {
        // Dioxus entry WASM/JS URLs stay the same across builds, so clients
        // must revalidate them after a rebuild.
        response.headers_mut().insert(
            dioxus::server::axum::http::header::CACHE_CONTROL,
            dioxus::server::axum::http::HeaderValue::from_static("no-cache"),
        );
    }
    response
}

async fn private_responses(
    mut response: dioxus::server::axum::response::Response,
) -> dioxus::server::axum::response::Response {
    use dioxus::server::axum::http::{header, HeaderValue};
    let html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    if html {
        response.headers_mut().append(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'self'"),
        );
    }
    let private = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.starts_with("text/html")
                || v.starts_with("application/json")
                || v.starts_with("application/activity+json")
                || v.starts_with("application/ld+json")
        });
    if private {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    }
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn initialize_database() -> anyhow::Result<()> {
    db::migrate(
        config().database_url.clone(),
        config().initial_media_quota_bytes,
    )
    .await?;
    db::init_pool(&config().database_url, config().db_pool_size).await?;
    extensions::provision().await
}

async fn initialize() -> anyhow::Result<()> {
    initialize_database().await?;
    media::initialize().await?;
    Ok(())
}

async fn run_cli() -> anyhow::Result<()> {
    match &config().command {
        Some(Command::RegisterEmoji { name, file }) => {
            initialize().await?;
            emojis::register(name, file).await?;
            println!("Registered :{name}:");
        }

        Some(Command::RepublishProfile { username }) => {
            initialize().await?;
            profile_images::republish(username).await?;
        }

        Some(Command::RepairQuote { uri }) => {
            anyhow::ensure!(config().federation_enabled, "Federation is disabled");
            db::init_pool(&config().database_url, config().db_pool_size).await?;
            federation::quotes::repair(uri).await?;
            println!("Quote target available. Reload the note to view it.");
        }

        Some(Command::RestoreMisskeyMedia { root, check_only }) => {
            db::init_pool(&config().database_url, config().db_pool_size).await?;
            if !check_only {
                media::initialize().await?;
            }
            media_restore::restore(root, *check_only).await?;
        }

        Some(Command::Migrate) => {
            initialize_database().await?;
            println!("Database migrations applied.");
        }

        Some(Command::Extensions(command)) => {
            initialize_database().await?;
            extensions::run_cli(command).await?;
        }

        Some(Command::CreateAccount {
            username,
            admin,
            bot,
        }) => {
            initialize().await?;
            let password = std::env::var("NYATILAKE_ACCOUNT_PASSWORD").map_err(|_| {
                anyhow::anyhow!("Set NYATILAKE_ACCOUNT_PASSWORD before creating an account")
            })?;
            let user = auth::create_account(username.clone(), password, *admin).await?;
            if *bot {
                use diesel::prelude::*;
                use diesel_async::RunQueryDsl;
                diesel::update(schema::accounts::table.find(&user.id))
                    .set(schema::accounts::is_bot.eq(true))
                    .execute(&mut db::connection().await?)
                    .await?;
            }
            println!("Created account @{}", user.username);
        }

        None => {
            initialize().await?;
            events::initialize().await?;
            operations::spawn_reporter(config().role);
            spawn_workers();
            tokio::signal::ctrl_c().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activitypub_intake_shares_the_document_cap() {
        crate::server::CONFIG.get_or_init(|| Config::parse_from(["test"]));
        let cap = federation::context::MAX_DOCUMENT_BYTES;
        assert_eq!(cap, 10 * 1024 * 1024);
        for path in [
            "/inbox",
            "/ap/inbox",
            "/users/alice/inbox",
            "/ap/actors/1/inbox",
            "/ap/notes/1",
            "/ap/actors/1",
        ] {
            assert_eq!(request_limit(path), cap, "{path}");
        }
    }

    #[test]
    fn non_activitypub_routes_keep_their_own_limits() {
        crate::server::CONFIG.get_or_init(|| Config::parse_from(["test"]));
        assert_eq!(
            request_limit("/api/media/upload"),
            config().upload_limit_bytes as usize
        );
        assert_eq!(
            request_limit("/api/admin/emojis/cat"),
            config().upload_limit_bytes as usize
        );
        assert_eq!(request_limit("/api/notes"), 128 * 1024);
        assert_eq!(request_limit("/media/abc"), 128 * 1024);
        assert_eq!(request_limit("/api/users/alice/inbox"), 128 * 1024);
    }
}
