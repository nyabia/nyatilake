use super::{
    accounts::UserRow,
    auth, db, feeds, note_access,
    schema::{accounts, blocks, federation_objects, follows, mutes, notes},
    sql::{coalesce_text, federation_has_rule, lower},
};
use crate::models::{
    account::Account,
    search::{SearchKind, SearchResults, NOTE_SEARCH_URL_LIMIT},
};
use diesel::{
    prelude::*,
    sql_types::{Bool, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::HashSet;
use url::Url;

pub async fn find(
    q: String,
    kind: SearchKind,
    before: Option<String>,
) -> Result<SearchResults, ServerFnError> {
    let user = auth::require_user().await?;
    let term = q.trim();
    let url = if kind == SearchKind::Notes {
        note_search_url(term)
    } else {
        None
    };
    if url.is_none()
        && (!(2..=100).contains(&term.trim_start_matches('@').chars().count())
            || term.split_whitespace().count() > 8)
    {
        return Err(auth::error(
            400,
            "검색어는 2~100자, 여덟 단어 이내로 입력해 주세요.",
        ));
    }
    if before.as_ref().is_some_and(|id| id.len() > 64) {
        return Err(auth::error(400, "검색 위치가 올바르지 않습니다."));
    }

    let mut conn = db::connection().await?;
    if kind == SearchKind::Notes {
        let query = matching_notes(&user.id, term, url);
        let page = feeds::page(&mut conn, query, before, Some(&user.id)).await?;

        return Ok(SearchResults {
            notes: page.items,
            next_cursor: page.next_cursor,
            ..Default::default()
        });
    }

    let mut query = visible_accounts(&user.id);
    let handle = term.trim_start_matches('@').to_lowercase();

    if let Some((name, host)) = handle.split_once('@') {
        query = query
            .filter(accounts::username.eq(name.to_owned()))
            .filter(accounts::host.eq(host.to_owned()));
    } else if term.starts_with('@') {
        query = query.filter(accounts::username.eq(handle));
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
        .limit(21)
        .select(UserRow::as_select())
        .load::<UserRow>(&mut conn)
        .await
        .map_err(db::internal)?;

    let more = rows.len() > 20;
    rows.truncate(20);
    let next_cursor = more.then(|| rows.last().expect("non-empty page").id.clone());

    Ok(SearchResults {
        accounts: with_relationships(&mut conn, &user.id, &rows).await?,
        next_cursor,
        ..Default::default()
    })
}

fn note_search_url(term: &str) -> Option<Url> {
    if term.len() > NOTE_SEARCH_URL_LIMIT
        || term
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    Url::parse(term).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
    })
}

fn matching_notes(
    viewer: &str,
    term: &str,
    url: Option<Url>,
) -> notes::BoxedQuery<'static, diesel::pg::Pg> {
    let muted = mutes::table
        .filter(mutes::muter_id.eq(viewer.to_owned()))
        .select(mutes::muted_id);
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

    let query = note_access::visible_notes(Some(viewer))
        .filter(notes::author_id.ne_all(muted))
        .filter(notes::visibility.ne("home").or(eligible_author()))
        .filter(
            diesel::dsl::not(diesel::dsl::exists(
                accounts::table
                    .filter(accounts::id.eq(notes::author_id))
                    .filter(federation_has_rule(accounts::host, "silenced")),
            ))
            .or(eligible_author()),
        );

    if let Some(url) = url {
        let stored = federation_objects::table
            .find(String::from(url))
            .select(federation_objects::note_id);
        return query
            .filter(notes::id.eq_any(stored))
            .filter(notes::pure_renote.eq(false));
    }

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
    rows: &[UserRow],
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
    Ok(accounts)
}

pub async fn suggest_mentions(query: String) -> Result<Vec<Account>, ServerFnError> {
    let viewer = auth::require_user().await?;
    let handle = query.trim().trim_start_matches('@').to_ascii_lowercase();
    if handle.is_empty() || handle.len() > 320 || handle.chars().any(char::is_whitespace) {
        return Ok(Vec::new());
    }

    let mut candidates = visible_accounts(&viewer.id);

    if let Some((username, host)) = handle.split_once('@') {
        let local = url::Url::parse(&super::federation::origin()).map_err(db::internal)?;
        let local_host = local[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
        candidates = candidates
            .filter(accounts::username.eq(username.to_owned()))
            .filter(
                lower(coalesce_text(accounts::host, local_host.clone())).like(escaped_prefix(host)),
            );
    } else {
        candidates = candidates.filter(lower(accounts::username).like(escaped_prefix(&handle)));
    }

    let mut conn = db::connection().await?;
    let rows = candidates
        .order((
            accounts::username.asc(),
            accounts::host.asc().nulls_first(),
            accounts::id.asc(),
        ))
        .limit(8)
        .select(UserRow::as_select())
        .load(&mut conn)
        .await
        .map_err(db::internal)?;

    let mut accounts = with_relationships(&mut conn, &viewer.id, &rows).await?;
    let remote_ids: Vec<_> = rows
        .iter()
        .filter(|row| row.host.is_some())
        .map(|row| row.id.as_str())
        .collect();
    let mut avatars =
        super::federation::actor::cached_avatar_urls(&mut conn, Some(&viewer.id), &remote_ids)
            .await
            .map_err(db::internal)?;
    for account in &mut accounts {
        if account.host.is_some() {
            account.avatar_url = avatars.remove(&account.id);
        } else if let Some(src) = &mut account.avatar_url {
            src.push_str("?local=true");
        }
    }
    Ok(accounts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel_async::AsyncConnection;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn exact_note_url_search_respects_followers_and_mutes() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let author = "url_search_author";
        let follower = "url_search_follower";
        let stranger = "url_search_stranger";
        let note = "url_search_note";
        let url = "https://peer.example/objects/note";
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
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_objects::table)
            .values((
                federation_objects::object_uri.eq(url),
                federation_objects::note_id.eq(note),
                federation_objects::actor_id.eq(author),
                federation_objects::raw_json.eq(serde_json::json!({ "id": url })),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let find = |viewer: &str, url: &str| {
            matching_notes(viewer, url, note_search_url(url)).select(notes::id)
        };
        assert_eq!(
            find(follower, url).load::<String>(&mut conn).await.unwrap(),
            [note]
        );
        assert!(find(stranger, url)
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
    }
}
