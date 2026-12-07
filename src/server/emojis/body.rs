mod html;

use super::super::{
    auth, config, db, federation, note_access,
    schema::{accounts, federation_actors, federation_objects, notes},
    sql::coalesce_text,
};
use crate::models::{
    emoji::{is_emoji_name, EmojiOccurrence},
    note_html::{mentions::MentionTags, HtmlBlock, HtmlBody},
};
use diesel::{
    dsl::{case_when, not},
    prelude::*,
    sql_types::Bool,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use url::Url;

#[derive(Queryable)]
struct NoteTags {
    id: String,
    visibility: String,
    actor_uri: String,
    text: String,
    is_mfm: bool,
    html: Option<String>,
    /// Declared media type of the display `content`; ActivityPub defaults it to HTML.
    content_type: Option<String>,
    object_uri: Option<String>,
    tags: Option<Value>,
}

async fn load(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
    include_text: bool,
) -> QueryResult<Vec<NoteTags>> {
    use federation_objects as o;
    use notes as n;
    let raw = o::raw_json;
    let tags = || raw.retrieve_as_object("tag").nullable();
    let project_content = || {
        not(n::is_mfm).or((!include_text)
            .into_sql::<Bool>()
            .and(n::text.like("%@%"))
            .and(tags().is_not_null()))
    };
    n::table
        .inner_join(o::table.on(o::note_id.eq(n::id).and(o::actor_id.eq(n::author_id))))
        .inner_join(federation_actors::table.on(federation_actors::account_id.eq(n::author_id)))
        .inner_join(accounts::table.on(accounts::id.eq(n::author_id)))
        .filter(n::id.eq_any(ids))
        .filter(n::deleted_at.is_null())
        .filter(accounts::host.is_not_null())
        .select((
            n::id,
            n::visibility,
            federation_actors::actor_uri,
            case_when(include_text.into_sql::<Bool>().or(not(n::is_mfm)), n::text).otherwise(""),
            n::is_mfm,
            case_when(project_content(), raw.retrieve_as_text("content")),
            case_when(
                project_content(),
                coalesce_text(raw.retrieve_as_text("mediaType").nullable(), "text/html"),
            ),
            case_when(not(n::is_mfm), o::object_uri),
            tags(),
        ))
        .load(conn)
        .await
}

impl NoteTags {
    fn icons(&self, local: &Url) -> BTreeMap<String, Option<Url>> {
        let Ok(actor) = Url::parse(&self.actor_uri) else {
            return BTreeMap::new();
        };
        self.tags
            .as_ref()
            .map_or_else(BTreeMap::new, |tags| accepted_icons(tags, &actor, local))
    }
}

/// Remote `Emoji` tags of one emitter, keyed by shortcode. A name mapped to
/// `None` carries two tags with different icons, so it renders as plain text.
pub(super) fn accepted_icons(
    tags: &Value,
    actor: &Url,
    local: &Url,
) -> BTreeMap<String, Option<Url>> {
    let tags = tags
        .as_array()
        .map_or_else(|| std::slice::from_ref(tags), Vec::as_slice);
    let mut icons = BTreeMap::new();
    for tag in tags.iter().take(256) {
        let Some((name, url)) = note_emoji(tag, actor, local) else {
            continue;
        };
        icons
            .entry(name.to_owned())
            .and_modify(|previous: &mut Option<Url>| {
                if previous.as_ref() != Some(&url) {
                    *previous = None;
                }
            })
            .or_insert(Some(url));
    }
    icons
}

fn tag_url(value: &Value) -> Option<Url> {
    let value = value.as_str()?;
    if value.len() > 2048 || !nyatilake_mfm::is_safe_url(value) {
        return None;
    }
    Url::parse(value).ok()
}

fn note_emoji<'a>(tag: &'a Value, actor: &Url, local: &Url) -> Option<(&'a str, Url)> {
    if tag["type"] != "Emoji" || tag["icon"]["type"] != "Image" {
        return None;
    }
    let label = tag["name"].as_str()?;
    let name = crate::models::emoji::local_emoji_name(label)
        .or_else(|| is_emoji_name(label).then_some(label))?;
    if let Some(id) = tag.get("id") {
        if tag_url(id)?.origin() != actor.origin() {
            return None;
        }
    }
    let url = tag_url(&tag["icon"]["url"])?;
    (url.origin() != local.origin()).then_some((name, url))
}

pub(in crate::server) struct Resolved {
    pub names: HashSet<String>,
    pub html_emojis: Vec<EmojiOccurrence>,
    /// Typed remote HTML for a visible note body; `None` keeps the plain-text rendering.
    pub body: Option<HtmlBody>,
    pub mfm_mention_urls: BTreeMap<String, String>,
    pub mfm_mention_aliases: BTreeMap<String, Option<String>>,
}

