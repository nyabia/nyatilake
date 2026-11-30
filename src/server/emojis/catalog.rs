use crate::{
    models::{is_emoji_name, EmojiPage},
    server::{
        auth, db,
        schema::{custom_emojis, misskey_emoji_assets, misskey_public_emojis},
    },
};
use diesel::{
    dsl::{exists, not},
    prelude::*,
    sql_types::{Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

#[diesel::dsl::auto_type]
pub(super) fn available() -> _ {
    custom_emojis::archive_override
        .or(not(exists(
            misskey_emoji_assets::table
                .filter(misskey_emoji_assets::host.is_null())
                .filter(misskey_emoji_assets::name.eq(custom_emojis::name)),
        )))
        .or(exists(
            misskey_public_emojis::table.filter(misskey_public_emojis::name.eq(custom_emojis::name)),
        ))
}

pub async fn list(after: Option<String>, q: Option<String>) -> Result<EmojiPage, ServerFnError> {
    let term = q.as_deref().map(str::trim).filter(|term| !term.is_empty());
    if term.is_some_and(|term| term.chars().count() > 100) {
        return Ok(EmojiPage { names: vec![], categories: Default::default(), next_cursor: None });
    }
    let mut conn = db::connection().await?;
    load_page(&mut conn, after.as_deref().unwrap_or_default(), term)
        .await
        .map_err(db::internal)
}

#[derive(QueryableByName)]
struct CatalogRow {
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Nullable<Text>)]
    category: Option<String>,
}

async fn load_page(conn: &mut AsyncPgConnection, after: &str, term: Option<&str>) -> QueryResult<EmojiPage> {
    const PAGE_SIZE: usize = 32;
    // Match literal substrings inside individual aliases, never across array elements.
    // The same snapshot determines visibility, category fallback, and pagination.
    #[expect(clippy::disallowed_methods, reason = "Diesel cannot use correlated unnest in FROM; search and page visibility must share one statement")]
    let mut rows = diesel::sql_query(
        "SELECT c.name, CASE WHEN c.category_explicit THEN c.category ELSE coalesce(c.category, (
             SELECT nullif(btrim(e.category), '') FROM misskey_emoji_assets e
             JOIN misskey_public_emojis p ON p.name = e.name
             WHERE e.host IS NULL AND e.name = c.name
         )) END AS category
         FROM custom_emojis c
         WHERE c.name > $1
           AND (c.archive_override
                OR NOT EXISTS (SELECT FROM misskey_emoji_assets e WHERE e.host IS NULL AND e.name = c.name)
                OR EXISTS (SELECT FROM misskey_public_emojis p WHERE p.name = c.name))
           AND ($2::text IS NULL OR strpos(lower(c.name), lower($2)) > 0
                OR EXISTS (SELECT FROM unnest(c.aliases) AS a(alias) WHERE strpos(lower(a.alias), lower($2)) > 0)
                OR (NOT c.archive_override AND EXISTS (
                    SELECT FROM misskey_emoji_assets e CROSS JOIN LATERAL unnest(e.aliases) AS a(alias)
                    WHERE e.host IS NULL AND e.name = c.name AND strpos(lower(a.alias), lower($2)) > 0
                )))
         ORDER BY c.name LIMIT $3",
    )
    .bind::<Text, _>(after)
    .bind::<Nullable<Text>, _>(term)
    .bind::<diesel::sql_types::BigInt, _>(PAGE_SIZE as i64 + 1)
    .load::<CatalogRow>(conn)
    .await?;
    let next_cursor = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        rows.last().map(|row| row.name.clone())
    } else {
        None
    };
    let mut categories = std::collections::BTreeMap::new();
    let names = rows
        .into_iter()
        .map(|row| {
            if let Some(category) = row.category {
                categories.insert(row.name.clone(), category);
            }
            row.name
        })
        .collect();
    Ok(EmojiPage { names, categories, next_cursor })
}

pub async fn matching_names(conn: &mut AsyncPgConnection, names: &[&str]) -> QueryResult<Vec<String>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    custom_emojis::table
        .filter(available())
        .filter(custom_emojis::name.eq_any(names))
        .order(custom_emojis::name.asc())
        .select(custom_emojis::name)
        .load(conn)
        .await
}

pub async fn find_matches(names: String) -> Result<Vec<String>, ServerFnError> {
    if names.len() > 5000 {
        return Err(auth::error(400, "이모지 이름 목록이 너무 깁니다."));
    }
    let mut names: Vec<_> = names.split(',').filter(|name| is_emoji_name(name)).collect();
    names.sort_unstable();
    names.dedup();
    let mut conn = db::connection().await?;
    matching_names(&mut conn, &names).await.map_err(db::internal)
}

pub async fn registered(conn: &mut AsyncPgConnection, name: &str) -> QueryResult<bool> {
    diesel::select(exists(custom_emojis::table.find(name).filter(available())))
        .get_result(conn)
        .await
}

#[cfg(test)]
mod tests;
