mod previews;
pub mod write;

use super::{
    accounts::AccountRow,
    auth, db, emojis,
    feeds::{MAX_CURSOR_BYTES, PAGE_SIZE},
    note_access::visible_notes,
    note_row::NoteRow,
    posts::{
        hydration::hydrate,
        reactions::{reaction_icon_route, remote_reaction_icons},
    },
    schema::{accounts, blocks, mutes, notes, notifications as notices, renote_mutes},
    sql::federation_has_rule,
};
use crate::models::{
    emoji::local_emoji_name,
    notifications::{Notification, NotificationPage},
};
use chrono::{DateTime, Utc};
use diesel::{pg::Pg, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Queryable, Selectable)]
#[diesel(table_name = notices)]
pub(super) struct NoticeRow {
    pub(super) id: String,
    actor_id: String,
    kind: String,
    note_id: Option<String>,
    detail: String,
    created_at: DateTime<Utc>,
    pub(super) read_at: Option<DateTime<Utc>>,
}

pub(super) fn visible_notifications(viewer: &str) -> notices::BoxedQuery<'static, Pg> {
    notices::table
        .filter(notices::account_id.eq(viewer.to_owned()))
        .filter(
            notices::actor_id.ne_all(
                blocks::table
                    .filter(blocks::blocker_id.eq(viewer.to_owned()))
                    .select(blocks::blocked_id),
            ),
        )
        .filter(
            notices::actor_id.ne_all(
                blocks::table
                    .filter(blocks::blocked_id.eq(viewer.to_owned()))
                    .select(blocks::blocker_id),
            ),
        )
        .filter(
            notices::actor_id.ne_all(
                mutes::table
                    .filter(mutes::muter_id.eq(viewer.to_owned()))
                    .select(mutes::muted_id),
            ),
        )
        .filter(
            notices::kind.ne("renote").or(notices::actor_id.ne_all(
                renote_mutes::table
                    .filter(renote_mutes::muter_id.eq(viewer.to_owned()))
                    .select(renote_mutes::muted_id),
            )),
        )
        .filter(
            notices::actor_id.eq_any(
                accounts::table
                    .filter(accounts::is_suspended.eq(false))
                    .filter(diesel::dsl::not(federation_has_rule(
                        accounts::host,
                        "blocked",
                    )))
                    .select(accounts::id),
            ),
        )
        .filter(
            notices::note_id
                .is_null()
                .or(notices::note_id
                    .eq_any(visible_notes(Some(viewer)).select(notes::id.nullable()))),
        )
        .into_boxed()
}

pub(crate) async fn unread_notifications(viewer: &str) -> Result<bool, ServerFnError> {
    let mut conn = db::connection().await?;
    unread_for(&mut conn, viewer).await
}

async fn unread_for(conn: &mut AsyncPgConnection, viewer: &str) -> Result<bool, ServerFnError> {
    diesel::select(diesel::dsl::exists(
        visible_notifications(viewer).filter(notices::read_at.is_null()),
    ))
    .get_result(conn)
    .await
    .map_err(db::internal)
}