pub(in crate::server) async fn by_note(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
) -> QueryResult<HashMap<String, Resolved>> {
    if ids.is_empty() || !config().federation_enabled {
        return Ok(HashMap::new());
    }
    let Ok(local) = Url::parse(&config().public_url) else {
        return Ok(HashMap::new());
    };
    let rows: Vec<_> = load(conn, ids, false)
        .await?
        .into_iter()
        .map(|row| {
            let declared = row
                .tags
                .as_ref()
                .map(MentionTags::declared)
                .unwrap_or_default();
            (row, declared)
        })
        .collect();
    let local_host =
        local[url::Position::BeforeHost..url::Position::AfterPort].to_ascii_lowercase();
    let origin = format!("{}://{}", local.scheme(), local.authority());

    // One batched known-account lookup for every mention tag on the page.
    let mut hrefs: Vec<_> = rows
        .iter()
        .flat_map(|(_, declared)| declared.iter().map(|(href, _)| href.as_str()))
        .collect();
    hrefs.sort_unstable();
    hrefs.dedup();
    let known = known_accounts_by_uri(conn, &hrefs, &origin).await?;

    Ok(rows
        .into_iter()
        .map(|(row, declared)| {
            let names: HashSet<_> = row
                .icons(&local)
                .into_iter()
                .filter_map(|(name, url)| url.map(|_| name))
                .collect();
            let display_html = row.content_type.as_deref().is_some_and(|kind| {
                kind.split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("text/html")
            });
            let actor = Url::parse(&row.actor_uri).ok();
            let author_host = actor
                .as_ref()
                .map(|actor| &actor[url::Position::BeforeHost..url::Position::AfterPort]);
            let mentions = || MentionTags::bind(&declared, &known, author_host, &local_host);
            let mut mfm_mention_aliases = BTreeMap::new();
            if row.is_mfm {
                for (href, name) in &declared {
                    let Some(label) = name.as_deref().and_then(|name| {
                        crate::models::note_html::mention_acct(name, author_host, &local_host)
                    }) else {
                        continue;
                    };
                    let Some(account) = known.get(href) else {
                        continue;
                    };
                    let handle = account.as_ref().map(|acct| acct.to_ascii_lowercase());
                    mfm_mention_aliases
                        .entry(label)
                        .and_modify(|previous| {
                            if *previous != handle {
                                *previous = None;
                            }
                        })
                        .or_insert(handle);
                }
            }
            let mfm_mention_urls = if row.is_mfm && display_html && !declared.is_empty() {
                row.html
                    .as_deref()
                    .map(|source| mentions().mfm_profile_urls(source))
                    .unwrap_or_default()
            } else {
                BTreeMap::new()
            };
            let (html_emojis, body) = match &row.html {
                _ if row.is_mfm => (Vec::new(), None),
                Some(source) if display_html && row.object_uri.is_some() => {
                    let plausible_source = row.text.rsplit_once("\n\n").is_some_and(|(_, tail)| {
                        !tail.is_empty() && !tail.contains('\n') && nyatilake_mfm::is_safe_url(tail)
                    });
                    let (html_emojis, quote_source) = if names.is_empty() && !plausible_source {
                        (Vec::new(), None)
                    } else {
                        html::projection(source, &row.text, |name| names.contains(name))
                    };

                    let body = row
                        .object_uri
                        .as_deref()
                        .and_then(|uri| Url::parse(uri).ok())
                        .and_then(|base| {
                            HtmlBody::parse(source, &base, |name| names.contains(name), &mentions())
                        })
                        .map(|mut body| {
                            if let Some(url) = quote_source {
                                body.blocks.push(HtmlBlock::Source { url });
                            }
                            body
                        });
                    (html_emojis, body)
                }
                Some(source) => (
                    html::occurrences(source, &row.text, |name| names.contains(name)),
                    None,
                ),
                None => (Vec::new(), None),
            };
            (
                row.id,
                Resolved {
                    names,
                    html_emojis,
                    body,
                    mfm_mention_urls,
                    mfm_mention_aliases,
                },
            )
        })
        .collect())
}

