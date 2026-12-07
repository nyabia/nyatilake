use super::personal_notes;
use crate::server::note_access::visible_notes;
use crate::server::{
    schema::{accounts, mutes, notes},
    sql::{federation_contact_allowed, federation_has_rule},
};
use diesel::{
    dsl::{exists, not},
    pg::Pg,
    prelude::*,
    sql_types::Bool,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};

#[diesel::dsl::auto_type]
fn author_discoverable() -> _ {
    not(accounts::is_suspended)
        .and(
            accounts::host
                .is_null()
                .or(federation_contact_allowed(accounts::host, true)),
        )
        .and(not(federation_has_rule(accounts::host, "silenced")))
}

fn public_content() -> Box<dyn BoxableExpression<notes::table, Pg, SqlType = Bool>> {
    Box::new(
        notes::visibility.eq("public").and(
            notes::author_id.eq_any(
                accounts::table
                    .filter(author_discoverable())
                    .select(accounts::id),
            ),
        ),
    )
}

fn eligible() -> Box<dyn BoxableExpression<notes::table, Pg, SqlType = Bool>> {
    let original = diesel::alias!(notes as global_original);
    let public_original = original
        .inner_join(accounts::table.on(accounts::id.eq(original.field(notes::author_id))))
        .filter(original.field(notes::id).nullable().eq(notes::renote_of))
        .filter(original.field(notes::visibility).eq("public"))
        .filter(original.field(notes::deleted_at).is_null())
        .filter(original.field(notes::pure_renote).eq(false))
        .filter(author_discoverable())
        .select(original.field(notes::id));

    Box::new(
        public_content()
            .and(notes::deleted_at.is_null())
            .and(notes::reference_only.eq(false))
            .and(notes::pure_renote.eq(false).or(exists(public_original))),
    )
}

pub(super) fn timeline(viewer: &str, ceiling: Option<&str>) -> notes::BoxedQuery<'static, Pg> {
    let mut query = personal_notes(viewer).filter(eligible());
    if let Some(ceiling) = ceiling {
        query = query.filter(notes::id.le(ceiling.to_owned()));
    }
    query
}

// A public reference may be embedded, but never becomes a timeline entry by itself.
pub(in crate::server) fn context_notes(viewer: Option<&str>) -> notes::BoxedQuery<'static, Pg> {
    author_context_notes(visible_notes(viewer).filter(public_content()), viewer)
}

pub(in crate::server) fn quote_context_notes(
    viewer: Option<&str>,
) -> notes::BoxedQuery<'static, Pg> {
    author_context_notes(
        visible_notes(viewer)
            .filter(notes::visibility.eq_any(["public", "home"]))
            .filter(
                notes::author_id.eq_any(
                    accounts::table
                        .filter(author_discoverable())
                        .select(accounts::id),
                ),
            ),
        viewer,
    )
}

fn author_context_notes(
    query: notes::BoxedQuery<'static, Pg>,
    viewer: Option<&str>,
) -> notes::BoxedQuery<'static, Pg> {
    match viewer {
        Some(viewer) => query.filter(
            notes::author_id.ne_all(
                mutes::table
                    .filter(mutes::muter_id.eq(viewer.to_owned()))
                    .select(mutes::muted_id),
            ),
        ),
        None => query,
    }
}

pub(in crate::server) async fn event_candidate(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> diesel::QueryResult<bool> {
    diesel::select(exists(notes::table.find(id).filter(eligible())))
        .get_result(conn)
        .await
}

#[cfg(test)]
mod tests;
