//! Display-name custom emoji. A `:shortcode:` inside a name renders only when
//! the name is a registered local emoji or when the remote actor publishes a
//! matching accepted `Emoji` tag of its own. Remote icons always reach the
//! browser through the account+name route below — a peer URL never enters the
//! page, and the route only ever points at this instance's managed sanitized
//! mirror.

use super::super::{
    auth, config, db, federation,
    schema::{accounts, blocks, federation_actors, site_settings},
    sql::federation_has_rule,
};
use super::body::accepted_icons;
use crate::models::{
    account::{Account, NameEmoji},
    emoji::{is_emoji_name, visit_emoji_shortcodes},
};
use diesel::{
    dsl::{exists, not},
    prelude::*,
    sql_types::{Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use url::Url;

/// Accounts per page; a larger author set is truncated, which only costs the
/// accounts past the limit their name images.
const MAX_ACCOUNTS: usize = 200;

#[derive(Queryable)]
struct NameRow {
    id: String,
    host: Option<String>,
    display_name: String,
    actor_uri: Option<String>,
    tags: Option<Value>,
}

// One pass for the authors a page already showed, so the viewer may already see
// these accounts: neither a mutual block nor a guest policy restriction can
// reach this query, which keeps proxy-off mirror redirects from pointing a
// browser at a profile it should not have loaded. Suspended accounts and blocked
// hosts still never load an icon.

/// Name emoji the given accounts may render, keyed by account. A name without
/// any `:shortcode:` costs no lookup, so a plain page issues no query.
pub(in crate::server) async fn for_accounts(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
) -> QueryResult<HashMap<String, Vec<NameEmoji>>> {
    let ids = &ids[..ids.len().min(MAX_ACCOUNTS)];
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = accounts::table
        .left_join(federation_actors::table)
        .filter(accounts::id.eq_any(ids))
        .filter(not(accounts::is_suspended))
        .filter(
            accounts::host
                .is_null()
                .or(not(federation_has_rule(accounts::host, "blocked"))),
        )
        .select((
            accounts::id,
            accounts::host,
            accounts::display_name,
            federation_actors::actor_uri.nullable(),
            federation_actors::raw_json
                .retrieve_as_object("tag")
                .nullable(),
        ))
        .load::<NameRow>(conn)
        .await?;

    let local_names: Vec<&str> = rows
        .iter()
        .filter(|row| row.host.is_none() && row.display_name.contains(':'))
        .flat_map(|row| shortcodes(&row.display_name))
        .collect();
    let registered: HashSet<String> = if local_names.is_empty() {
        HashSet::new()
    } else {
        super::matching_names(conn, &local_names)
            .await?
            .into_iter()
            .collect()
    };
    let Ok(local) = Url::parse(&config().public_url) else {
        return Ok(HashMap::new());
    };

    Ok(rows
        .into_iter()
        .filter(|row| row.display_name.contains(':'))
        .filter_map(|row| {
            let icons = remote_icons(&row, &local);
            let mut emojis: Vec<NameEmoji> = Vec::new();
            for name in shortcodes(&row.display_name) {
                if emojis.iter().any(|emoji| emoji.name == name) {
                    continue;
                }
                let url = match &row.host {
                    None if registered.contains(name) => Some(format!("/emoji-icons/{name}")),
                    Some(_) => icons
                        .get(name)
                        .and_then(|icon| icon.as_ref())
                        .map(|_| name_emoji_route(&row.id, name)),
                    None => None,
                };
                if let Some(url) = url {
                    emojis.push(NameEmoji {
                        name: name.to_owned(),
                        url,
                    });
                }
            }
            (!emojis.is_empty()).then_some((row.id, emojis))
        })
        .collect())
}

/// Assigns `name_emojis` on already-visible accounts in one batched pass.
pub(in crate::server) async fn apply<'a>(
    conn: &mut AsyncPgConnection,
    accounts: impl IntoIterator<Item = &'a mut Account>,
) -> QueryResult<()> {
    let mut accounts: Vec<&mut Account> = accounts.into_iter().collect();
    let mut ids: Vec<&str> = accounts
        .iter()
        .filter(|account| account.display_name.contains(':'))
        .map(|account| account.id.as_str())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    let resolved = for_accounts(conn, &ids).await?;
    for account in accounts.iter_mut() {
        if let Some(emojis) = resolved.get(account.id.as_str()) {
            account.name_emojis = emojis.clone();
        }
    }
    Ok(())
}

fn shortcodes(name: &str) -> Vec<&str> {
    let mut found = Vec::new();
    visit_emoji_shortcodes(name, |_, code| found.push(code));
    found
}

fn remote_icons(row: &NameRow, local: &Url) -> BTreeMap<String, Option<Url>> {
    let (Some(actor), Some(tags)) = (row.actor_uri.as_deref(), row.tags.as_ref()) else {
        return BTreeMap::new();
    };
    let Ok(actor) = Url::parse(actor) else {
        return BTreeMap::new();
    };
    accepted_icons(tags, &actor, local)
}

// Always the same-origin route; the peer address stays server-side in both
// proxy modes, so nothing a peer controls appears in the page.
fn name_emoji_route(account: &str, name: &str) -> String {
    format!("/remote-name-emoji-icons/{account}/{name}")
}

#[derive(Queryable)]
struct IconRow {
    actor_uri: String,
    display_name: String,
    tags: Option<Value>,
}

// Same remote-profile visibility as the avatar proxy: live, on an allowed
// host, and visible to this viewer under the guest content policy.
async fn icon_row(
    conn: &mut AsyncPgConnection,
    account: &str,
    viewer: Option<&str>,
) -> QueryResult<IconRow> {
    let viewer = viewer.into_sql::<Nullable<Text>>();
    let guest_denied =
        site_settings::table.filter(site_settings::guest_content.eq_any(["none", "local"]));
    let blocked = blocks::table.filter(
        blocks::blocker_id
            .nullable()
            .eq(viewer)
            .and(blocks::blocked_id.eq(accounts::id))
            .or(blocks::blocker_id
                .eq(accounts::id)
                .and(blocks::blocked_id.nullable().eq(viewer))),
    );
    federation_actors::table
        .inner_join(accounts::table)
        .filter(federation_actors::account_id.eq(account))
        .filter(accounts::host.is_not_null())
        .filter(not(accounts::is_suspended))
        .filter(not(federation_has_rule(accounts::host, "blocked")))
        .filter(viewer.is_not_null().or(not(exists(guest_denied))))
        .filter(viewer.is_null().or(not(exists(blocked))))
        .select((
            federation_actors::actor_uri,
            accounts::display_name,
            federation_actors::raw_json
                .retrieve_as_object("tag")
                .nullable(),
        ))
        .first(conn)
        .await
}

pub async fn icon(Path((account, name)): Path<(String, String)>, headers: HeaderMap) -> Response {
    let denied = StatusCode::NOT_FOUND.into_response();
    if !config().federation_enabled
        || !is_emoji_name(&name)
        || uuid::Uuid::parse_str(&account).is_err()
    {
        return denied;
    }
    let viewer = match auth::current_user_from_headers(&headers).await {
        Ok(user) => user.map(|user| user.id),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let Ok(local) = Url::parse(&config().public_url) else {
        return denied;
    };
    // Resolves the icon an accepted tag actually backs for this account
    // under live visibility rules; runs once to gate the fill and again
    // before delivery so an account hidden or a host blocked mid-fetch
    // cannot answer this request.
    async fn verified(
        account: &str,
        name: &str,
        viewer: Option<&str>,
        local: &Url,
    ) -> Result<Option<Url>, StatusCode> {
        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let Ok(row) = icon_row(&mut conn, account, viewer).await else {
            return Ok(None);
        };
        // The tag has to back a `:shortcode:` this account actually shows, and the
        // name may not be claimed by two tags carrying different icons.
        let Ok(actor) = Url::parse(&row.actor_uri) else {
            return Ok(None);
        };
        let Some(icon) = row
            .tags
            .as_ref()
            .and_then(|tags| accepted_icons(tags, &actor, local).remove(name))
            .flatten()
            .filter(|_| shortcodes(&row.display_name).contains(&name))
        else {
            return Ok(None);
        };
        if !federation::policy::allowed(&mut conn, &icon, false)
            .await
            .unwrap_or(false)
        {
            return Ok(None);
        }
        Ok(Some(icon))
    }
    let icon = match verified(&account, &name, viewer.as_deref(), &local).await {
        Ok(Some(icon)) => icon,
        Ok(None) => return denied,
        Err(status) => return status.into_response(),
    };
    let cached = match super::super::remote_cache::get_or_fill(
        &format!("name/{account}"),
        icon.as_str(),
        // Name tags decorate public profiles: safe to publish anonymously.
        super::super::remote_cache::Visibility::Public,
        super::fetch_remote_icon(icon.clone()),
    )
    .await
    {
        Ok(cached) => cached,
        // A peer that will not serve renders as the plain short code, like a
        // missing tag; the route never hands out the peer address instead.
        Err(_) => return denied,
    };
    match verified(&account, &name, viewer.as_deref(), &local).await {
        // Deliver only while this account's tag still resolves to the exact
        // icon that was filled; a change during the fill 404s.
        Ok(Some(current)) if current == icon => {}
        Ok(_) => return denied,
        Err(status) => return status.into_response(),
    }
    cached
        .respond(&headers, config().uses_public_media())
        .await
        .unwrap_or_else(|status| status.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel_async::AsyncConnection;
    use serde_json::json;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn name_routes_keep_guest_blocks_suspensions_and_allowed_hosts() {
        use crate::server::schema::{custom_emojis, federation_domain_rules};
        use clap::Parser;
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let peer = "name_peer";
        let viewer = "name_viewer";
        diesel::insert_into(accounts::table)
            .values(
                [(peer, Some("peer.example")), (viewer, None)].map(|(id, host)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(":cat:"),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(host),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(custom_emojis::table)
            .values((
                custom_emojis::name.eq("cat"),
                custom_emojis::mime_type.eq("image/png"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let tags = json!([{"type":"Emoji","name":":cat:", "id":"https://peer.example/emojis/cat",
            "icon":{"type":"Image","url":"https://cdn.example/cat.png"}}]);
        diesel::insert_into(federation_actors::table)
            .values((
                federation_actors::account_id.eq(peer),
                federation_actors::actor_uri.eq("https://peer.example/actor"),
                federation_actors::inbox_uri.eq("https://peer.example/inbox"),
                federation_actors::raw_json.eq(json!({"tag":tags})),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(site_settings::table)
            .set(site_settings::guest_content.eq("public"))
            .execute(&mut conn)
            .await
            .unwrap();
        assert_eq!(
            icon_row(&mut conn, peer, None).await.unwrap().tags,
            Some(tags)
        );
        assert!(icon_row(&mut conn, viewer, Some(viewer))
            .await
            .optional()
            .unwrap()
            .is_none());
        let icons = for_accounts(&mut conn, &[peer, viewer]).await.unwrap();
        assert_eq!(icons[peer][0].url, "/remote-name-emoji-icons/name_peer/cat");
        assert_eq!(icons[viewer][0].url, "/emoji-icons/cat");

        for guest in ["local", "none"] {
            diesel::update(site_settings::table)
                .set(site_settings::guest_content.eq(guest))
                .execute(&mut conn)
                .await
                .unwrap();
            assert!(icon_row(&mut conn, peer, None)
                .await
                .optional()
                .unwrap()
                .is_none());
            assert!(icon_row(&mut conn, peer, Some(viewer)).await.is_ok());
        }
        for (blocker, blocked) in [(viewer, peer), (peer, viewer)] {
            diesel::insert_into(blocks::table)
                .values((
                    blocks::blocker_id.eq(blocker),
                    blocks::blocked_id.eq(blocked),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
            assert!(icon_row(&mut conn, peer, Some(viewer))
                .await
                .optional()
                .unwrap()
                .is_none());
            diesel::delete(blocks::table.find((blocker, blocked)))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        diesel::update(accounts::table.find(peer))
            .set(accounts::is_suspended.eq(true))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(icon_row(&mut conn, peer, Some(viewer))
            .await
            .optional()
            .unwrap()
            .is_none());
        assert!(!for_accounts(&mut conn, &[peer])
            .await
            .unwrap()
            .contains_key(peer));
        diesel::update(accounts::table.find(peer))
            .set(accounts::is_suspended.eq(false))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_domain_rules::table)
            .values((
                federation_domain_rules::host.eq("peer.example"),
                federation_domain_rules::rule.eq("blocked"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(icon_row(&mut conn, peer, Some(viewer))
            .await
            .optional()
            .unwrap()
            .is_none());
        assert!(!for_accounts(&mut conn, &[peer])
            .await
            .unwrap()
            .contains_key(peer));
    }

    fn urls(names: &str) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        visit_emoji_shortcodes(names, |start, code| {
            found.push((start, format!(":{code}:")))
        });
        found
    }

    #[test]
    fn remote_name_icons_project_only_the_local_route() {
        // No peer address, query or fragment can ride along in the projected
        // URL, and the projection does not depend on the proxy mode.
        assert_eq!(
            name_emoji_route("acct-1", "cat"),
            "/remote-name-emoji-icons/acct-1/cat"
        );
    }

    #[test]
    fn finds_only_well_formed_shortcodes_in_a_name() {
        assert_eq!(
            urls("Ch. :animal_feed_trickcal: :ok:"),
            vec![
                (4, ":animal_feed_trickcal:".to_owned()),
                (27, ":ok:".to_owned())
            ]
        );
        assert!(urls("no tokens: here").is_empty());
        assert!(urls(":has space:").is_empty());
        assert_eq!(urls("::a::").len(), 1);
    }

    #[test]
    fn a_name_tag_reuses_the_note_body_rules() {
        let local = Url::parse("https://local.example").unwrap();
        let actor = Url::parse("https://peer.example/users/nyati").unwrap();
        let tags = json!([
            {"type":"Emoji","name":":cat:","id":"https://peer.example/emojis/cat",
             "icon":{"type":"Image","url":"https://cdn.example/cat.gif"}},
            {"type":"Emoji","name":":dog:","id":"https://other.example/emojis/dog",
             "icon":{"type":"Image","url":"https://cdn.example/dog.gif"}}
        ]);
        let icons = accepted_icons(&tags, &actor, &local);
        assert_eq!(
            icons
                .get("cat")
                .and_then(|icon| icon.as_ref())
                .map(Url::as_str),
            Some("https://cdn.example/cat.gif")
        );
        assert_eq!(icons.get("dog").and_then(|icon| icon.as_ref()), None);
        assert_eq!(icons.get("missing"), None);
    }

    #[test]
    fn the_loopback_fixture_icon_needs_only_a_tag_of_its_own() {
        let local = Url::parse("https://local.example").unwrap();
        let actor = Url::parse("http://127.0.0.1:8081/users/nyati").unwrap();
        let tags = json!({"type":"Emoji","name":":cat:",
            "icon":{"type":"Image","url":"http://127.0.0.1:8081/emoji-icons/cat"}});
        let icons = accepted_icons(&tags, &actor, &local);
        assert_eq!(
            icons
                .get("cat")
                .and_then(|icon| icon.as_ref())
                .map(Url::as_str),
            Some("http://127.0.0.1:8081/emoji-icons/cat")
        );
    }
}