/// Batch-bind exact mention hrefs to accounts this instance already knows, no
/// network, all indexed lookups: remote accounts by the stored
/// `federation_actors.actor_uri` alone (a Person's `url` is unverified and can
/// name any domain; Mastodon puts that web URL in the tag `name`, which the
/// declared-name path already covers), local accounts by our own canonical
/// federation id (`/ap/actors/<id>`) or our own profile route (`/users/<name>`),
/// recognized only after splitting this instance's origin and prefix off the
/// href. An href two different accounts claim fails closed: the entry survives
/// with no acct, so the label renders without a link.
async fn known_accounts_by_uri(
    conn: &mut AsyncPgConnection,
    hrefs: &[&str],
    origin: &str,
) -> QueryResult<BTreeMap<String, Option<String>>> {
    let mut rows = Vec::new();
    if !hrefs.is_empty() {
        rows.extend(
            federation_actors::table
                .inner_join(accounts::table.on(accounts::id.eq(federation_actors::account_id)))
                .filter(federation_actors::actor_uri.eq_any(hrefs))
                .filter(accounts::is_suspended.eq(false))
                .select((
                    federation_actors::actor_uri,
                    accounts::username,
                    accounts::host,
                ))
                .load::<(String, String, Option<String>)>(conn)
                .await?,
        );
    }

    let mut actor_ids: Vec<String> = Vec::new();
    let mut usernames: Vec<String> = Vec::new();
    let suffix = |href: &str, prefix: &str| -> Option<String> {
        let rest = href.strip_prefix(prefix)?;
        (!rest.is_empty() && !rest.contains('/') && !rest.contains('%'))
            .then(|| rest.to_ascii_lowercase())
    };
    let id_shape = |rest: &str| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let actor_prefix = format!("{origin}/ap/actors/");
    let users_prefix = format!("{origin}/users/");
    for href in hrefs {
        if let Some(rest) = suffix(href, &actor_prefix).filter(|rest| id_shape(rest)) {
            actor_ids.push(rest);
        } else if let Some(rest) =
            suffix(href, &users_prefix).filter(|rest| nyatilake_mfm::is_valid_acct(rest))
        {
            usernames.push(rest);
        }
    }

    if !actor_ids.is_empty() {
        rows.extend(
            accounts::table
                .filter(accounts::host.is_null())
                .filter(accounts::is_suspended.eq(false))
                .filter(accounts::id.eq_any(&actor_ids))
                .select((accounts::id, accounts::username))
                .load::<(String, String)>(conn)
                .await?
                .into_iter()
                .map(|(id, username)| (format!("{actor_prefix}{id}"), username, None)),
        );
    }
    if !usernames.is_empty() {
        rows.extend(
            accounts::table
                .filter(accounts::host.is_null())
                .filter(accounts::is_suspended.eq(false))
                .filter(accounts::username.eq_any(&usernames))
                .select(accounts::username)
                .load::<String>(conn)
                .await?
                .into_iter()
                .map(|username| (format!("{users_prefix}{username}"), username, None)),
        );
    }
    Ok(fold_bindings(rows))
}

/// One entry per href; a second, different handle for the same href poisons it.
fn fold_bindings(rows: Vec<(String, String, Option<String>)>) -> BTreeMap<String, Option<String>> {
    let mut claims: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (href, username, host) in rows {
        let acct = match host {
            Some(host) => format!("{username}@{}", host.to_ascii_lowercase()),
            None => username.to_ascii_lowercase(),
        };
        match claims.get_mut(&href) {
            Some(slot) => {
                if slot.as_deref() != Some(acct.as_str()) {
                    *slot = None;
                }
            }
            None => {
                claims.insert(href, Some(acct));
            }
        }
    }
    claims
}

const NOTE_ICON_CACHE: &str = "private, no-store";

pub async fn icon(Path((id, name)): Path<(String, String)>, headers: HeaderMap) -> Response {
    load_icon(&id, &name, &headers)
        .await
        .unwrap_or_else(|status| {
            (status, [(header::CACHE_CONTROL, NOTE_ICON_CACHE)]).into_response()
        })
}

async fn viewer(headers: &HeaderMap) -> Result<Option<String>, StatusCode> {
    Ok(auth::current_user_from_headers(headers)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map(|user| user.id))
}

// Everything a delivery of one note's emoji must satisfy for one viewer:
// note viewable, the tag backs this exact occurrence, source host allowed;
// yields the source URL and the note's visibility class. Used to gate the
// fill and again to gate delivery, so a flip between the two 404s.
async fn gate(
    id: &str,
    name: &str,
    viewer: Option<&str>,
    local: &Url,
) -> Result<Option<(Url, bool)>, StatusCode> {
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if !note_access::can_view_note_with(&mut conn, viewer, id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Ok(None);
    }
    let Some(note) = load(&mut conn, &[id], true)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .pop()
    else {
        return Ok(None);
    };
    let Some(url) = note.icons(local).remove(name).flatten() else {
        return Ok(None);
    };
    let present = if note.is_mfm {
        nyatilake_mfm::custom_emoji_names(&nyatilake_mfm::parse(&note.text)).contains(name)
    } else {
        note.html.as_deref().is_some_and(|source| {
            !html::occurrences(source, &note.text, |token| token == name).is_empty()
        })
    };
    if !present {
        return Ok(None);
    }
    let restricted = matches!(note.visibility.as_str(), "followers" | "specified");
    if !federation::policy::allowed(&mut conn, &url, false)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Ok(None);
    }
    Ok(Some((url, restricted)))
}

