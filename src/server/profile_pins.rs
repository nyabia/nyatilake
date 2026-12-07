use super::{
    auth,
    db::{self, TransactionError},
    federation, feeds, note_access,
    note_row::NoteRow,
    outbox, posts,
    schema::{accounts, notes, profile_pins},
};
use crate::models::{feed::FeedPage, note::Note};
use diesel::{dsl::not, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub(super) const LIMIT: usize = 5;

#[diesel::dsl::auto_type]
pub(super) fn eligible() -> _ {
    notes::deleted_at
        .is_null()
        .and(not(notes::pure_renote))
        .and(
            notes::visibility
                .eq("public")
                .or(notes::visibility.eq("home")),
        )
}

#[diesel::dsl::auto_type]
fn owned<'a>(owner: &'a str) -> _ {
    profile_pins::table
        .inner_join(notes::table)
        .filter(profile_pins::owner_id.eq(owner))
        .filter(notes::author_id.eq(owner))
}

pub(super) async fn ordered_ids(
    conn: &mut AsyncPgConnection,
    owner: &str,
) -> QueryResult<Vec<String>> {
    owned(owner)
        .filter(eligible())
        .order(profile_pins::position.asc())
        .select(notes::id)
        .load(conn)
        .await
}

pub(super) async fn profile_feed(
    conn: &mut AsyncPgConnection,
    owner: &str,
    viewer: Option<&str>,
    before: Option<String>,
) -> Result<(Vec<Note>, FeedPage), ServerFnError> {
    let pinned = ordered_ids(conn, owner).await.map_err(db::internal)?;
    let pinned_notes = if before.is_none() {
        cards(conn, &pinned, viewer).await?
    } else {
        Vec::new()
    };
    let mut written =
        note_access::visible_notes(viewer).filter(notes::author_id.eq(owner.to_owned()));
    if !pinned.is_empty() {
        written = written.filter(notes::id.ne_all(pinned));
    }
    let page = feeds::page(conn, written, before, viewer).await?;
    Ok((pinned_notes, page))
}

async fn cards(
    conn: &mut AsyncPgConnection,
    ids: &[String],
    viewer: Option<&str>,
) -> Result<Vec<Note>, ServerFnError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut rows = note_access::visible_notes(viewer)
        .filter(notes::id.eq_any(ids))
        .filter(eligible())
        .select(NoteRow::as_select())
        .load::<NoteRow>(conn)
        .await
        .map_err(db::internal)?;
    rows.sort_by_key(|row| ids.iter().position(|id| id == &row.id));
    posts::hydration::hydrate(conn, rows, viewer).await
}

// Both local and remote writers serialize per owner before replacing these slots.
pub(super) async fn replace(
    conn: &mut AsyncPgConnection,
    owner: &str,
    ordered: &[String],
) -> QueryResult<()> {
    clear(conn, owner).await?;
    if !ordered.is_empty() {
        let rows: Vec<_> = (1_i16..)
            .zip(ordered)
            .map(|(position, note)| {
                (
                    profile_pins::owner_id.eq(owner),
                    profile_pins::position.eq(position),
                    profile_pins::note_id.eq(note),
                )
            })
            .collect();
        diesel::insert_into(profile_pins::table)
            .values(rows)
            .execute(conn)
            .await?;
    }
    Ok(())
}

pub(super) async fn clear(conn: &mut AsyncPgConnection, owner: &str) -> QueryResult<usize> {
    diesel::delete(profile_pins::table.filter(profile_pins::owner_id.eq(owner)))
        .execute(conn)
        .await
}

pub(crate) async fn set(note: String, pinned: bool) -> Result<bool, ServerFnError> {
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;
    if note.is_empty() || note.len() > 64 {
        return Err(auth::error(400, "글 식별자가 올바르지 않습니다."));
    }

    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, TransactionError, _>(async |conn| {
            set_in(conn, &user.id, &note, pinned).await
        })
        .await
        .map_err(|error| error.0)
}

async fn set_in(
    conn: &mut AsyncPgConnection,
    owner: &str,
    note: &str,
    pinned: bool,
) -> Result<bool, TransactionError> {
    let active = accounts::table
        .find(owner)
        .filter(accounts::host.is_null())
        .filter(not(accounts::is_suspended))
        .select(accounts::id)
        .for_no_key_update()
        .first::<String>(conn)
        .await
        .optional()?;
    if active.is_none() {
        return Err(auth::error(403, "이 계정은 로컬 작업을 수행할 수 없습니다.").into());
    }

    let legacy = notes::table
        .find(note)
        .filter(notes::author_id.eq(owner))
        .filter(notes::local_author)
        .filter(eligible())
        .select(notes::misskey_id)
        .for_share()
        .first::<Option<String>>(conn)
        .await
        .optional()?
        .ok_or_else(|| {
            auth::error(
                404,
                "고정할 수 있는 내 공개 글이나 홈 글을 찾을 수 없습니다.",
            )
        })?;
    let mut ordered = ordered_ids(conn, owner).await?;
    match (pinned, ordered.iter().position(|id| id == note)) {
        (true, None) if ordered.len() == LIMIT => {
            return Err(auth::error(409, "글은 최대 5개까지 고정할 수 있습니다.").into());
        }
        (true, None) => ordered.insert(0, note.to_owned()),
        (false, Some(index)) => {
            ordered.remove(index);
        }
        _ => return Ok(pinned),
    }

    replace(conn, owner, &ordered).await?;
    federation::outgoing::enqueue_profile_pin(conn, owner, note, legacy.as_deref(), pinned).await?;
    changed(conn, owner, Some(note)).await?;
    Ok(pinned)
}

pub(super) async fn changed(
    conn: &mut AsyncPgConnection,
    owner: &str,
    note: Option<&str>,
) -> Result<(), ServerFnError> {
    outbox::ensure_outbox_budget(conn).await?;
    outbox::emit_event(
        conn,
        "profile.pins.changed",
        owner,
        1,
        serde_json::json!({
            "author_id": owner,
            "target_id": note.unwrap_or_default(),
        }),
    )
    .await
}

pub(super) async fn note_deleted(
    conn: &mut AsyncPgConnection,
    owner: &str,
    note: &str,
) -> Result<(), ServerFnError> {
    let pinned = profile_pins::table
        .filter(profile_pins::note_id.eq(note))
        .filter(profile_pins::owner_id.eq(owner));
    if diesel::select(diesel::dsl::exists(pinned))
        .get_result::<bool>(conn)
        .await
        .map_err(db::internal)?
    {
        changed(conn, owner, None).await?;
    }
    Ok(())
}

pub(super) async fn local_object_ids(
    conn: &mut AsyncPgConnection,
    owner: &str,
) -> QueryResult<Vec<(String, Option<String>)>> {
    owned(owner)
        .inner_join(accounts::table.on(accounts::id.eq(profile_pins::owner_id)))
        .filter(accounts::host.is_null())
        .filter(not(accounts::is_suspended))
        .filter(notes::local_author)
        .filter(eligible())
        .order(profile_pins::position.asc())
        .select((notes::id, notes::misskey_id))
        .load(conn)
        .await
}

#[cfg(test)]
mod tests;
