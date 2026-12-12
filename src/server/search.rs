use super::{
    accounts::AccountRow,
    auth, db, feeds, note_access,
    schema::{accounts, blocks, federation_objects, follows, mutes, notes},
    sql::{coalesce_text, federation_has_rule, lower},
};
use crate::models::{
    account::{Account, AvatarSubject},
    search::{
        note_search_url, MentionSuggestion, SearchKind, SearchResults, MAX_SEARCH_TERM_CHARS,
        MENTION_SUGGESTION_LIMIT,
    },
};
use diesel::{
    prelude::*,
    sql_types::{Bool, Jsonb, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::{HashMap, HashSet};
use url::Url;

const MIN_SEARCH_TERM_CHARS: usize = 2;
const MAX_SEARCH_WORDS: usize = 8;

diesel::define_sql_function! {
    fn federation_note_web_url(object: Jsonb) -> Nullable<Text>;
}

pub async fn find(
    viewer: &str,
    q: String,
    kind: SearchKind,
    before: Option<String>,
) -> Result<SearchResults, ServerFnError> {
    let term = q.trim();
    let url = if kind == SearchKind::Notes {
        note_search_url(term)
    } else {
        None
    };
    if url.is_none()
        && (!(MIN_SEARCH_TERM_CHARS..=MAX_SEARCH_TERM_CHARS)
            .contains(&term.trim_start_matches('@').chars().count())
            || term.split_whitespace().nth(MAX_SEARCH_WORDS).is_some())
    {
        return Err(auth::error(
            400,
            "검색어는 2~100자, 여덟 단어 이내로 입력해 주세요.",
        ));
    }
    if before
        .as_ref()
        .is_some_and(|id| id.len() > feeds::MAX_CURSOR_BYTES)
    {
        return Err(auth::error(400, "검색 위치가 올바르지 않습니다."));
    }

    let mut conn = db::connection().await?;
    if kind == SearchKind::Notes {
        let readable = searchable_notes(viewer);
        let query = if let Some(url) = url {
            let origin = Url::parse(&super::federation::origin()).map_err(db::internal)?;
            note_url_matches(readable, url, &origin)
        } else {
            matching_notes(readable, viewer, term)
        };
        let page = feeds::page(&mut conn, query, before, Some(viewer)).await?;

        return Ok(SearchResults {
            notes: page.items,
            next_cursor: page.next_cursor,
            ..Default::default()
        });
    }

    let mut query = visible_accounts(viewer);
    let handle = term.trim_start_matches('@').to_lowercase();

    if let Some((name, host)) = handle.split_once('@') {
        query = query
            .filter(lower(accounts::username).eq(name.to_owned()))
            .filter(lower(accounts::host.assume_not_null()).eq(host.to_owned()));
    } else if term.starts_with('@') {
        query = query.filter(lower(accounts::username).eq(handle));
    } else {
        let prefix = escaped_prefix(&handle);
        query = query.filter(
            lower(accounts::username)
                .like(prefix.clone())
                .or(lower(accounts::display_name).like(prefix)),
        );
    }

    if let Some(cursor) = before {
        query = query.filter(accounts::id.lt(cursor));
    }

    let mut rows = query
        .order(accounts::id.desc())
        .limit(feeds::PAGE_SIZE + 1)
        .select(AccountRow::as_select())
        .load::<AccountRow>(&mut conn)
        .await
        .map_err(db::internal)?;

    let next_cursor = if rows.len() > feeds::PAGE_SIZE as usize {
        rows.truncate(feeds::PAGE_SIZE as usize);
        rows.last().map(|row| row.id.clone())
    } else {
        None
    };

    Ok(SearchResults {
        accounts: with_relationships(&mut conn, viewer, &rows).await?,
        next_cursor,
        ..Default::default()
    })
}

fn note_url_matches(
    query: notes::BoxedQuery<'static, diesel::pg::Pg>,
    url: Url,
    local_origin: &Url,
) -> notes::BoxedQuery<'static, diesel::pg::Pg> {
    if url.origin() == local_origin.origin() {
        if url.query().is_none() {
            let id = |prefix| {
                url.path().strip_prefix(prefix).filter(|id| {
                    !id.is_empty()
                        && id.len() <= 128
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                })
            };
            if let Some(id) = id("/notes/").or_else(|| id("/app/note/")) {
                return query.filter(notes::id.eq_any(super::posts::thread::note_ids_for_path(id)));
            }
            if let Some(id) = id("/ap/notes/") {
                return query
                    .filter(notes::id.eq(id.to_owned()))
                    .filter(
                        notes::author_id.eq_any(
                            accounts::table
                                .filter(accounts::host.is_null())
                                .select(accounts::id),
                        ),
                    )
                    .filter(notes::misskey_id.is_null());
            }
        }
        return query.filter(false.into_sql::<Bool>());
    }

    let origin_prefix = escaped_prefix(&format!("{}/", url.origin().ascii_serialization()));
    let uri = String::from(url);
    let canonical = || federation_objects::table.find(uri.clone());
    let aliases = federation_objects::table
        .filter(federation_note_web_url(federation_objects::raw_json).eq(uri.clone()))
        .filter(federation_objects::object_uri.like(origin_prefix))
        .select(federation_objects::note_id);

    query.filter(
        notes::id
            .eq_any(canonical().select(federation_objects::note_id))
            .or(diesel::dsl::not(diesel::dsl::exists(canonical())).and(notes::id.eq_any(aliases))),
    )
}

fn searchable_notes(viewer: &str) -> notes::BoxedQuery<'static, diesel::pg::Pg> {
    let muted = mutes::table
        .filter(mutes::muter_id.eq(viewer.to_owned()))
        .select(mutes::muted_id);
    note_access::visible_notes(Some(viewer)).filter(notes::author_id.ne_all(muted))
}

