use super::{emoji_alias_matches, CATEGORY_MAX_CHARS};
use crate::{
    models::emoji::{is_emoji_name, EmojiPage, EmojiPickerGroup},
    server::{
        auth, db,
        schema::{
            custom_emojis, local_emoji_admin as a, misskey_emoji_assets, misskey_public_emojis,
        },
        sql::{lower, strpos},
    },
};
use diesel::{
    dsl::{exists, min, not},
    pg::Pg,
    prelude::*,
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
        .or(exists(misskey_public_emojis::table.filter(
            misskey_public_emojis::name.eq(custom_emojis::name),
        )))
}

pub async fn list(after: Option<String>, q: Option<String>) -> Result<EmojiPage, ServerFnError> {
    let term = q.as_deref().map(str::trim).filter(|term| !term.is_empty());
    if term.is_some_and(|term| term.chars().count() > 100) {
        return Ok(EmojiPage {
            names: vec![],
            categories: Default::default(),
            next_cursor: None,
        });
    }
    let mut conn = db::connection().await?;
    load_page(&mut conn, after.as_deref().unwrap_or_default(), term)
        .await
        .map_err(db::internal)
}

#[diesel::dsl::auto_type]
fn catalog_rows() -> _ {
    // The view's preview flag excludes archive-only rows and applies the same
    // archive visibility and category inheritance rules as the old listing.
    a::table.filter(a::has_preview)
}

pub async fn picker_groups() -> Result<Vec<EmojiPickerGroup>, ServerFnError> {
    let mut conn = db::connection().await?;
    load_groups(&mut conn).await.map_err(db::internal)
}

async fn load_groups(conn: &mut AsyncPgConnection) -> QueryResult<Vec<EmojiPickerGroup>> {
    let rows = catalog_rows()
        .group_by(a::category)
        .select((a::category, min(a::name).assume_not_null()))
        .order(a::category.asc().nulls_last())
        .load::<(Option<String>, String)>(conn)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(category, first_name)| EmojiPickerGroup {
            category,
            first_name,
        })
        .collect())
}

pub async fn picker_group(
    category: Option<String>,
    after: Option<String>,
) -> Result<EmojiPage, ServerFnError> {
    let mut conn = db::connection().await?;
    load_group(
        &mut conn,
        category.as_deref(),
        after.as_deref().unwrap_or_default(),
    )
    .await
}

async fn load_group(
    conn: &mut AsyncPgConnection,
    category: Option<&str>,
    after: &str,
) -> Result<EmojiPage, ServerFnError> {
    let rows = catalog_rows().into_boxed();
    let rows = match category {
        Some(category) => {
            validate_category(conn, category).await?;
            rows.filter(a::category.eq(category))
        }
        None => rows.filter(a::category.is_null()),
    };
    load_rows(conn, rows, after).await.map_err(db::internal)
}

async fn validate_category(
    conn: &mut AsyncPgConnection,
    category: &str,
) -> Result<(), ServerFnError> {
    // Imported names can exceed the editor's limit. Accept those exact values
    // only when they still identify an available group.
    if category.contains('\0')
        || (category.chars().nth(CATEGORY_MAX_CHARS).is_some()
            && !diesel::select(exists(catalog_rows().filter(a::category.eq(category))))
                .get_result::<bool>(conn)
                .await
                .map_err(db::internal)?)
    {
        return Err(auth::error(400, "이모지 분류가 올바르지 않습니다."));
    }
    Ok(())
}

async fn load_page(
    conn: &mut AsyncPgConnection,
    after: &str,
    term: Option<&str>,
) -> QueryResult<EmojiPage> {
    let mut rows = catalog_rows().into_boxed();
    if let Some(term) = term {
        // Match literal substrings inside individual aliases, never across array elements.
        rows = rows.filter(
            strpos(lower(a::name), lower(term))
                .gt(0)
                .or(emoji_alias_matches(a::aliases, lower(term)))
                .or(emoji_alias_matches(a::legacy_aliases, lower(term))),
        );
    }
    load_rows(conn, rows, after).await
}

async fn load_rows<'a>(
    conn: &mut AsyncPgConnection,
    rows: a::BoxedQuery<'a, Pg>,
    after: &'a str,
) -> QueryResult<EmojiPage> {
    const PAGE_SIZE: usize = 32;
    let mut rows = rows
        .filter(a::name.gt(after))
        .order(a::name.asc())
        .limit(PAGE_SIZE as i64 + 1)
        .select((a::name, a::category))
        .load::<(String, Option<String>)>(conn)
        .await?;
    let next_cursor = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        rows.last().map(|(name, _)| name.clone())
    } else {
        None
    };
    let mut categories = std::collections::BTreeMap::new();
    let names = rows
        .into_iter()
        .map(|(name, category)| {
            if let Some(category) = category {
                categories.insert(name.clone(), category);
            }
            name
        })
        .collect();
    Ok(EmojiPage {
        names,
        categories,
        next_cursor,
    })
}

pub async fn matching_names(
    conn: &mut AsyncPgConnection,
    names: &[&str],
) -> QueryResult<Vec<String>> {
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
    let mut names: Vec<_> = names
        .split(',')
        .filter(|name| is_emoji_name(name))
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut conn = db::connection().await?;
    matching_names(&mut conn, &names)
        .await
        .map_err(db::internal)
}

pub async fn registered(conn: &mut AsyncPgConnection, name: &str) -> QueryResult<bool> {
    diesel::select(exists(custom_emojis::table.find(name).filter(available())))
        .get_result(conn)
        .await
}

#[cfg(test)]
mod tests;