pub(super) async fn hydrate_notifications(
    conn: &mut AsyncPgConnection,
    rows: Vec<NoticeRow>,
    viewer: &str,
    next_cursor: Option<String>,
) -> Result<NotificationPage, ServerFnError> {
    if rows.is_empty() {
        return Ok(NotificationPage::default());
    }
    let actor_ids: Vec<_> = rows.iter().map(|n| n.actor_id.clone()).collect();
    let mut actors: HashMap<_, _> = accounts::table
        .filter(accounts::id.eq_any(actor_ids))
        .select(AccountRow::as_select())
        .load::<AccountRow>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .map(|u| (u.id.clone(), u.account(false)))
        .collect();

    // Same batched enrichment the feed applies to authors.
    super::emojis::name::apply(conn, actors.values_mut())
        .await
        .map_err(db::internal)?;
    super::federation::actor::apply_remote_avatars(conn, Some(viewer), actors.values_mut()).await;

    let mut compact_ids = Vec::new();
    let mut reply_ids = HashSet::new();
    let mut quote_ids = HashSet::new();
    for row in rows.iter().filter(|row| actors.contains_key(&row.actor_id)) {
        let Some(id) = row.note_id.as_deref() else {
            continue;
        };
        match row.kind.as_str() {
            "reply" => {
                reply_ids.insert(id);
            }
            "quote" => {
                quote_ids.insert(id);
            }
            _ => compact_ids.push(id),
        }
    }

    let mut reply_notes = BTreeMap::new();
    let mut quote_notes = BTreeMap::new();
    if !reply_ids.is_empty() || !quote_ids.is_empty() {
        let mut full_rows = visible_notes(Some(viewer))
            .filter(notes::id.eq_any(reply_ids.union(&quote_ids).copied()))
            .select(NoteRow::as_select())
            .load::<NoteRow>(conn)
            .await
            .map_err(db::internal)?;
        full_rows.retain(|row| {
            // A withdrawal can remove the persisted quote edge after notice selection.
            let id = row.id.as_str();
            if row.renote_of.is_none() || row.pure_renote {
                quote_ids.remove(id);
            }
            reply_ids.contains(id) || quote_ids.contains(id)
        });
        for note in hydrate(conn, full_rows, Some(viewer)).await? {
            let id = note.id.clone();
            if reply_ids.contains(id.as_str()) {
                if quote_ids.contains(id.as_str()) {
                    quote_notes.insert(id.clone(), note.clone());
                }
                reply_notes.insert(id, note);
            } else {
                quote_notes.insert(id, note);
            }
        }
    }

    // Older clients still use the compact projection for quotes.
    compact_ids.extend(quote_notes.keys().map(String::as_str));
    compact_ids.sort_unstable();
    compact_ids.dedup();
    let notes = previews::batch(conn, &compact_ids, viewer).await?;
    quote_notes.retain(|id, _| notes.contains_key(id));

    let reaction_emojis: Vec<&str> = rows
        .iter()
        .filter(|row| row.kind == "reaction")
        .map(|row| row.detail.as_str())
        .collect();
    let local_names: Vec<_> = reaction_emojis
        .iter()
        .copied()
        .filter_map(local_emoji_name)
        .collect();
    let local_icons: HashSet<String> = emojis::matching_names(conn, &local_names)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();
    let remote_icons = remote_reaction_icons(conn, reaction_emojis.iter().copied()).await?;

    let items = rows
        .into_iter()
        .filter_map(|row| {
            let actor = actors.get(&row.actor_id)?;
            let id = row.note_id.as_ref();
            let available = match row.kind.as_str() {
                "reply" => id.is_some_and(|id| reply_notes.contains_key(id)),
                "quote" => id.is_some_and(|id| quote_notes.contains_key(id)),
                _ => id.is_none_or(|id| notes.contains_key(id)),
            };
            if !available {
                return None;
            }
            let (reaction, welcome) = match row.kind.as_str() {
                "reaction" if !row.detail.trim().is_empty() => (Some(row.detail), None),
                "follow_welcome" => (None, Some(row.detail)),
                _ => (None, None),
            };
            let reaction_icon_url = reaction
                .as_deref()
                .and_then(|emoji| reaction_icon_route(emoji, &local_icons, &remote_icons));
            Some(Notification {
                reaction_icon_url,
                id: row.id,
                kind: row.kind,
                actor: actor.clone(),
                note_id: row.note_id,
                reaction,
                welcome,
                created_at: row.created_at.to_rfc3339(),
                read: row.read_at.is_some(),
            })
        })
        .collect();
    Ok(NotificationPage {
        items,
        notes,
        reply_notes,
        quote_notes,
        next_cursor,
    })
}

pub async fn notifications(
    viewer: &str,
    before: Option<String>,
) -> Result<NotificationPage, ServerFnError> {
    let mut query = visible_notifications(viewer);
    if let Some(before) = before {
        if before.len() > MAX_CURSOR_BYTES {
            return Err(auth::error(400, "페이지 위치가 올바르지 않습니다."));
        }
        query = query.filter(notices::id.lt(before));
    }
    let mut conn = db::connection().await?;
    let mut rows = query
        .order(notices::id.desc())
        .limit(PAGE_SIZE + 1)
        .select(NoticeRow::as_select())
        .load::<NoticeRow>(&mut conn)
        .await
        .map_err(db::internal)?;
    let more = rows.len() > PAGE_SIZE as usize;
    rows.truncate(PAGE_SIZE as usize);
    let next_cursor = if more {
        rows.last().map(|row| row.id.clone())
    } else {
        None
    };
    hydrate_notifications(&mut conn, rows, viewer, next_cursor).await
}
