use super::{personal_notes, PAGE_SIZE};
use crate::server::note_row::NoteRow;
use crate::server::schema::{follows, misskey_note_recipients, notes};
use diesel::{
    dsl::exists,
    pg::Pg,
    prelude::*,
    query_builder::{AstPass, Query, QueryFragment, QueryId},
    result::QueryResult,
    sql_types::Text,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl, SimpleAsyncConnection};

const GLOBAL_WINDOW: i64 = 1024;
const SOURCE_WINDOW: i64 = 128;

fn home_notes(viewer: &str) -> notes::BoxedQuery<'static, Pg> {
    let parent = diesel::alias!(crate::server::schema::notes as home_parent);
    let followed = follows::table.filter(follows::follower_id.eq(viewer.to_owned()));
    let delivered = personal_notes(viewer).filter(notes::reference_only.eq(false));
    delivered.filter(
        notes::author_id
            .eq(viewer.to_owned())
            .or(notes::visibility.eq("specified").and(
                notes::id.eq_any(
                    misskey_note_recipients::table
                        .filter(misskey_note_recipients::account_id.eq(viewer.to_owned()))
                        .select(misskey_note_recipients::note_id),
                ),
            ))
            .or(notes::author_id
                .eq_any(followed.clone().select(follows::followee_id))
                .and(
                    notes::reply_to
                        .is_null()
                        .or(notes::author_id.eq_any(
                            followed
                                .filter(follows::with_replies)
                                .select(follows::followee_id),
                        ))
                        .or(exists(
                            parent
                                .filter(parent.field(notes::id).nullable().eq(notes::reply_to))
                                .filter(
                                    parent
                                        .field(notes::author_id)
                                        .eq(viewer.to_owned())
                                        .or(parent.field(notes::author_id).eq(notes::author_id)),
                                ),
                        )),
                )),
    )
}

#[derive(QueryId)]
struct OlderHomeIds<Q> {
    eligible: Q,
    viewer: String,
    limit: i64,
}

impl<Q> Query for OlderHomeIds<Q> {
    type SqlType = Text;
}

impl<Q: QueryFragment<Pg>> QueryFragment<Pg> for OlderHomeIds<Q> {
    // The bounded per-author LATERAL plan embeds the typed eligibility query; viewer and limits are bound.
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> QueryResult<()> {
        out.push_sql("WITH eligible AS NOT MATERIALIZED (");
        self.eligible.walk_ast(out.reborrow())?;
        out.push_sql("), viewer(id) AS NOT MATERIALIZED (VALUES (");
        out.push_bind_param::<Text, _>(&self.viewer)?;
        out.push_sql("::text)), authors(id) AS (
            SELECT id FROM viewer UNION ALL SELECT followee_id FROM follows JOIN viewer ON follower_id=viewer.id
        ), newest_authors AS MATERIALIZED (
            SELECT a.id FROM authors a CROSS JOIN LATERAL (
                SELECT id FROM eligible WHERE author_id=a.id ORDER BY id DESC LIMIT 1
            ) head ORDER BY head.id DESC LIMIT ");
        out.push_bind_param::<diesel::sql_types::BigInt, _>(&self.limit)?;
        out.push_sql(
            "), author_notes AS (
            SELECT item.id FROM newest_authors a CROSS JOIN LATERAL (
                SELECT id FROM eligible WHERE author_id=a.id ORDER BY id DESC LIMIT ",
        );
        out.push_bind_param::<diesel::sql_types::BigInt, _>(&self.limit)?;
        out.push_sql(") item ORDER BY item.id DESC LIMIT ");
        out.push_bind_param::<diesel::sql_types::BigInt, _>(&self.limit)?;
        out.push_sql("), addressed AS (
            SELECT e.id FROM viewer JOIN misskey_note_recipients r ON r.account_id=viewer.id
            JOIN eligible e ON e.id=r.note_id WHERE e.visibility='specified' ORDER BY e.id DESC LIMIT ");
        out.push_bind_param::<diesel::sql_types::BigInt, _>(&self.limit)?;
        out.push_sql(") SELECT id FROM (TABLE author_notes UNION TABLE addressed) candidates ORDER BY id DESC LIMIT ");
        out.push_bind_param::<diesel::sql_types::BigInt, _>(&self.limit)
    }
}

pub(super) async fn rows(
    conn: &mut AsyncPgConnection,
    viewer: &str,
    before: Option<&str>,
    ceiling: Option<&str>,
) -> QueryResult<Vec<NoteRow>> {
    let mut timeline = home_notes(viewer);
    let mut recent = notes::table.into_boxed();
    if let Some(before) = before {
        timeline = timeline.filter(notes::id.lt(before.to_owned()));
        recent = recent.filter(notes::id.lt(before));
    }
    if let Some(ceiling) = ceiling {
        timeline = timeline.filter(notes::id.le(ceiling.to_owned()));
        recent = recent.filter(notes::id.le(ceiling));
    }

    let floor = recent
        .select(notes::id)
        .order(notes::id.desc())
        .offset(GLOBAL_WINDOW - 1)
        .first::<String>(conn)
        .await
        .optional()?;
    if let Some(floor) = &floor {
        timeline = timeline.filter(notes::id.ge(floor.clone()));
    }

    let mut rows = timeline
        .order(notes::id.desc())
        .limit(PAGE_SIZE + 1)
        .select(NoteRow::as_select())
        .load::<NoteRow>(conn)
        .await?;
    if let Some(floor) = floor.filter(|_| rows.len() < (PAGE_SIZE + 1) as usize) {
        fill_older(conn, viewer, floor, &mut rows).await?;
    }
    Ok(rows)
}

async fn fill_older(
    conn: &mut AsyncPgConnection,
    viewer: &str,
    before: String,
    rows: &mut Vec<NoteRow>,
) -> QueryResult<()> {
    let columns = (notes::id, notes::author_id, notes::visibility);
    let ids = OlderHomeIds {
        eligible: notes::table
            .filter(notes::deleted_at.is_null())
            .filter(notes::id.lt(before))
            .select(columns),
        viewer: viewer.to_owned(),
        limit: SOURCE_WINDOW,
    }
    .load::<String>(conn)
    .await?;

    if ids.is_empty() {
        return Ok(());
    }

    let tail = ids.get(SOURCE_WINDOW as usize - 1).cloned();
    rows.extend(
        home_notes(viewer)
            .filter(notes::id.eq_any(ids))
            .order(notes::id.desc())
            .limit(PAGE_SIZE + 1 - rows.len() as i64)
            .select(NoteRow::as_select())
            .load::<NoteRow>(conn)
            .await?,
    );

    if let Some(before) = tail.filter(|_| rows.len() < (PAGE_SIZE + 1) as usize) {
        #[expect(
            clippy::disallowed_methods,
            reason = "SET LOCAL only changes this transaction's planner; this utility statement has no parameters"
        )]
        conn.batch_execute("SET LOCAL jit = off").await?;
        let ids = OlderHomeIds {
            eligible: home_notes(viewer)
                .filter(notes::id.lt(before))
                .select(columns),
            viewer: viewer.to_owned(),
            limit: PAGE_SIZE + 1 - rows.len() as i64,
        }
        .load::<String>(conn)
        .await?;
        if !ids.is_empty() {
            rows.extend(
                notes::table
                    .filter(notes::id.eq_any(ids))
                    .order(notes::id.desc())
                    .select(NoteRow::as_select())
                    .load::<NoteRow>(conn)
                    .await?,
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