fn matching_notes(
    query: notes::BoxedQuery<'static, diesel::pg::Pg>,
    viewer: &str,
    term: &str,
) -> notes::BoxedQuery<'static, diesel::pg::Pg> {
    let followed_authors = || {
        follows::table
            .filter(follows::follower_id.eq(viewer.to_owned()))
            .select(follows::followee_id)
    };
    let eligible_author = || {
        notes::author_id
            .eq(viewer.to_owned())
            .or(notes::author_id.eq_any(followed_authors()))
    };

    let query = query
        .filter(notes::visibility.ne("home").or(eligible_author()))
        .filter(
            diesel::dsl::not(diesel::dsl::exists(
                accounts::table
                    .filter(accounts::id.eq(notes::author_id))
                    .filter(federation_has_rule(accounts::host, "silenced")),
            ))
            .or(eligible_author()),
        );

    #[expect(clippy::disallowed_methods, reason = "match both indexed PostgreSQL tsvector expressions with bound search terms")]
    let matches_text = diesel::dsl::sql::<Bool>(
        "notes.id IN (
            SELECT id FROM notes
            WHERE deleted_at IS NULL AND NOT pure_renote
              AND to_tsvector('pg_catalog.simple', text || ' ' || coalesce(cw,'')) @@ search_terms(",
    )
    .bind::<Text, _>(term.to_owned())
    .sql(") UNION ALL SELECT note_id FROM note_history
           WHERE to_tsvector('pg_catalog.simple', coalesce(title,'')) @@ search_terms(")
    .bind::<Text, _>(term.to_owned())
    .sql("))");
    query.filter(matches_text)
}

fn visible_accounts(viewer: &str) -> accounts::BoxedQuery<'static, diesel::pg::Pg> {
    let viewer = viewer.to_owned();
    accounts::table
        .filter(accounts::is_suspended.eq(false))
        .filter(diesel::dsl::not(federation_has_rule(
            accounts::host,
            "blocked",
        )))
        .filter(
            accounts::id.ne_all(
                blocks::table
                    .filter(blocks::blocker_id.eq(viewer.clone()))
                    .select(blocks::blocked_id),
            ),
        )
        .filter(
            accounts::id.ne_all(
                blocks::table
                    .filter(blocks::blocked_id.eq(viewer.clone()))
                    .select(blocks::blocker_id),
            ),
        )
        .filter(
            accounts::id.ne_all(
                mutes::table
                    .filter(mutes::muter_id.eq(viewer))
                    .select(mutes::muted_id),
            ),
        )
        .into_boxed()
}

fn escaped_prefix(handle: &str) -> String {
    format!(
        "{}%",
        handle
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

async fn with_relationships(
    conn: &mut AsyncPgConnection,
    viewer: &str,
    rows: &[AccountRow],
) -> Result<Vec<Account>, ServerFnError> {
    let ids: Vec<_> = rows.iter().map(|row| row.id.as_str()).collect();
    let following: HashSet<_> = follows::table
        .filter(follows::follower_id.eq(viewer))
        .filter(follows::followee_id.eq_any(ids))
        .select(follows::followee_id)
        .load::<String>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();
    let mut accounts: Vec<Account> = rows
        .iter()
        .map(|row| row.account(following.contains(&row.id)))
        .collect();
    super::emojis::name::apply(conn, accounts.iter_mut())
        .await
        .map_err(db::internal)?;
    super::federation::actor::apply_remote_avatars(conn, Some(viewer), &mut accounts).await;
    Ok(accounts)
}

pub async fn suggest_mentions(
    viewer: &str,
    query: String,
) -> Result<Vec<MentionSuggestion>, ServerFnError> {
    let handle = query.trim().trim_start_matches('@').to_ascii_lowercase();
    if handle.is_empty()
        || handle.len() > nyatilake_mfm::MAX_ACCT_BYTES
        || handle.chars().any(char::is_whitespace)
    {
        return Ok(Vec::new());
    }

    let local_host = if handle.contains('@') {
        let local = url::Url::parse(&super::federation::origin()).map_err(db::internal)?;
        local[url::Position::BeforeHost..url::Position::AfterPort].to_owned()
    } else {
        String::new()
    };
    let candidates = mention_candidates(viewer, &handle, &local_host);

    let mut conn = db::connection().await?;
    let rows = candidates
        .order((
            accounts::username.asc(),
            accounts::host.asc().nulls_first(),
            accounts::id.asc(),
        ))
        .limit(MENTION_SUGGESTION_LIMIT as i64)
        .select(MentionCandidate::as_select())
        .load::<MentionCandidate>(&mut conn)
        .await
        .map_err(db::internal)?;

    let remote_ids: Vec<_> = rows
        .iter()
        .filter(|row| row.host.is_some())
        .map(|row| row.id.as_str())
        .collect();
    let mut avatars =
        super::federation::actor::cached_avatar_urls(&mut conn, Some(viewer), &remote_ids)
            .await
            .map_err(db::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| row.into_suggestion(&mut avatars))
        .collect())
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = accounts, check_for_backend(diesel::pg::Pg))]
struct MentionCandidate {
    id: String,
    username: String,
    display_name: String,
    host: Option<String>,
    avatar_media_id: Option<String>,
    extension_properties: serde_json::Value,
}

impl MentionCandidate {
    fn into_suggestion(self, remote_avatars: &mut HashMap<String, String>) -> MentionSuggestion {
        let avatar_url = if self.host.is_some() {
            remote_avatars.remove(&self.id)
        } else {
            self.avatar_media_id
                .as_deref()
                .map(super::accounts::media_url)
        };
        let avatar = AvatarSubject::new(
            &self.username,
            &self.display_name,
            avatar_url,
            self.host,
            super::federation::properties::public_projection(&self.extension_properties),
        );
        MentionSuggestion {
            username: self.username,
            display_name: self.display_name,
            avatar,
        }
    }
}

fn mention_candidates(
    viewer: &str,
    handle: &str,
    local_host: &str,
) -> accounts::BoxedQuery<'static, diesel::pg::Pg> {
    let candidates = visible_accounts(viewer);
    if let Some((username, host)) = handle.split_once('@') {
        candidates
            .filter(lower(accounts::username).eq(username.to_owned()))
            .filter(
                lower(coalesce_text(accounts::host, local_host.to_owned()))
                    .like(escaped_prefix(host)),
            )
    } else {
        candidates.filter(lower(accounts::username).like(escaped_prefix(handle)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel_async::AsyncConnection;

    #[test]
    fn suggestion_preserves_public_avatar_properties_and_handle() {
        let suggestion = MentionCandidate {
            id: "candidate".into(),
            username: "Cat".into(),
            display_name: "Cat".into(),
            host: Some("example.test".into()),
            avatar_media_id: None,
            extension_properties: serde_json::json!({
                "https://misskey-hub.net/ns#isCat": true,
                "https://example.test/ns#decoration": "star",
                "password_hash": "secret",
                "https://example.test/ns#nested": {"secret": true}
            }),
        }
        .into_suggestion(&mut HashMap::new());
        assert_eq!(suggestion.handle(), "Cat@example.test");
        assert_eq!(
            suggestion
                .avatar
                .extension_properties
                .get("https://misskey-hub.net/ns#isCat"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            suggestion
                .avatar
                .extension_properties
                .get("https://example.test/ns#decoration"),
            Some(&serde_json::json!("star"))
        );
        assert!(!suggestion
            .avatar
            .extension_properties
            .contains_key("password_hash"));
        assert!(!suggestion
            .avatar
            .extension_properties
            .contains_key("https://example.test/ns#nested"));
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn mention_suggestions_match_mixed_case_username_with_host() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq("suggest_mixed_case"),
                accounts::username.eq("MixedCase"),
                accounts::display_name.eq("Mixed Case"),
                accounts::host.eq(Some("example.test")),
                accounts::password_hash.eq("!"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let ids = mention_candidates("suggest_viewer", "mixedcase@example", "local.test")
            .select(accounts::id)
            .load::<String>(&mut conn)
            .await
            .unwrap();
        assert!(ids.contains(&"suggest_mixed_case".to_owned()));
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn exact_note_urls_project_only_readable_local_and_canonical_aliases() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let author = "url_search_author";
        let follower = "url_search_follower";
        let stranger = "url_search_stranger";
        let note = "url_search_note";
        let url = "https://peer.example/objects/note";
        let web_url = "https://peer.example/@author/note";
        let local_origin = Url::parse("https://local.example/").unwrap();
        diesel::insert_into(accounts::table)
            .values(
                [
                    (author, Some("peer.example")),
                    (follower, None),
                    (stranger, None),
                ]
                .map(|(id, host)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(id),
                        accounts::host.eq(host),
                        accounts::password_hash.eq("!"),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();

        diesel::insert_into(follows::table)
            .values((
                follows::follower_id.eq(follower),
                follows::followee_id.eq(author),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(note),
                notes::author_id.eq(author),
                notes::audience_id.eq(author),
                notes::text.eq("unrelated body text"),
                notes::visibility.eq("followers"),
                notes::request_id.eq(url),
                notes::local_author.eq(false),
                notes::misskey_id.eq("old_local_note"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_objects::table)
            .values((
                federation_objects::object_uri.eq(url),
                federation_objects::note_id.eq(note),
                federation_objects::actor_id.eq(author),
                federation_objects::raw_json.eq(serde_json::json!({
                    "id": url, "url": { "type": "Link", "href": web_url }
                })),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let find = |viewer: &str, url: &str| {
            note_url_matches(
                searchable_notes(viewer),
                note_search_url(url).unwrap(),
                &local_origin,
            )
            .select(notes::id)
        };
        for address in [
            url,
            web_url,
            "https://local.example/notes/old_local_note",
            "https://local.example/app/note/old_local_note",
        ] {
            assert_eq!(
                find(follower, address)
                    .load::<String>(&mut conn)
                    .await
                    .unwrap(),
                [note]
            );
            assert!(find(stranger, address)
                .load::<String>(&mut conn)
                .await
                .unwrap()
                .is_empty());
        }
        assert!(find(follower, "https://peer.example/notes/old_local_note")
            .load::<String>(&mut conn)
            .await
            .unwrap()
            .is_empty());
        let other_url = "https://peer.example/objects/note?different";
        assert!(find(follower, other_url)
            .load::<String>(&mut conn)
            .await
            .unwrap()
            .is_empty());

        diesel::insert_into(mutes::table)
            .values((mutes::muter_id.eq(follower), mutes::muted_id.eq(author)))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(find(follower, url)
            .load::<String>(&mut conn)
            .await
            .unwrap()
            .is_empty());

        let forged_url = "https://elsewhere.example/fake";
        diesel::update(federation_objects::table.find(url))
            .set(federation_objects::raw_json.eq(serde_json::json!({"url":forged_url})))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(notes::table.find(note))
            .set(notes::visibility.eq("home"))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(find(stranger, forged_url)
            .load::<String>(&mut conn)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            find(stranger, url).load::<String>(&mut conn).await.unwrap(),
            [note]
        );
        assert!(
            matching_notes(searchable_notes(stranger), stranger, "unrelated")
                .select(notes::id)
                .load::<String>(&mut conn)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