async fn load_icon(id: &str, name: &str, headers: &HeaderMap) -> Result<Response, StatusCode> {
    if !config().federation_enabled || uuid::Uuid::parse_str(id).is_err() || !is_emoji_name(name) {
        return Err(StatusCode::NOT_FOUND);
    }

    let initial = viewer(headers).await?;
    let local = Url::parse(&config().public_url).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let Some((url, restricted)) = gate(id, name, initial.as_deref(), &local).await? else {
        return Err(StatusCode::NOT_FOUND);
    };
    // With the proxy off a restricted note's icon is unavailable.
    if restricted && config().uses_public_media() {
        return Err(StatusCode::NOT_FOUND);
    }
    // Restricted copies are isolated per viewer, public ones shared.
    let scope = if restricted {
        format!("note/{id}/{}", initial.as_deref().unwrap_or("anon"))
    } else {
        format!("note/{id}")
    };
    let visibility = if restricted {
        super::super::remote_cache::Visibility::Restricted
    } else {
        super::super::remote_cache::Visibility::Public
    };
    let (fill_id, fill_name, fill_local, fetch_url) =
        (id.to_owned(), name.to_owned(), local.clone(), url.clone());
    let fill_viewer = initial.clone();
    let fill = async move {
        let upload = super::fetch_remote_icon(fetch_url).await?;
        // A public fill publishes: re-run the gate after the slow fetch so
        // a note that turned restricted never lands in the public cohort.
        if !restricted
            && !matches!(
                gate(&fill_id, &fill_name, fill_viewer.as_deref(), &fill_local).await?,
                Some((_, false))
            )
        {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok(upload)
    };
    let cached =
        super::super::remote_cache::get_or_fill(&scope, url.as_str(), visibility, fill).await?;
    // Deliver only on an identical view: same viewer, same visibility
    // class, same source URL.
    let current = gate(id, name, initial.as_deref(), &local).await?;
    let after = viewer(headers).await?;
    let deliverable = after == initial
        && matches!(&current,
            Some((current_url, current_restricted))
                if *current_restricted == restricted && current_url == &url);
    if !deliverable {
        return Err(StatusCode::NOT_FOUND);
    }
    cached
        .respond(headers, !restricted && config().uses_public_media())
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel_async::AsyncConnection;
    use serde_json::json;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn note_projection_keeps_bounded_fields_on_the_matching_remote_author() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values(
                [
                    ("body_author", Some("peer.example")),
                    ("local_author", None),
                ]
                .map(|(id, host)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(id),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(host),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_actors::table)
            .values(["body_author", "local_author"].map(|id| {
                (
                    federation_actors::account_id.eq(id),
                    federation_actors::actor_uri.eq(format!("https://peer.example/{id}")),
                    federation_actors::inbox_uri.eq("https://peer.example/inbox"),
                    federation_actors::raw_json.eq(json!({})),
                )
            }))
            .execute(&mut conn)
            .await
            .unwrap();
        let fixtures = [
            ("body_html", "body_author", "body_author"),
            ("body_mfm", "body_author", "body_author"),
            ("body_deleted", "body_author", "body_author"),
            ("body_forged", "body_author", "local_author"),
            ("body_local", "local_author", "local_author"),
        ];
        let mention = "@tester@mention.example";
        let mention_html = r#"<a class="u-url mention" href="https://mention.example/@tester">@tester@mention.example</a>"#;
        let mention_tags = json!([{
            "type": "Mention", "name": mention, "href": "https://mention.example/users/opaque"
        }]);
        diesel::insert_into(notes::table)
            .values(fixtures.map(|(id, author, _)| {
                (
                    notes::id.eq(id),
                    notes::author_id.eq(author),
                    notes::audience_id.eq(author),
                    notes::text.eq(if id == "body_mfm" {
                        mention
                    } else {
                        "body fallback"
                    }),
                    notes::request_id.eq(id),
                    notes::visibility.eq("public"),
                    notes::is_mfm.eq(id == "body_mfm"),
                )
            }))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(notes::table.find("body_deleted"))
            .set(notes::deleted_at.eq(diesel::dsl::now))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_objects::table)
            .values(fixtures.map(|(id, _, issuer)| {
                (
                    federation_objects::object_uri.eq(format!("https://peer.example/{id}")),
                    federation_objects::note_id.eq(id),
                    federation_objects::actor_id.eq(issuer),
                    federation_objects::raw_json.eq(if id == "body_mfm" {
                        json!({"content": mention_html, "tag": &mention_tags})
                    } else {
                        json!({"content": "<p>body</p>", "tag": []})
                    }),
                )
            }))
            .execute(&mut conn)
            .await
            .unwrap();
        let ids = fixtures.map(|(id, ..)| id);
        let mut rows = load(&mut conn, &ids, false).await.unwrap();
        rows.sort_unstable_by(|first, second| first.id.cmp(&second.id));
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            ["body_html", "body_mfm"]
        );
        let html = &rows[0];
        assert_eq!(html.text, "body fallback");
        assert_eq!(html.html.as_deref(), Some("<p>body</p>"));
        assert_eq!(html.content_type.as_deref(), Some("text/html"));
        assert_eq!(
            html.object_uri.as_deref(),
            Some("https://peer.example/body_html")
        );
        assert_eq!(html.tags, Some(json!([])));
        let mfm = &rows[1];
        assert!(mfm.text.is_empty() && mfm.object_uri.is_none());
        assert_eq!(mfm.html.as_deref(), Some(mention_html));
        assert_eq!(mfm.content_type.as_deref(), Some("text/html"));
        assert_eq!(mfm.tags.as_ref(), Some(&mention_tags));
        let icon_gate = load(&mut conn, &["body_mfm"], true)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(icon_gate.text, mention);
        assert!(icon_gate.html.is_none());
    }

    #[test]
    fn validates_icons_against_the_note_author_and_rejects_ambiguous_tags() {
        let local = Url::parse("https://local.example").unwrap();
        let actor = Url::parse("https://peer.example/users/cat").unwrap();
        let emoji = |identity: &str, icon: &str| json!({"type":"Emoji","name":":cat:","id":identity,"icon":{"type":"Image","url":icon}});

        let good = emoji(
            "https://peer.example/emojis/cat",
            "https://cdn.example/cat.gif",
        );
        let other = emoji(
            "https://other.example/emojis/cat",
            "https://cdn.example/cat.gif",
        );
        let local_asset = emoji(
            "https://peer.example/emojis/cat",
            "https://local.example/emoji-icons/cat",
        );

        assert_eq!(note_emoji(&good, &actor, &local).unwrap().0, "cat");
        assert!(note_emoji(&other, &actor, &local).is_none());
        assert!(note_emoji(&local_asset, &actor, &local).is_none());

        let tags = NoteTags {
            actor_uri: actor.to_string(),
            id: String::new(),
            visibility: "public".to_owned(),
            text: String::new(),
            is_mfm: true,
            html: None,
            content_type: None,
            object_uri: None,
            tags: Some(json!([
                good,
                emoji(
                    "https://peer.example/emojis/cat",
                    "https://cdn.example/another.gif"
                )
            ])),
        };
        assert_eq!(tags.icons(&local).remove("cat"), Some(None));
    }

    #[test]
    fn mention_bindings_route_one_account_and_fail_closed_on_conflicts() {
        let remote = |href: &str, name: &str, host: &str| {
            (href.to_owned(), name.to_owned(), Some(host.to_owned()))
        };
        let local = |href: &str, name: &str| (href.to_owned(), name.to_owned(), None);
        let claims = fold_bindings(vec![
            remote("https://peer.example/ap/actor/1", "Cat", "PEER.EXAMPLE"),
            local("https://lake.test/ap/actors/abc", "Frog"),
            local("https://lake.test/users/frog", "Frog"),
            remote("https://clash.test/a", "One", "one.test"),
            remote("https://clash.test/a", "Two", "two.test"),
        ]);
        assert_eq!(
            claims.get("https://peer.example/ap/actor/1"),
            Some(&Some("Cat@peer.example".to_owned()))
        );
        assert_eq!(
            claims.get("https://lake.test/ap/actors/abc"),
            Some(&Some("frog".to_owned()))
        );
        assert_eq!(
            claims.get("https://lake.test/users/frog"),
            Some(&Some("frog".to_owned()))
        );
        // Two accounts claim one href: the entry stays, the acct does not.
        assert_eq!(claims.get("https://clash.test/a"), Some(&None));
        assert_eq!(claims.get("https://absent.test/"), None);
    }
}
