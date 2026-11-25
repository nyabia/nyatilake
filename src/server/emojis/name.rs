//! Display-name custom emoji. A `:shortcode:` inside a name renders only when
//! the name is a registered local emoji or when the remote actor publishes a
//! matching accepted `Emoji` tag of its own. Remote icons reach the browser
//! through the account+name route below, so a peer never picks an arbitrary
//! URL for this instance to fetch; with the proxy off only a validated
//! public HTTPS URL is handed out.

use super::super::{auth, config, db, federation};
use super::body::accepted_icons;
use crate::models::{is_emoji_name, visit_emoji_shortcodes, Account, NameEmoji};
use diesel::{
    prelude::*,
    sql_types::{Array, Jsonb, Nullable, Text},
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
// Shared caches could otherwise reveal a peer icon to a viewer who may not
// read the profile it decorates.
const ICON_CACHE: &str = "private, no-store";

#[derive(QueryableByName)]
struct NameRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Nullable<Text>)]
    host: Option<String>,
    #[diesel(sql_type = Text)]
    display_name: String,
    #[diesel(sql_type = Nullable<Text>)]
    actor_uri: Option<String>,
    #[diesel(sql_type = Nullable<Jsonb>)]
    tags: Option<Value>,
}

// One pass for the authors a page already showed, so the viewer may already see
// these accounts: neither a mutual block nor a guest policy restriction can
// reach this query, which keeps the proxy-off direct URL from leaking a
// profile the browser should not have loaded. Suspended accounts and blocked
// hosts still never load an icon.
const NAME_SQL: &str =
    "SELECT a.id, a.host, a.display_name, f.actor_uri, f.raw_json->'tag' AS tags \
    FROM accounts a LEFT JOIN federation_actors f ON f.account_id=a.id \
    WHERE a.id=ANY($1) AND NOT a.is_suspended \
    AND (a.host IS NULL OR NOT federation_has_rule(a.host,'blocked'))";

/// Name emoji the given accounts may render, keyed by account. A name without
/// any `:shortcode:` costs no lookup, so a plain page issues no query.
pub(in crate::server) async fn for_accounts(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
) -> QueryResult<HashMap<String, Vec<NameEmoji>>> {
    let ids: Vec<&str> = ids.iter().copied().take(MAX_ACCOUNTS).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = diesel::sql_query(NAME_SQL)
        .bind::<Array<Text>, _>(&ids)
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
                        .and_then(|icon| display_url(&row.id, name, icon)),
                    None => None,
                };
                if let Some(url) = url {
                    emojis.push(NameEmoji {
                        name: name.to_owned(),
                        url,
                    });
                }
            }
            (!emojis.is_empty()).then(|| (row.id, emojis))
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

fn display_url(account: &str, name: &str, icon: &Url) -> Option<String> {
    if config().remote_media_proxy {
        return Some(format!("/remote-name-emoji-icons/{account}/{name}"));
    }
    // With the proxy off the browser fetches the peer itself, so the address
    // handed out has to be a public HTTPS URL.
    federation::attachments::direct_https_url(icon.as_str()).map(|url| url.to_string())
}

#[derive(QueryableByName)]
struct IconRow {
    #[diesel(sql_type = Text)]
    actor_uri: String,
    #[diesel(sql_type = Text)]
    display_name: String,
    #[diesel(sql_type = Nullable<Jsonb>)]
    tags: Option<Value>,
}

// Same remote-profile visibility as the avatar proxy: live, on an allowed
// host, and visible to this viewer under the guest content policy.
const ICON_SQL: &str = "SELECT f.actor_uri, a.display_name, f.raw_json->'tag' AS tags \
    FROM federation_actors f JOIN accounts a ON a.id=f.account_id \
    WHERE f.account_id=$1 AND a.host IS NOT NULL AND NOT a.is_suspended \
    AND NOT federation_has_rule(a.host,'blocked') \
    AND ($2::text IS NOT NULL OR NOT EXISTS(SELECT FROM site_settings WHERE guest_content IN ('none','local'))) \
    AND ($2::text IS NULL OR NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id))))";

pub async fn icon(Path((account, name)): Path<(String, String)>, headers: HeaderMap) -> Response {
    let denied = StatusCode::NOT_FOUND.into_response();
    if !config().federation_enabled
        || !config().remote_media_proxy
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
    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(row) = diesel::sql_query(ICON_SQL)
        .bind::<Text, _>(&account)
        .bind::<Nullable<Text>, _>(viewer.as_deref())
        .get_result::<IconRow>(&mut conn)
        .await
    else {
        return denied;
    };
    // The tag has to back a `:shortcode:` this account actually shows, and the
    // name may not be claimed by two tags carrying different icons.
    let Ok(actor) = Url::parse(&row.actor_uri) else {
        return denied;
    };
    let icon = row
        .tags
        .as_ref()
        .and_then(|tags| accepted_icons(tags, &actor, &local).remove(&name))
        .flatten();
    let Some(icon) = icon.filter(|_| {
        shortcodes(&row.display_name)
            .iter()
            .any(|code| *code == name)
    }) else {
        return denied;
    };
    if !federation::policy::allowed(&mut conn, &icon, false)
        .await
        .unwrap_or(false)
    {
        return denied;
    }
    drop(conn);
    match super::fetch_remote_icon(icon.as_str(), ICON_CACHE).await {
        Ok(response) => response,
        Err(_) => denied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn urls(names: &str) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        visit_emoji_shortcodes(names, |start, code| {
            found.push((start, format!(":{code}:")))
        });
        found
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
