use super::{
    auth, db, posts,
    schema::{accounts, blocks, follows, mutes, notes},
    sql::{coalesce_text, federation_has_rule, lower},
};
use crate::models::{Account, SearchKind, SearchResults};
use diesel::{
    prelude::*,
    sql_types::{Bool, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::HashSet;

pub async fn find(
    q: String,
    kind: SearchKind,
    before: Option<String>,
) -> Result<SearchResults, ServerFnError> {
    let user = auth::require_user().await?;
    let term = q.trim();
    let length = term.trim_start_matches('@').chars().count();
    if !(2..=100).contains(&length) || term.split_whitespace().count() > 8 {
        return Err(auth::error(
            400,
            "검색어는 2~100자, 여덟 단어 이내로 입력해 주세요.",
        ));
    }
    if before.as_ref().is_some_and(|id| id.len() > 64) {
        return Err(auth::error(400, "검색 위치가 올바르지 않습니다."));
    }

    let mut conn = db::connection().await?;
    let muted = || {
        mutes::table
            .filter(mutes::muter_id.eq(user.id.clone()))
            .select(mutes::muted_id)
    };

    if kind == SearchKind::Notes {
        let followed_authors = || {
            follows::table
                .filter(follows::follower_id.eq(user.id.clone()))
                .select(follows::followee_id)
        };
        let eligible_author = notes::author_id
            .eq(user.id.clone())
            .or(notes::author_id.eq_any(followed_authors()));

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

        let query = posts::visible_notes(Some(&user.id))
            .filter(notes::author_id.ne_all(muted()))
            .filter(notes::visibility.ne("home").or(eligible_author))
            .filter(
                diesel::dsl::not(diesel::dsl::exists(
                    accounts::table
                        .filter(accounts::id.eq(notes::author_id))
                        .filter(federation_has_rule(accounts::host, "silenced")),
                ))
                .or(notes::author_id.eq(user.id.clone()))
                .or(notes::author_id.eq_any(followed_authors())),
            )
            .filter(matches_text);

        let page = posts::page(&mut conn, query, before, Some(&user.id)).await?;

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
        .select(db::UserRow::as_select())
        .load::<db::UserRow>(&mut conn)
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

fn visible_accounts(viewer: &str) -> accounts::BoxedQuery<'static, diesel::pg::Pg> {
    let viewer = viewer.to_owned();
    accounts::table
        .filter(accounts::is_suspended.eq(false))
        .filter(diesel::dsl::not(federation_has_rule(accounts::host, "blocked")))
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
    rows: &[db::UserRow],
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
                lower(coalesce_text(accounts::host, local_host.clone()))
                .like(escaped_prefix(host)),
            );
    } else {
        candidates = candidates.filter(
            lower(accounts::username).like(escaped_prefix(&handle)),
        );
    }

    let mut conn = db::connection().await?;
    let rows = candidates
        .order((
            accounts::username.asc(),
            accounts::host.asc().nulls_first(),
            accounts::id.asc(),
        ))
        .limit(8)
        .select(db::UserRow::as_select())
        .load(&mut conn)
        .await
        .map_err(db::internal)?;

    with_relationships(&mut conn, &viewer.id, &rows).await
}
