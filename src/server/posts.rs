mod home;
#[cfg(test)]
mod local_tests;

use super::{
    auth,
    db::{self, MediaRow, NoteRow, TransactionError, UserRow},
    emojis,
    schema::{
        accounts, blocks, follows, media, mutes, note_mentions, notes, notifications as notices,
        outbox, reactions, remote_reaction_emojis, renote_mutes,
    },
};
use crate::models::*;
use chrono::{DateTime, Utc};
use diesel::{
    dsl::{count_star, exists},
    pg::Pg,
    prelude::*,
    OptionalExtension,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub(super) const PAGE_SIZE: i64 = 20;

fn visibility_name(value: Visibility) -> &'static str {
    match value {
        Visibility::Public => "public",
        Visibility::Home => "home",
        Visibility::Followers => "followers",
        Visibility::Specified => "specified",
    }
}
fn parse_visibility(value: &str) -> Visibility {
    match value {
        "home" => Visibility::Home,
        "followers" => Visibility::Followers,
        "specified" => Visibility::Specified,
        _ => Visibility::Public,
    }
}

fn guest_profile_visible() -> diesel::expression::SqlLiteral<diesel::sql_types::Bool> {
    diesel::dsl::sql(
        "NOT EXISTS(SELECT FROM site_settings WHERE guest_content='none') AND (accounts.host IS NULL OR NOT EXISTS(SELECT FROM site_settings WHERE guest_content='local'))",
    )
}

fn visible_to(
    viewer_id: Option<&str>,
) -> Box<dyn BoxableExpression<notes::table, Pg, SqlType = diesel::sql_types::Bool>> {
    let mut authors = accounts::table
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "NOT federation_has_rule(accounts.host,'blocked')",
        ))
        .filter(accounts::is_suspended.eq(false))
        .into_boxed();
    if viewer_id.is_none() {
        authors = authors.filter(guest_profile_visible());
    }

    let viewer = viewer_id.unwrap_or_default().to_owned();
    let blocked = blocks::table
        .filter(blocks::blocker_id.eq(viewer.clone()))
        .select(blocks::blocked_id);
    let blocked_by = blocks::table
        .filter(blocks::blocked_id.eq(viewer.clone()))
        .select(blocks::blocker_id);

    Box::new(
        notes::deleted_at
            .is_null()
            .and(
                notes::author_id.eq_any(
                    authors.select(accounts::id),
                ),
            )
            .and(notes::author_id.ne_all(blocked))
            .and(notes::author_id.ne_all(blocked_by))
            .and(
                notes::visibility.eq_any(["public","home"])
                    .or(notes::author_id.eq(viewer.clone()))
                    .or(notes::visibility.eq_any(["followers","specified"]).and(
                        diesel::dsl::sql::<diesel::sql_types::Bool>(
                            "EXISTS(SELECT FROM misskey_note_recipients mr WHERE mr.note_id=notes.id AND mr.account_id=",
                        ).bind::<diesel::sql_types::Text,_>(viewer.clone()).sql(")")))
                    .or(notes::visibility.eq("followers").and(notes::audience_id.eq(viewer.clone())
                        .or(notes::audience_id.eq_any(follows::table
                            .filter(follows::follower_id.eq(viewer)).select(follows::followee_id))))),
            ),
    )
}

pub(super) fn visible_notes(viewer_id: Option<&str>) -> notes::BoxedQuery<'static, Pg> {
    notes::table.filter(visible_to(viewer_id)).into_boxed()
}

pub async fn can_view_note(viewer_id: Option<&str>, id: &str) -> Result<bool, ServerFnError> {
    let mut conn = db::connection().await?;
    can_view_note_with(&mut conn, viewer_id, id).await
}

pub(super) async fn can_view_note_with(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    id: &str,
) -> Result<bool, ServerFnError> {
    diesel::select(exists(
        visible_notes(viewer).filter(notes::id.eq(id.to_owned())),
    ))
    .get_result(conn)
    .await
    .map_err(db::internal)
}

async fn visible_row(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    id: &str,
) -> Result<NoteRow, ServerFnError> {
    visible_notes(viewer)
        .filter(notes::id.eq(id.to_owned()))
        .select(NoteRow::as_select())
        .first(conn)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "이 글을 찾을 수 없거나 볼 수 없습니다."))
}

pub async fn ensure_outbox_budget(conn: &mut AsyncPgConnection) -> Result<(), ServerFnError> {
    let pending: i64 = outbox::table
        .filter(outbox::delivered_at.is_null())
        .count()
        .get_result(conn)
        .await
        .map_err(db::internal)?;
    if pending >= super::config().outbox_limit {
        return Err(auth::error(
            503,
            "후속 처리가 밀려 있습니다. 잠시 후 다시 시도해 주세요.",
        ));
    }
    Ok(())
}

pub async fn emit_event(
    conn: &mut AsyncPgConnection,
    event_type: &str,
    object_id: &str,
    version: i64,
    payload: serde_json::Value,
) -> Result<(), ServerFnError> {
    diesel::insert_into(outbox::table)
        .values((
            outbox::id.eq(Uuid::now_v7().to_string()),
            outbox::event_type.eq(event_type),
            outbox::object_id.eq(object_id),
            outbox::object_version.eq(version),
            outbox::payload.eq(payload),
        ))
        .execute(conn)
        .await
        .map_err(db::internal)?;
    Ok(())
}

pub(super) async fn hydrate(
    conn: &mut AsyncPgConnection,
    mut rows: Vec<NoteRow>,
    viewer: Option<&str>,
) -> Result<Vec<Note>, ServerFnError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let page_len = rows.len();
    let requested_targets: Vec<_> = rows
        .iter()
        .filter(|row| row.pure_renote)
        .filter_map(|row| row.renote_of.as_deref())
        .collect();
    let mut target_positions = HashMap::new();
    if !requested_targets.is_empty() {
        let mut query = visible_notes(viewer)
            .filter(notes::id.eq_any(requested_targets))
            .filter(notes::pure_renote.eq(false));
        if let Some(viewer) = viewer {
            query = query.filter(
                notes::author_id.ne_all(
                    mutes::table
                        .filter(mutes::muter_id.eq(viewer.to_owned()))
                        .select(mutes::muted_id),
                ),
            );
        }
        let targets = query
            .select(NoteRow::as_select())
            .load::<NoteRow>(conn)
            .await
            .map_err(db::internal)?;

        let positions: HashMap<_, _> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.id.clone(), index))
            .collect();
        for target in targets {
            let id = target.id.clone();
            let position = if let Some(&index) = positions.get(&id) {
                rows[index] = target;
                index
            } else {
                let index = rows.len();
                rows.push(target);
                index
            };
            target_positions.insert(id, position);
        }
    }
    let ids: Vec<_> = rows.iter().map(|n| n.id.clone()).collect();
    let parents: Vec<_> = rows
        .iter()
        .filter_map(|row| row.reply_to.as_deref())
        .collect();

    let visible_parents: HashSet<String> = if parents.is_empty() {
        HashSet::new()
    } else {
        visible_notes(viewer)
            .filter(notes::id.eq_any(parents))
            .select(notes::id)
            .load::<String>(conn)
            .await
            .map_err(db::internal)?
            .into_iter()
            .collect()
    };
    let targets: Vec<_> = rows
        .iter()
        .filter_map(|row| row.renote_of.as_deref())
        .collect();
    let shares: Vec<_> = rows
        .iter()
        .filter(|r| r.renote_of.is_some())
        .map(|r| r.id.as_str())
        .collect();

    let blocked_shares: HashSet<String> = if shares.is_empty() {
        HashSet::new()
    } else {
        notes::table.filter(notes::id.eq_any(shares)).filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "EXISTS(SELECT FROM notes original JOIN blocks b ON
            (b.blocker_id,b.blocked_id) IN ((original.author_id,notes.author_id),(notes.author_id,original.author_id))
            WHERE original.id=notes.renote_of)"))
            .select(notes::id).load::<String>(conn).await.map_err(db::internal)?.into_iter().collect()
    };
    let previews = if targets.is_empty() {
        Vec::new()
    } else {
        visible_notes(viewer)
            .filter(notes::id.eq_any(targets))
            .select((
                notes::id,
                notes::misskey_id,
                notes::author_id,
                diesel::dsl::sql::<diesel::sql_types::Text>("left(COALESCE(cw,text), 280)"),
                notes::cw.is_not_null(),
                diesel::dsl::sql::<diesel::sql_types::Nullable<diesel::sql_types::Text>>(
                    "CASE WHEN is_mfm AND cw IS NULL AND strpos(left(text,280), ':') > 0 THEN text END",
                ),
            ))
            .load::<(String, Option<String>, String, String, bool, Option<String>)>(conn)
            .await
            .map_err(db::internal)?
    };

    let history_ids: Vec<_> = rows
        .iter()
        .map(|r| r.id.clone())
        .chain(
            previews
                .iter()
                .filter(|(_, _, _, _, cw, _)| !cw)
                .map(|(id, ..)| id.clone()),
        )
        .collect();
    let mut history = super::note_history::read(conn, &history_ids, viewer)
        .await
        .map_err(db::internal)?;
    let author_ids: Vec<_> = rows
        .iter()
        .map(|n| n.author_id.clone())
        .chain(previews.iter().map(|(_, _, author, ..)| author.clone()))
        .collect();
    let users = accounts::table
        .filter(accounts::id.eq_any(&author_ids))
        .select(UserRow::as_select())
        .load::<UserRow>(conn)
        .await
        .map_err(db::internal)?;
    let user_map: HashMap<_, _> = users.into_iter().map(|u| (u.id.clone(), u)).collect();

    let local_body_sources: HashSet<_> = rows
        .iter()
        .map(|row| (&row.id, &row.author_id))
        .chain(
            previews
                .iter()
                .map(|(id, _, author_id, ..)| (id, author_id)),
        )
        .filter(|(_, author_id)| {
            user_map
                .get(*author_id)
                .is_some_and(|author| author.host.is_none())
        })
        .map(|(id, _)| id.clone())
        .collect();
    let mut body_emoji_names = HashMap::new();
    for row in &rows {
        if row.is_mfm && row.text.contains(':') {
            let parsed = nyatilake_mfm::parse(&row.text);
            let names: Vec<_> = nyatilake_mfm::custom_emoji_names(&parsed)
                .into_iter()
                .filter(|name| is_emoji_name(name))
                .map(str::to_owned)
                .collect();
            if !names.is_empty() {
                body_emoji_names.insert(row.id.clone(), names);
            }
        }
    }

    let excerpt_documents: HashMap<_, _> = previews
        .iter()
        .filter_map(|(id, _, _, _, _, source)| {
            source
                .as_ref()
                .map(|source| (id.clone(), nyatilake_mfm::parse(source)))
        })
        .collect();
    let following: HashSet<String> = if let Some(viewer) = viewer {
        follows::table
            .filter(follows::follower_id.eq(viewer))
            .filter(follows::followee_id.eq_any(&author_ids))
            .select(follows::followee_id)
            .load(conn)
            .await
            .map_err(db::internal)?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let attachments = media::table
        .filter(media::note_id.eq_any(&ids))
        .select(MediaRow::as_select())
        .load::<MediaRow>(conn)
        .await
        .map_err(db::internal)?;
    let public_media_notes: HashSet<&str> = if !attachments.is_empty() && super::config().uses_public_media() {
        rows.iter()
            .filter(|row| matches!(row.visibility.as_str(), "public" | "home"))
            .filter(|row| user_map.get(&row.author_id).is_some_and(|a| a.host.is_none()))
            .map(|row| row.id.as_str())
            .collect()
    } else {
        HashSet::new()
    };
    let mut attachment_map: HashMap<String, Vec<Attachment>> = HashMap::new();
    for attachment in attachments {
        if let Some(note) = &attachment.note_id {
            let mut hydrated = attachment.attachment();
            if public_media_notes.contains(note.as_str()) {
                hydrated.url = super::media::public_object_url(&attachment.storage_key)
                    .map_err(db::internal)?.into();
            }
            attachment_map.entry(note.clone()).or_default().push(hydrated);
        }
    }
    let remote_ids: Vec<_> = rows
        .iter()
        .filter(|row| {
            user_map
                .get(&row.author_id)
                .is_some_and(|author| author.host.is_some())
        })
        .map(|row| row.id.as_str())
        .collect();
    let site_hosts = user_map
        .values()
        .filter_map(|user| user.host.as_deref())
        .collect::<Vec<_>>();

    let site_profiles = super::federation::site_profile::labels(conn, &site_hosts)
        .await
        .map_err(db::internal)?;
    let mut source_urls = super::federation::source_urls(conn, &remote_ids)
        .await
        .map_err(db::internal)?;
    super::federation::attachments::append(conn, remote_ids, &mut attachment_map).await?;
    let imported_ids = rows
        .iter()
        .filter(|row| row.misskey_id.is_some())
        .map(|row| row.id.as_str())
        .collect();
    super::media::append_imported(conn, imported_ids, &mut attachment_map).await?;
    let counts: Vec<(String, String, i64)> = reactions::table
        .filter(reactions::note_id.eq_any(&ids))
        .group_by((reactions::note_id, reactions::emoji))
        .select((reactions::note_id, reactions::emoji, count_star()))
        .load(conn)
        .await
        .map_err(db::internal)?;

    let mine: HashSet<(String, String)> = if let Some(viewer) = viewer {
        reactions::table
            .filter(reactions::note_id.eq_any(&ids))
            .filter(reactions::account_id.eq(viewer))
            .select((reactions::note_id, reactions::emoji))
            .load(conn)
            .await
            .map_err(db::internal)?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };
    let direct_ids = rows
        .iter()
        .filter(|row| row.visibility == "specified")
        .map(|r| r.id.clone())
        .collect::<Vec<_>>();

    let mut recipients: HashMap<String, Vec<String>> = HashMap::new();
    if !direct_ids.is_empty() {
        #[derive(QueryableByName)]
        struct Handle {
            #[diesel(sql_type=diesel::sql_types::Text)]
            note_id: String,
            #[diesel(sql_type=diesel::sql_types::Text)]
            handle: String,
        }
        let handles=diesel::sql_query("SELECT r.note_id,concat_ws('@',a.username,a.host) AS handle FROM misskey_note_recipients r JOIN accounts a ON a.id=r.account_id WHERE r.note_id=ANY($1) ORDER BY r.note_id,handle")
            .bind::<diesel::sql_types::Array<diesel::sql_types::Text>,_>(&direct_ids).load::<Handle>(conn).await.map_err(db::internal)?;
        for row in handles {
            recipients.entry(row.note_id).or_default().push(row.handle);
        }
    }
    let mut mention_map: HashMap<String, Vec<String>> = HashMap::new();
    for (note_id, account_id) in note_mentions::table
        .filter(note_mentions::note_id.eq_any(&ids))
        .select((note_mentions::note_id, note_mentions::account_id))
        .load::<(String, String)>(conn)
        .await
        .map_err(db::internal)?
    {
        mention_map.entry(note_id).or_default().push(account_id);
    }

    let mut local_names: Vec<_> = counts
        .iter()
        .filter_map(|(_, emoji, _)| local_emoji_name(emoji))
        .chain(
            body_emoji_names
                .iter()
                .filter(|(id, _)| local_body_sources.contains(*id))
                .flat_map(|(_, names)| names.iter().map(String::as_str)),
        )
        .chain(
            excerpt_documents
                .iter()
                .filter(|(id, _)| local_body_sources.contains(*id))
                .flat_map(|(_, parsed)| nyatilake_mfm::custom_emoji_names(parsed))
                .filter(|name| is_emoji_name(name)),
        )
        .collect();
    local_names.sort_unstable();
    local_names.dedup();
    let local_icons: HashSet<String> = emojis::matching_names(conn, &local_names)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();

    let mut remote_body_sources: Vec<_> = body_emoji_names
        .keys()
        .map(String::as_str)
        .chain(
            rows.iter()
                .filter(|row| !row.is_mfm)
                .map(|row| row.id.as_str()),
        )
        .chain(
            previews
                .iter()
                .filter(|(_, _, _, excerpt, cw, _)| !cw && excerpt.contains(':'))
                .map(|(id, ..)| id.as_str()),
        )
        .filter(|id| !local_body_sources.contains(*id))
        .collect();
    remote_body_sources.sort_unstable();
    remote_body_sources.dedup();
    let remote_body_icons = emojis::body::by_note(conn, &remote_body_sources)
        .await
        .map_err(db::internal)?;

    let no_icons = HashSet::new();
    let body_icons = |id: &str| {
        if local_body_sources.contains(id) {
            &local_icons
        } else {
            remote_body_icons
                .get(id)
                .map(|body| &body.names)
                .unwrap_or(&no_icons)
        }
    };
    let renotes: HashMap<_, _> = previews
        .into_iter()
        .filter_map(|(id, old, author, excerpt, cw, _)| {
            let content = history.get(&id).filter(|_| !cw);
            let author = user_map.get(&author)?;

            let html_emojis = if cw {
                Vec::new()
            } else {
                remote_body_icons
                    .get(&id)
                    .into_iter()
                    .flat_map(|body| &body.html_emojis)
                    .filter(|emoji| {
                        excerpt
                            .get(emoji.start..)
                            .is_some_and(|text| text.starts_with(&emoji.token()))
                    })
                    .cloned()
                    .collect()
            };
            let (excerpt, excerpt_emojis) = excerpt_documents
                .get(&id)
                .and_then(|parsed| emoji_excerpt(parsed, body_icons(&id), 280))
                .unwrap_or((excerpt, html_emojis));

            Some((
                id.clone(),
                RenotePreview {
                    id: id.clone(),
                    remote_emojis: author.host.is_some() && !excerpt_emojis.is_empty(),
                    poll: content.is_some_and(|c| c.poll.is_some()),
                    title: content.and_then(|c| c.title.clone()),
                    public_id: old.unwrap_or_else(|| note_path_id(&id)),
                    author: author.display_name.clone(),
                    excerpt,
                    excerpt_emojis,
                },
            ))
        })
        .collect();
    let remote_icons =
        remote_reaction_icons(conn, counts.iter().map(|(_, emoji, _)| emoji.as_str())).await?;

    let mut reaction_map: HashMap<String, Vec<Reaction>> = HashMap::new();
    for (id, emoji, count) in counts {
        let is_mine = mine.contains(&(id.clone(), emoji.clone()));
        reaction_map.entry(id).or_default().push(Reaction {
            icon_url: reaction_icon_route(&emoji, &local_icons, &remote_icons),
            emoji,
            count,
            mine: is_mine,
        });
    }
    let mut bookmarks = HashSet::new();
    let mut my_renotes = HashMap::new();

    if let Some(viewer) = viewer {
        use super::schema::bookmarks as saved;
        bookmarks = saved::table
            .filter(saved::account_id.eq(viewer))
            .filter(saved::note_id.eq_any(&ids))
            .select(saved::note_id)
            .load::<String>(conn)
            .await
            .map_err(db::internal)?
            .into_iter()
            .collect();
        use diesel::sql_types::{Array, Text};
        #[derive(QueryableByName)]
        struct ActiveShare {
            #[diesel(sql_type=Text)]
            target: String,
            #[diesel(sql_type=Text)]
            id: String,
        }
        let own = diesel::sql_query("SELECT DISTINCT ON (renote_of) renote_of AS target,id FROM notes WHERE author_id=$1 AND renote_of=ANY($2) AND pure_renote AND deleted_at IS NULL ORDER BY renote_of,id DESC")
            .bind::<Text,_>(viewer).bind::<Array<Text>,_>(&ids).load::<ActiveShare>(conn).await.map_err(db::internal)?;
        my_renotes.extend(own.into_iter().map(|share| (share.target, share.id)));
    }

    let reply_counts: Vec<(Option<String>, i64)> = notes::table
        .filter(visible_to(viewer))
        .filter(notes::reply_to.eq_any(&ids))
        .group_by(notes::reply_to)
        .select((notes::reply_to, count_star()))
        .load(conn)
        .await
        .map_err(db::internal)?;
    let reply_map: HashMap<String, i64> = reply_counts
        .into_iter()
        .filter_map(|(id, count)| id.map(|id| (id, count)))
        .collect();
    let renote_targets: Vec<_> = rows
        .iter()
        .take(page_len)
        .map(|row| {
            row.renote_of
                .as_ref()
                .filter(|_| row.pure_renote && !blocked_shares.contains(&row.id))
                .and_then(|id| target_positions.get(id).copied())
        })
        .collect();
    let mut hydrated = rows
        .into_iter()
        .map(|row| {
            let author = user_map
                .get(&row.author_id)
                .ok_or_else(|| auth::error(500, "작성자를 찾을 수 없습니다."))?;

            let mut reactions = reaction_map.remove(&row.id).unwrap_or_default();
            reactions.sort_by(|a, b| b.count.cmp(&a.count).then(a.emoji.cmp(&b.emoji)));
            let content = history.remove(&row.id).unwrap_or_default();
            Ok(Note {
                recipient_handles: recipients.remove(&row.id).unwrap_or_default(),
                allow_quotes: row.allow_quotes,
                title: content.title,
                poll: content.poll,
                my_renote_id: my_renotes.remove(&row.id),
                pure_renote: row.pure_renote,
                renote: row
                    .renote_of
                    .as_ref()
                    .filter(|_| !blocked_shares.contains(&row.id))
                    .filter(|id| !row.pure_renote || target_positions.contains_key(*id))
                    .and_then(|id| renotes.get(id))
                    .cloned(),
                renote_target: None,
                has_renote: row.renote_of.is_some(),
                public_id: row.misskey_id.unwrap_or_else(|| note_path_id(&row.id)),
                source_url: source_urls.remove(&row.id),
                source_site: site_profiles
                    .get(author.host.as_deref().unwrap_or(""))
                    .cloned(),
                id: row.id.clone(),
                author: author.account(following.contains(&author.id)),

                text: row.text,
                html: remote_body_icons
                    .get(&row.id)
                    .and_then(|body| body.body.clone()),
                is_mfm: row.is_mfm,
                body_emojis: body_emoji_names
                    .remove(&row.id)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|name| body_icons(&row.id).contains(name))
                    .collect(),
                html_emojis: remote_body_icons
                    .get(&row.id)
                    .map(|body| body.html_emojis.clone())
                    .unwrap_or_default(),
                cw: row.cw,
                visibility: parse_visibility(&row.visibility),
                created_at: row.created_at.to_rfc3339(),
                reply_to: row.reply_to.filter(|id| visible_parents.contains(id)),
                attachments: attachment_map.remove(&row.id).unwrap_or_default(),
                reactions,
                reply_count: reply_map.get(&row.id).copied().unwrap_or(0),
                bookmarked: bookmarks.contains(&row.id),
                is_mine: viewer == Some(row.author_id.as_str()),
                mentions: mention_map.remove(&row.id).unwrap_or_default(),
            })
        })
        .collect::<Result<Vec<_>, ServerFnError>>()?;

    // One batched lookup for the name emoji of every author on this page;
    // renote targets clone from here, so they carry the same entries.
    super::emojis::name::apply(conn, hydrated.iter_mut().map(|note| &mut note.author))
        .await
        .map_err(db::internal)?;

    // One batched lookup for the distinct remote authors' avatars under the
    // profile page's visibility rules; renote targets clone from here too,
    // so a pure renote's original inherits the same avatar.
    super::federation::actor::apply_remote_avatars(
        conn,
        viewer,
        hydrated.iter_mut().map(|note| &mut note.author),
    )
    .await;

    for (index, target) in renote_targets.into_iter().enumerate() {
        if let Some(target) = target {
            hydrated[index].renote_target = Some(Box::new(hydrated[target].clone()));
        }
    }

    hydrated.truncate(page_len);
    Ok(hydrated)
}

/// Batched `reaction_key -> icon_id` for the remote `:name@host:` tokens in
/// `emojis`, shared by note reaction chips and notification projection.
async fn remote_reaction_icons<'a>(
    conn: &mut AsyncPgConnection,
    emojis: impl IntoIterator<Item = &'a str>,
) -> Result<HashMap<String, String>, ServerFnError> {
    let mut keys: Vec<&str> = emojis
        .into_iter()
        .filter(|value| value.starts_with(':') && value.contains('@'))
        .collect();
    keys.sort_unstable();
    keys.dedup();
    if keys.is_empty() {
        return Ok(HashMap::new());
    }
    remote_reaction_emojis::table
        .filter(remote_reaction_emojis::reaction_key.eq_any(keys))
        .select((
            remote_reaction_emojis::reaction_key,
            remote_reaction_emojis::icon_id,
        ))
        .load::<(String, String)>(conn)
        .await
        .map(|pairs| pairs.into_iter().collect())
        .map_err(db::internal)
}

fn emoji_excerpt(
    document: &nyatilake_mfm::Document,
    names: &HashSet<String>,
    limit: usize,
) -> Option<(String, Vec<EmojiOccurrence>)> {
    use nyatilake_mfm::TextPart;
    let mut text = String::new();
    let mut emojis = Vec::new();
    let mut remaining = limit;

    nyatilake_mfm::visit_text(document, |part| {
        if remaining == 0 {
            return;
        }
        match part {
            TextPart::CustomEmoji(name) => {
                let token = format!(":{name}:");
                let length = token.chars().count();
                if remaining >= length && names.contains(name) {
                    emojis.push(EmojiOccurrence {
                        start: text.len(),
                        name: name.to_owned(),
                        image_alt: false,
                    });
                }
                text.extend(token.chars().take(remaining));
                remaining = remaining.saturating_sub(length);
            }
            TextPart::Text(part) => {
                let start = text.len();
                text.extend(part.chars().take(remaining));
                remaining -= text[start..].chars().count();
            }
        }
    });
    (!emojis.is_empty()).then_some((text, emojis))
}

pub(super) async fn page(
    conn: &mut AsyncPgConnection,
    mut query: notes::BoxedQuery<'static, Pg>,
    before: Option<String>,
    viewer: Option<&str>,
) -> Result<FeedPage, ServerFnError> {
    if let Some(before) = before {
        if before.len() > 64 {
            return Err(auth::error(400, "페이지 위치가 올바르지 않습니다."));
        }
        query = query.filter(notes::id.lt(before));
    }
    let rows = query
        .order(notes::id.desc())
        .limit(PAGE_SIZE + 1)
        .select(NoteRow::as_select())
        .load::<NoteRow>(conn)
        .await
        .map_err(db::internal)?;
    page_from_rows(conn, rows, viewer).await
}

async fn page_from_rows(
    conn: &mut AsyncPgConnection,
    mut rows: Vec<NoteRow>,
    viewer: Option<&str>,
) -> Result<FeedPage, ServerFnError> {
    let has_more = rows.len() > PAGE_SIZE as usize;
    rows.truncate(PAGE_SIZE as usize);
    let next_cursor = if has_more {
        rows.last().map(|n| n.id.clone())
    } else {
        None
    };
    Ok(FeedPage {
        items: hydrate(conn, rows, viewer).await?,
        next_cursor,
    })
}

pub async fn feed(
    kind: FeedKind,
    before: Option<String>,
    ceiling: Option<String>,
) -> Result<FeedPage, ServerFnError> {
    feed_as(kind, before, ceiling, auth::require_user().await?).await
}

pub(super) fn personal_notes(viewer: &str) -> notes::BoxedQuery<'static, Pg> {
    let mut query = visible_notes(Some(viewer)).filter(
        notes::author_id.ne_all(
            mutes::table
                .filter(mutes::muter_id.eq(viewer.to_owned()))
                .select(mutes::muted_id),
        ),
    );
    query = query.filter(
        notes::pure_renote.eq(false).or(notes::author_id.ne_all(
            renote_mutes::table
                .filter(renote_mutes::muter_id.eq(viewer.to_owned()))
                .select(renote_mutes::muted_id),
        )),
    );
    query = query.filter(notes::pure_renote.eq(false).or(diesel::dsl::sql::<diesel::sql_types::Bool>(
        "NOT EXISTS(SELECT FROM notes original JOIN accounts a ON a.id=original.author_id CROSS JOIN (SELECT ")
        .bind::<diesel::sql_types::Text,_>(viewer.to_owned())
        .sql("::text AS id) viewer WHERE original.id=notes.renote_of AND
             (original.deleted_at IS NOT NULL OR a.is_suspended OR federation_has_rule(a.host,'blocked')
              OR EXISTS(SELECT FROM mutes WHERE muted_id=a.id AND muter_id=viewer.id)
              OR EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,viewer.id),(viewer.id,a.id)))))")));
    query
}

fn local_notes(viewer: &str, ceiling: Option<&str>) -> notes::BoxedQuery<'static, Pg> {
    let mut query = personal_notes(viewer)
        .filter(notes::local_author)
        .filter(notes::visibility.eq(diesel::dsl::sql::<diesel::sql_types::Text>("'public'")));
    if let Some(ceiling) = ceiling {
        query = query.filter(notes::id.le(ceiling.to_owned()));
    }
    query
}

async fn social_rows(
    conn: &mut AsyncPgConnection,
    viewer: &str,
    before: Option<&str>,
    ceiling: Option<&str>,
) -> diesel::QueryResult<Vec<NoteRow>> {
    let mut local = local_notes(viewer, ceiling);
    if let Some(before) = before {
        local = local.filter(notes::id.lt(before.to_owned()));
    }
    let mut ids: Vec<_> = home::rows(conn, viewer, before, ceiling)
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect();
    ids.extend(
        local
            .select(notes::id)
            .order(notes::id.desc())
            .limit(PAGE_SIZE + 1)
            .load::<String>(conn)
            .await?,
    );
    // Both candidate reads already checked visibility in this transaction's snapshot.
    notes::table
        .filter(notes::id.eq_any(ids))
        .order(notes::id.desc())
        .limit(PAGE_SIZE + 1)
        .select(NoteRow::as_select())
        .load(conn)
        .await
}

pub async fn feed_as(
    kind: FeedKind,
    before: Option<String>,
    ceiling: Option<String>,
    user: UserRow,
) -> Result<FeedPage, ServerFnError> {
    if before.iter().chain(&ceiling).any(|id| id.len() > 64) {
        return Err(auth::error(400, "페이지 위치가 올바르지 않습니다."));
    }
    let mut conn = db::connection().await?;
    match kind {
        FeedKind::Home | FeedKind::Social => conn
            .build_transaction()
            .read_only()
            .repeatable_read()
            .run::<_, TransactionError, _>(async |conn| {
                let rows = if kind == FeedKind::Social {
                    social_rows(conn, &user.id, before.as_deref(), ceiling.as_deref()).await?
                } else {
                    home::rows(conn, &user.id, before.as_deref(), ceiling.as_deref()).await?
                };
                Ok(page_from_rows(conn, rows, Some(&user.id)).await?)
            })
            .await
            .map_err(|err| err.0),
        FeedKind::Local => {
            let query = local_notes(&user.id, ceiling.as_deref());
            page(&mut conn, query, before, Some(&user.id)).await
        }
    }
}

pub async fn public_preview() -> Result<FeedPage, ServerFnError> {
    let mut conn = db::connection().await?;
    let rows = visible_notes(None)
        .filter(notes::reference_only.eq(false))
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>("NOT EXISTS(SELECT FROM accounts a WHERE a.id=notes.author_id AND federation_has_rule(a.host,'silenced'))"))
        .filter(notes::visibility.eq("public"))
        .order(notes::id.desc())
        .limit(6)
        .select(NoteRow::as_select())
        .load::<NoteRow>(&mut conn)
        .await
        .map_err(db::internal)?;
    Ok(FeedPage {
        items: hydrate(&mut conn, rows, None).await?,
        next_cursor: None,
    })
}

pub async fn lookup_notes(ids: Vec<String>) -> Result<Vec<Note>, ServerFnError> {
    let user = auth::require_user().await?;
    lookup_notes_as(ids, Some(&user.id)).await
}

pub async fn lookup_notes_as(
    ids: Vec<String>,
    viewer: Option<&str>,
) -> Result<Vec<Note>, ServerFnError> {
    if ids.len() > 200 || ids.iter().any(|id| id.len() > 64) {
        return Err(auth::error(400, "한 번에 조회할 글이 너무 많습니다."));
    }
    let mut conn = db::connection().await?;
    let rows = visible_notes(viewer)
        .filter(notes::id.eq_any(ids))
        .select(NoteRow::as_select())
        .load::<NoteRow>(&mut conn)
        .await
        .map_err(db::internal)?;
    hydrate(&mut conn, rows, viewer).await
}

async fn note_for_url(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    id: &str,
) -> Result<NoteRow, ServerFnError> {
    visible_notes(viewer)
        .filter(
            notes::id
                .eq(note_db_id(id))
                .or(notes::misskey_id.eq(id.to_owned())),
        )
        .order(notes::misskey_id.eq(id.to_owned()).desc().nulls_last())
        .select(NoteRow::as_select())
        .first(conn)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))
}

pub async fn thread(id: String) -> Result<NoteThread, ServerFnError> {
    let user = auth::current_user().await?;
    thread_as(id, user.as_ref().map(|u| u.id.as_str())).await
}

pub async fn thread_as(id: String, viewer: Option<&str>) -> Result<NoteThread, ServerFnError> {
    let mut conn = db::connection().await?;
    read_thread(&mut conn, &id, viewer).await
}

async fn read_thread(
    conn: &mut AsyncPgConnection,
    id: &str,
    viewer: Option<&str>,
) -> Result<NoteThread, ServerFnError> {
    let row = note_for_url(conn, viewer, id).await?;
    let note = hydrate(conn, vec![row], viewer)
        .await?
        .pop()
        .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))?;
    let content = note.renote_target.as_deref().unwrap_or(&note);
    let parent = if let Some(parent_id) = content.reply_to.as_ref().filter(|_| !content.pure_renote)
    {
        let parent = visible_notes(viewer)
            .filter(notes::id.eq(parent_id.clone()))
            .select(NoteRow::as_select())
            .first::<NoteRow>(conn)
            .await
            .optional()
            .map_err(db::internal)?;
        match parent {
            Some(parent) => hydrate(conn, vec![parent], viewer).await?.pop(),
            None => None,
        }
    } else {
        None
    };

    let replies = if content.pure_renote {
        FeedPage {
            items: Vec::new(),
            next_cursor: None,
        }
    } else {
        page(
            conn,
            visible_notes(viewer).filter(notes::reply_to.eq(content.id.clone())),
            None,
            viewer,
        )
        .await?
    };
    Ok(NoteThread {
        note,
        parent,
        replies,
    })
}

pub async fn replies(id: String, before: Option<String>) -> Result<FeedPage, ServerFnError> {
    let user = auth::current_user().await?;
    let viewer = user.as_ref().map(|u| u.id.as_str());
    let mut conn = db::connection().await?;
    read_replies(&mut conn, &id, before, viewer).await
}

async fn read_replies(
    conn: &mut AsyncPgConnection,
    id: &str,
    before: Option<String>,
    viewer: Option<&str>,
) -> Result<FeedPage, ServerFnError> {
    let row = note_for_url(conn, viewer, id).await?;
    let id = if row.pure_renote {
        let note = hydrate(conn, vec![row], viewer).await?.pop();
        let Some(target) = note.and_then(|note| note.renote_target) else {
            return Ok(FeedPage {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        target.id
    } else {
        row.id
    };
    page(
        conn,
        visible_notes(viewer).filter(notes::reply_to.eq(id)),
        before,
        viewer,
    )
    .await
}

pub async fn profile(
    username: String,
    before: Option<String>,
) -> Result<ProfileView, ServerFnError> {
    let current = auth::current_user().await?;
    profile_as(username, before, current.as_ref().map(|u| u.id.as_str())).await
}

pub async fn profile_as(
    username: String,
    before: Option<String>,
    viewer: Option<&str>,
) -> Result<ProfileView, ServerFnError> {
    let mut conn = db::connection().await?;
    let handle = username.trim_start_matches('@');
    let (username, host) = match handle.split_once('@') {
        Some((name, host)) => (name.to_ascii_lowercase(), Some(host.to_ascii_lowercase())),
        None => (handle.to_ascii_lowercase(), None),
    };

    let mut query = accounts::table
        .filter(accounts::username.eq(username))
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "NOT federation_has_rule(accounts.host,'blocked')",
        ))
        .filter(accounts::is_suspended.eq(false))
        .into_boxed();
    if viewer.is_none() {
        query = query.filter(guest_profile_visible());
    }
    query = match host {
        Some(host) => query.filter(accounts::host.eq(host)),
        None => query.filter(accounts::host.is_null()),
    };
    let user = query
        .select(UserRow::as_select())
        .first::<UserRow>(&mut conn)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "사용자를 찾을 수 없습니다."))?;

    let relationship = match viewer {
        Some(viewer) => {
            Some(super::relationships::relationship(&mut conn, viewer, &user.id).await?)
        }
        None => None,
    };
    let mut profile_user = user.account(relationship.as_ref().is_some_and(|r| r.following));
    // Remote actors render avatar/banner straight from their stored Person;
    // one lookup here, never per feed author.
    super::federation::actor::apply_remote_assets(&mut conn, viewer, &mut profile_user).await;
    super::emojis::name::apply(&mut conn, std::iter::once(&mut profile_user))
        .await
        .map_err(db::internal)?;
    let notes = page(
        &mut conn,
        visible_notes(viewer).filter(notes::author_id.eq(user.id.clone())),
        before,
        viewer,
    )
    .await?;

    Ok(ProfileView {
        user: profile_user,
        relationship,
        notes,
    })
}

fn validate_note(input: &CreateNote) -> Result<(), ServerFnError> {
    if input.recipient_handles.len() > 32
        || input.visibility != Visibility::Specified && !input.recipient_handles.is_empty()
    {
        return Err(auth::error(400, "수신자와 공개 범위를 확인해 주세요."));
    }
    if input.text.chars().count() > 5000
        || input.cw.as_ref().is_some_and(|cw| cw.chars().count() > 200)
    {
        return Err(auth::error(
            400,
            "본문은 5000자, 내용 경고는 200자까지 작성할 수 있습니다.",
        ));
    }

    if let Some(poll) = &input.poll {
        super::polls::validate(poll)?;
    }
    if input.text.trim().is_empty() && input.attachment_ids.is_empty() && input.poll.is_none() {
        return Err(auth::error(400, "본문 또는 첨부 파일을 넣어 주세요."));
    }
    if input.attachment_ids.len() > 4
        || input.attachment_ids.iter().collect::<HashSet<_>>().len() != input.attachment_ids.len()
    {
        return Err(auth::error(400, "첨부는 중복 없이 4개까지 가능합니다."));
    }

    let sensitive = &input.sensitive_attachment_ids;
    if sensitive.len() > input.attachment_ids.len()
        || sensitive.iter().collect::<HashSet<_>>().len() != sensitive.len()
        || sensitive
            .iter()
            .any(|id| !input.attachment_ids.contains(id))
    {
        return Err(auth::error(
            400,
            "민감 표시할 파일은 이 글의 첨부에서 중복 없이 선택해 주세요.",
        ));
    }

    if input.attachment_alts.len() > 4
        || input
            .attachment_alts
            .iter()
            .any(|(id, alt)| !input.attachment_ids.contains(id) || alt.chars().count() > 1500)
    {
        return Err(auth::error(
            400,
            "첨부한 파일의 대체 텍스트는 1500자까지 작성할 수 있습니다.",
        ));
    }
    if input.request_id.is_empty() || input.request_id.len() > 128 {
        return Err(auth::error(400, "작성 요청 식별자가 올바르지 않습니다."));
    }
    Ok(())
}

pub(crate) async fn notify(
    conn: &mut AsyncPgConnection,
    recipient: &str,
    actor: &str,
    kind: &str,
    note: Option<&str>,
    detail: &str,
) -> Result<(), ServerFnError> {
    if recipient == actor {
        return Ok(());
    }

    let eligible = accounts::table
        .find(recipient)
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .select(accounts::id)
        .first::<String>(conn)
        .await
        .optional()
        .map_err(db::internal)?;
    if eligible.is_none() || relationship_blocked(conn, recipient, actor).await? {
        return Ok(());
    }
    if diesel::select(exists(mutes::table.find((recipient, actor))))
        .get_result::<bool>(conn)
        .await
        .map_err(db::internal)?
    {
        return Ok(());
    }

    let notification_id: String = diesel::insert_into(notices::table)
        .values((
            notices::id.eq(Uuid::now_v7().to_string()),
            notices::account_id.eq(recipient),
            notices::actor_id.eq(actor),
            notices::kind.eq(kind),
            notices::note_id.eq(note),
            notices::detail.eq(detail),
        ))
        .on_conflict((
            notices::account_id,
            notices::actor_id,
            notices::kind,
            notices::note_id,
        ))
        .do_update()
        .set((
            notices::detail.eq(detail),
            notices::read_at.eq(None::<DateTime<Utc>>),
        ))
        .returning(notices::id)
        .get_result(conn)
        .await
        .map_err(db::internal)?;

    emit_event(
        conn,
        "notification.changed",
        &notification_id,
        1,
        json!({"account_id":recipient,"actor_id":actor,"notification_id":notification_id}),
    )
    .await
}

pub async fn relationship_blocked(
    conn: &mut AsyncPgConnection,
    left: &str,
    right: &str,
) -> Result<bool, ServerFnError> {
    diesel::select(exists(
        blocks::table.filter(
            blocks::blocker_id
                .eq(left)
                .and(blocks::blocked_id.eq(right))
                .or(blocks::blocker_id
                    .eq(right)
                    .and(blocks::blocked_id.eq(left))),
        ),
    ))
    .get_result(conn)
    .await
    .map_err(db::internal)
}

async fn store_mentions(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    author_id: &str,
    handles: &[String],
    reply_author: Option<&str>,
    direct: &[String],
) -> Result<(), ServerFnError> {
    let usernames: Vec<_> = handles
        .iter()
        .map(|s| s.split('@').next().unwrap_or_default())
        .collect();
    let users = accounts::table
        .filter(accounts::username.eq_any(usernames))
        .filter(accounts::is_suspended.eq(false))
        .select(UserRow::as_select())
        .load::<UserRow>(conn)
        .await
        .map_err(db::internal)?;

    for user in users {
        if !handles.contains(&user.account(false).handle().to_ascii_lowercase())
            || relationship_blocked(conn, author_id, &user.id).await?
            || !can_view_note_with(conn, Some(&user.id), note_id).await?
        {
            continue;
        }
        diesel::insert_into(note_mentions::table)
            .values((
                note_mentions::note_id.eq(note_id),
                note_mentions::account_id.eq(&user.id),
            ))
            .on_conflict_do_nothing()
            .execute(conn)
            .await
            .map_err(db::internal)?;
        if reply_author != Some(user.id.as_str()) && !direct.contains(&user.id) {
            notify(conn, &user.id, author_id, "mention", Some(note_id), "").await?;
        }
    }
    Ok(())
}

pub async fn create(input: CreateNote) -> Result<Note, ServerFnError> {
    create_as(input, auth::mutation_user().await?).await
}

pub async fn create_as(mut input: CreateNote, user: UserRow) -> Result<Note, ServerFnError> {
    auth::ensure_local_actor(&user)?;
    validate_note(&input)?;
    let mut mentions = mention_handles(&input.text);
    super::direct::normalize_handles(&mut mentions);
    if mentions.len() > 32 {
        return Err(auth::error(400, "멘션은 글 하나에 32명까지 가능합니다."));
    }
    if input.visibility == Visibility::Specified {
        if input.recipient_handles.is_empty() {
            input.recipient_handles.clone_from(&mentions);
        } else {
            super::direct::normalize_handles(&mut input.recipient_handles);
        }
        super::direct::resolve_handles(&mut input.recipient_handles, &user).await?;
    }
    let mut conn = db::connection().await?;
    let user_id = user.id.clone();
    let id = (*conn)
        .transaction::<String, TransactionError, _>(async move |conn| {
            // The account lock makes request idempotency and attachment claiming atomic for this author.
            accounts::table
                .find(&user_id)
                .for_update()
                .select(accounts::id)
                .first::<String>(conn)
                .await
                .map_err(db::internal)?;

            if let Some(existing) = notes::table
                .filter(notes::author_id.eq(&user_id))
                .filter(notes::request_id.eq(&input.request_id))
                .select(NoteRow::as_select())
                .first::<NoteRow>(conn)
                .await
                .optional()
                .map_err(db::internal)?
            {
                if existing.deleted_at.is_some() {
                    return Err(auth::error(409, "이미 삭제된 작성 요청입니다.").into());
                }
                return Ok(existing.id);
            }
            ensure_outbox_budget(conn).await?;
            let parent = if let Some(parent) = &input.reply_to {
                Some(visible_row(conn, Some(&user_id), parent).await?)
            } else {
                None
            };
            let direct_parent = parent.as_ref().filter(|n| n.visibility == "specified");
            if direct_parent.is_some() && input.visibility != Visibility::Specified {
                return Err(auth::error(403,"다이렉트 글의 공개 범위를 넓힐 수 없습니다.").into());
            }
            let recipients = if input.visibility == Visibility::Specified {
                super::direct::select(conn,&user_id,&input.recipient_handles,direct_parent.map(|n|n.id.as_str())).await?
            } else {Vec::new()};

            if parent.as_ref().is_some_and(|n| n.visibility == "followers")
                && input.visibility != Visibility::Followers
            {
                return Err(auth::error(
                    400,
                    "팔로워 공개 글의 답글은 원글의 공개 범위를 유지해야 합니다.",
                )
                .into());
            }
            let audience = parent
                .as_ref()
                .filter(|n| n.visibility == "followers")
                .map(|n| n.audience_id.clone())
                .unwrap_or_else(|| user_id.clone());
            let mut quote = None;
            if let Some(target_id) = &input.quote_id {
                if input.reply_to.is_some() || !matches!(input.visibility, Visibility::Public | Visibility::Home) {
                    return Err(auth::error(400, "인용은 공개 또는 홈 범위의 독립 글로 작성해 주세요.").into());
                }
                let target = super::federation::quotes::target(conn, target_id, &user_id)
                    .await.map_err(db::internal)?
                    .ok_or_else(|| auth::error(404, "인용할 수 있는 공개 글을 찾을 수 없습니다."))?;
                if target.permits(&user_id) {
                    quote = Some(target_id.clone());
                } else {
                    super::federation::quotes::append_link(&mut input.text, &target.link);
                    validate_note(&input)?;
                }
            }

            let attached = media::table
                .filter(media::id.eq_any(&input.attachment_ids))
                .filter(media::owner_id.eq(&user_id))
                .filter(media::note_id.is_null()).filter(super::profile_images::unclaimed())
                .order(media::id.asc())
                .for_update()
                .select(MediaRow::as_select())
                .load::<MediaRow>(conn)
                .await
                .map_err(db::internal)?;
            if attached.len() != input.attachment_ids.len()
                || attached
                    .iter()
                    .any(|m| m.owner_id != user_id || m.note_id.is_some())
            {
                return Err(auth::error(400, "첨부 파일을 사용할 수 없습니다.").into());
            }

            let id = Uuid::now_v7().to_string();
            diesel::insert_into(notes::table)
                .values((
                    notes::id.eq(&id),
                    notes::author_id.eq(&user_id),
                    notes::local_author.eq(true),
                    notes::audience_id.eq(&audience),
                    notes::text.eq(&input.text),
                    notes::cw.eq(input.cw.filter(|cw| !cw.is_empty())),
                    notes::visibility.eq(visibility_name(input.visibility)),
                    notes::reply_to.eq(&input.reply_to),
                    notes::request_id.eq(input.request_id),
                    notes::renote_of.eq(quote),
                    notes::allow_quotes.eq(input.allow_quotes && input.visibility == Visibility::Public),
                ))
                .execute(conn)
                .await
                .map_err(db::internal)?;
            if let Some(poll) = &input.poll {
                super::polls::create(conn, &id, poll).await?;
            }

            if !input.attachment_ids.is_empty() {
                let claimed = diesel::update(
                    media::table
                        .filter(media::id.eq_any(&input.attachment_ids))
                        .filter(media::owner_id.eq(&user_id))
                        .filter(media::note_id.is_null()).filter(super::profile_images::unclaimed()),
                )
                .set((media::note_id.eq(&id), media::sensitive.eq(media::id.eq_any(&input.sensitive_attachment_ids))))
                .execute(conn)
                .await
                .map_err(db::internal)?;
                if claimed != input.attachment_ids.len() {
                    return Err(auth::error(
                        409,
                        "첨부 파일이 변경되었습니다. 다시 시도해 주세요.",
                    )
                    .into());
                }

                for (attachment_id, alt) in input.attachment_alts {
                    diesel::update(
                        media::table
                            .find(attachment_id)
                            .filter(media::owner_id.eq(&user_id))
                            .filter(media::note_id.eq(&id)),
                    )
                    .set(media::alt.eq(alt))
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;
                }
            }
            if !recipients.is_empty() {
                super::direct::store(conn,&id,&recipients).await.map_err(db::internal)?;
                for recipient in &recipients {
                    if !parent.as_ref().is_some_and(|p| p.author_id == *recipient) {
                        notify(conn,recipient,&user_id,"mention",Some(&id),"").await?;
                    }
                }
            }
            store_mentions(conn, &id, &user_id, &mentions, parent.as_ref().map(|n| n.author_id.as_str()), &recipients).await?;
            super::federation::outgoing::enqueue_note_created(conn, &id).await?;
            if let Some(parent) = parent.filter(|p| input.visibility != Visibility::Specified || recipients.contains(&p.author_id)) {
                notify(conn, &parent.author_id, &user_id, "reply", Some(&id), "").await?;
            }

            emit_event(
                conn,
                "note.created",
                &id,
                1,
                json!({"note_id":id,"author_id":user_id,"audience_id":audience,
                    "visibility":visibility_name(input.visibility),"reply_to":input.reply_to,"author_local":true}),
            )
            .await?;
            Ok(id)
        })
        .await
        .map_err(|error| error.0)?;
    let row = visible_row(&mut conn, Some(&user.id), &id).await?;
    hydrate(&mut conn, vec![row], Some(&user.id))
        .await?
        .pop()
        .ok_or_else(|| auth::error(500, "저장한 글을 읽을 수 없습니다."))
}

pub async fn renote(
    target_id: String,
    visibility: Visibility,
    request_id: String,
) -> Result<String, ServerFnError> {
    use diesel::sql_types::Text;
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;
    if !matches!(visibility, Visibility::Public | Visibility::Home) {
        return Err(auth::error(
            400,
            "리노트는 공개 또는 홈으로 공유할 수 있습니다.",
        ));
    }
    let request = Uuid::parse_str(&request_id)
        .map_err(|_| auth::error(400, "요청 식별자가 올바르지 않습니다."))?;
    let request = format!("renote-local:{request}");
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<String, TransactionError, _>(async |conn| {
            let pair = format!("{}:{}", user.id, target_id);
            diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1,790331))")
                .bind::<Text, _>(&pair)
                .execute(conn)
                .await
                .map_err(db::internal)?;

            if let Some((id, original, previous, deleted)) = notes::table
                .filter(notes::author_id.eq(&user.id))
                .filter(notes::request_id.eq(&request))
                .select((
                    notes::id,
                    notes::renote_of,
                    notes::visibility,
                    notes::deleted_at.is_not_null(),
                ))
                .first::<(String, Option<String>, String, bool)>(conn)
                .await
                .optional()
                .map_err(db::internal)?
            {
                if deleted
                    || original.as_deref() != Some(&target_id)
                    || previous != visibility_name(visibility)
                {
                    return Err(auth::error(409, "이 요청 식별자는 이미 사용했습니다.").into());
                }
                return Ok(id);
            }

            let target = notes::table
                .find(&target_id)
                .filter(notes::deleted_at.is_null())
                .filter(notes::visibility.eq("public"))
                .filter(notes::pure_renote.eq(false))
                .select(notes::author_id)
                .for_share()
                .first::<String>(conn)
                .await
                .optional()
                .map_err(db::internal)?;
            if target.is_none() || !can_view_note_with(conn, Some(&user.id), &target_id).await? {
                return Err(auth::error(404, "공유할 수 있는 공개 글을 찾을 수 없습니다.").into());
            }
            if let Some(existing) = notes::table
                .filter(notes::author_id.eq(&user.id))
                .filter(notes::renote_of.eq(&target_id))
                .filter(notes::pure_renote)
                .filter(notes::deleted_at.is_null())
                .order(notes::id.desc())
                .select(notes::id)
                .first::<String>(conn)
                .await
                .optional()
                .map_err(db::internal)?
            {
                return Ok(existing);
            }

            ensure_outbox_budget(conn).await?;
            let id = Uuid::now_v7().to_string();
            diesel::insert_into(notes::table)
                .values((
                    notes::id.eq(&id),
                    notes::author_id.eq(&user.id),
                    notes::local_author.eq(true),
                    notes::audience_id.eq(&user.id),
                    notes::text.eq(""),
                    notes::visibility.eq(visibility_name(visibility)),
                    notes::request_id.eq(&request),
                    notes::renote_of.eq(&target_id),
                    notes::pure_renote.eq(true),
                ))
                .execute(conn)
                .await
                .map_err(db::internal)?;
            super::federation::outgoing::enqueue_note_created(conn, &id).await?;
            emit_event(
                conn,
                "note.created",
                &id,
                1,
                json!({"note_id":id,"author_id":user.id,
            "audience_id":user.id,"visibility":visibility_name(visibility),"author_local":true}),
            )
            .await?;

            Ok(id)
        })
        .await
        .map_err(|error| error.0)
}

pub async fn delete(id: String) -> Result<(), ServerFnError> {
    delete_as(id, auth::mutation_user().await?).await
}

pub async fn delete_as(id: String, user: UserRow) -> Result<(), ServerFnError> {
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), TransactionError, _>(async move |conn| {
            let note = notes::table
                .find(&id)
                .for_update()
                .select(NoteRow::as_select())
                .first::<NoteRow>(conn)
                .await
                .optional()
                .map_err(db::internal)?
                .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))?;
            if note.author_id != user.id {
                return Err(auth::error(403, "본인의 글만 삭제할 수 있습니다.").into());
            }
            if note.deleted_at.is_some() {
                return Ok(());
            }
            ensure_outbox_budget(conn).await?;
            super::federation::outgoing::enqueue_note_deleted(conn, &id).await?;

            diesel::update(notes::table.find(&id))
                .set((
                    notes::deleted_at.eq(Utc::now()),
                    notes::text.eq(""),
                    notes::cw.eq(None::<String>),
                    notes::version.eq(note.version + 1),
                ))
                .execute(conn)
                .await
                .map_err(db::internal)?;
            super::note_history::clear(conn, &id)
                .await
                .map_err(db::internal)?;
            diesel::delete(reactions::table.filter(reactions::note_id.eq(&id)))
                .execute(conn)
                .await
                .map_err(db::internal)?;

            emit_event(
                conn,
                "note.deleted",
                &id,
                note.version + 1,
                json!({"note_id":id,"author_id":user.id,"audience_id":note.audience_id,
                    "visibility":note.visibility,"reply_to":note.reply_to,"author_local":true}),
            )
            .await?;
            Ok(())
        })
        .await
        .map_err(|error| error.0)
}

pub async fn vote(note_id: String, choice: i32) -> Result<Note, ServerFnError> {
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), TransactionError, _>(async |conn| {
            super::polls::vote(
                conn,
                &note_id,
                &user.id,
                super::polls::Choice::Index(choice),
            )
            .await?;
            Ok(())
        })
        .await
        .map_err(|error| error.0)?;
    let note = visible_row(&mut conn, Some(&user.id), &note_id).await?;
    hydrate(&mut conn, vec![note], Some(&user.id))
        .await?
        .pop()
        .ok_or_else(|| auth::error(404, "투표를 찾을 수 없습니다."))
}

pub async fn react(note_id: String, emoji: Option<String>) -> Result<Note, ServerFnError> {
    react_as(note_id, emoji, auth::mutation_user().await?).await
}

pub async fn react_as(
    note_id: String,
    emoji: Option<String>,
    user: UserRow,
) -> Result<Note, ServerFnError> {
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    let actor_id = user.id.clone();
    let id = note_id.clone();
    (*conn)
        .transaction::<(), TransactionError, _>(async move |conn| {
            let note = notes::table
                .find(&id)
                .for_update()
                .select(NoteRow::as_select())
                .first::<NoteRow>(conn)
                .await
                .optional()
                .map_err(db::internal)?
                .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))?;
            if !can_view_note_with(conn, Some(&actor_id), &id).await? {
                return Err(auth::error(404, "글을 찾을 수 없거나 볼 수 없습니다.").into());
            }
            if note.visibility == "specified" {
                return Err(auth::error(403, "다이렉트 글은 읽기 전용입니다.").into());
            }
            let previous = reactions::table
                .find((&id, &actor_id))
                .select(reactions::emoji)
                .first::<String>(conn)
                .await
                .optional()
                .map_err(db::internal)?;

            if previous == emoji {
                return Ok(());
            }
            if let Some(value) = &emoji {
                let allowed = match local_emoji_name(value) {
                    Some(name) => super::emojis::registered(conn, name).await?,
                    None => REACTION_CHOICES.contains(&value.as_str()),
                };
                if !allowed {
                    return Err(auth::error(400, "지원하지 않는 리액션입니다.").into());
                }
            }
            ensure_outbox_budget(conn).await?;
            super::federation::outgoing::enqueue_reaction(
                conn, &id, &actor_id, previous.as_deref(), emoji.as_deref(),
            ).await?;

            match &emoji {
                Some(emoji) => {
                    diesel::insert_into(reactions::table)
                        .values((
                            reactions::note_id.eq(&id),
                            reactions::account_id.eq(&actor_id),
                            reactions::emoji.eq(emoji),
                        ))
                        .on_conflict((reactions::note_id, reactions::account_id))
                        .do_update()
                        .set(reactions::emoji.eq(emoji))
                        .execute(conn)
                        .await
                        .map_err(db::internal)?;
                    notify(
                        conn,
                        &note.author_id,
                        &actor_id,
                        "reaction",
                        Some(&id),
                        emoji,
                    )
                    .await?;
                }

                None => {
                    diesel::delete(reactions::table.find((&id, &actor_id)))
                        .execute(conn)
                        .await
                        .map_err(db::internal)?;
                }
            }
            diesel::update(notes::table.find(&id))
                .set(notes::version.eq(note.version + 1))
                .execute(conn)
                .await
                .map_err(db::internal)?;
            let author_local = accounts::table.find(&note.author_id)
                .select(accounts::host.is_null()).first::<bool>(conn).await.map_err(db::internal)?;
            emit_event(
                conn,
                "reaction.changed",
                &id,
                note.version + 1,
                json!({"note_id":id,"author_id":note.author_id,"actor_id":actor_id,
                    "audience_id":note.audience_id,"visibility":note.visibility,"reply_to":note.reply_to,"author_local":author_local}),
            )
            .await?;

            Ok(())
        })
        .await
        .map_err(|error| error.0)?;
    let row = visible_row(&mut conn, Some(&user.id), &note_id).await?;
    hydrate(&mut conn, vec![row], Some(&user.id))
        .await?
        .pop()
        .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))
}

pub async fn follow(user_id: String, following: bool) -> Result<Account, ServerFnError> {
    follow_as(user_id, following, auth::mutation_user().await?).await
}

pub async fn lock_relationship(
    conn: &mut AsyncPgConnection,
    left: &str,
    right: &str,
) -> Result<(), ServerFnError> {
    let locked = accounts::table
        .filter(accounts::id.eq_any([left, right]))
        .order(accounts::id.asc())
        .for_update()
        .select(accounts::id)
        .load::<String>(conn)
        .await
        .map_err(db::internal)?;
    if locked.len() != 2 {
        return Err(auth::error(404, "사용자를 찾을 수 없습니다."));
    }
    Ok(())
}

pub async fn follow_as(
    user_id: String,
    following: bool,
    current: UserRow,
) -> Result<Account, ServerFnError> {
    auth::ensure_local_actor(&current)?;
    if current.id == user_id {
        return Err(auth::error(400, "자신을 팔로우할 수 없습니다."));
    }
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<Account, TransactionError, _>(async move |conn| {
            lock_relationship(conn, &current.id, &user_id).await?;
            let user = accounts::table
                .find(&user_id)
                .filter(accounts::is_suspended.eq(false))
                .select(UserRow::as_select())
                .first::<UserRow>(conn)
                .await
                .optional()
                .map_err(db::internal)?
                .ok_or_else(|| auth::error(404, "사용자를 찾을 수 없습니다."))?;
            if following && relationship_blocked(conn, &current.id, &user_id).await? {
                return Err(auth::error(403, "차단된 관계에서는 팔로우할 수 없습니다.").into());
            }
            use super::schema::federation_follows as requests;
            ensure_outbox_budget(conn).await?;
            let local = user.host.is_none();
            let existing = || {
                requests::table
                    .find((&current.id, &user_id))
                    .filter(requests::state.eq("pending"))
            };

            if local
                && following
                && !diesel::select(exists(follows::table.find((&current.id, &user_id))))
                    .get_result::<bool>(conn)
                    .await
                    .map_err(db::internal)?
                && (super::relationships::follow_approval_required(conn, &user_id)
                    .await
                    .map_err(db::internal)?
                    || diesel::select(exists(existing()))
                        .get_result::<bool>(conn)
                        .await
                        .map_err(db::internal)?)
            {
                let inserted = diesel::insert_into(requests::table)
                    .values((
                        requests::follower_id.eq(&current.id),
                        requests::followee_id.eq(&user_id),
                        requests::state.eq("pending"),
                    ))
                    .on_conflict_do_nothing()
                    .execute(conn)
                    .await
                    .map_err(db::internal)?;

                if inserted > 0 {
                    emit_event(
                        conn,
                        "follow.request",
                        &current.id,
                        1,
                        json!({"actor_id":current.id,"target_id":user_id}),
                    )
                    .await?;
                }
                return Ok(user.account(false));
            }
            let request_changed = if local {
                !following
                    && diesel::delete(existing())
                        .execute(conn)
                        .await
                        .map_err(db::internal)?
                        > 0
            } else {
                super::federation::outgoing::enqueue_follow(conn, &current.id, &user_id, following)
                    .await?
            };

            let changed = if following && local {
                diesel::insert_into(follows::table)
                    .values((
                        follows::follower_id.eq(&current.id),
                        follows::followee_id.eq(&user_id),
                    ))
                    .on_conflict_do_nothing()
                    .execute(conn)
                    .await
                    .map_err(db::internal)?
            } else if !following {
                diesel::delete(follows::table.find((&current.id, &user_id)))
                    .execute(conn)
                    .await
                    .map_err(db::internal)?
            } else {
                0
            };

            if changed > 0 {
                if following {
                    notify(conn, &user_id, &current.id, "follow", None, "").await?;
                }
                emit_event(
                    conn,
                    "follow.changed",
                    &current.id,
                    1,
                    json!({"actor_id":current.id,"target_id":user_id,"following":following}),
                )
                .await?;
            }
            if changed == 0 && request_changed {
                emit_event(
                    conn,
                    "follow.request",
                    &current.id,
                    1,
                    json!({"actor_id":current.id,"target_id":user_id}),
                )
                .await?;
            }

            let accepted = diesel::select(exists(follows::table.find((&current.id, &user_id))))
                .get_result::<bool>(conn)
                .await
                .map_err(db::internal)?;
            Ok(user.account(accepted))
        })
        .await
        .map_err(|error| error.0)
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = notices)]
struct NoticeRow {
    id: String,
    actor_id: String,
    kind: String,
    note_id: Option<String>,
    detail: String,
    created_at: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
}

fn visible_notifications(viewer: &str) -> notices::BoxedQuery<'static, Pg> {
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
            notices::actor_id.eq_any(
                accounts::table
                    .filter(accounts::is_suspended.eq(false))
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

fn notification_excerpt(cw: Option<&str>, text: &str) -> String {
    cw.unwrap_or(text).chars().take(140).collect()
}

/// Same-origin icon route for a reaction emoji, shared by note reaction
/// chips and notification projection: a remote `:name@host:` token resolves
/// through the ingested icon table, a local `:shortcode:` only when the name
/// is a registered emoji. Anything else, a unicode emoji or an emoji whose
/// icon this instance cannot serve, renders as its own text.
fn reaction_icon_route(
    emoji: &str,
    local_icons: &HashSet<String>,
    remote_icons: &HashMap<String, String>,
) -> Option<String> {
    if emoji.starts_with(':') && emoji.contains('@') {
        remote_icons
            .get(emoji)
            .map(|id| format!("/remote-emoji-icons/{id}"))
    } else {
        local_emoji_name(emoji)
            .filter(|name| local_icons.contains(*name))
            .map(|name| format!("/emoji-icons/{name}"))
    }
}

#[derive(Clone, Default)]
struct NoticeExcerpt {
    text: String,
    emojis: Vec<EmojiOccurrence>,
    remote: bool,
}

/// A notification's view of a subject note. A CW-hidden note shows the plain
/// warning title only. An MFM body may show images for a local note's
/// registered names or a remote note's own tag names; a remote HTML note
/// reuses its tag-derived positions, kept only where the excerpt still holds
/// the whole token. Anything else stays plain text.
fn notice_excerpt(
    plain: &str,
    warned: bool,
    local: bool,
    document: Option<&nyatilake_mfm::Document>,
    local_icons: &HashSet<String>,
    body: Option<&super::emojis::body::Resolved>,
) -> NoticeExcerpt {
    let mut out = NoticeExcerpt {
        text: plain.to_owned(),
        ..Default::default()
    };
    if warned {
        return out;
    }
    let no_names = HashSet::new();
    if let Some(parsed) = document {
        let names = match (local, body) {
            (true, _) => local_icons,
            (false, Some(source)) => &source.names,
            (false, None) => &no_names,
        };
        if let Some((text, emojis)) = emoji_excerpt(parsed, names, 140) {
            out.text = text;
            out.emojis = emojis;
            out.remote = !local && !out.emojis.is_empty();
            return out;
        }
    }
    if let Some(source) = body.filter(|_| !local) {
        out.emojis = source
            .html_emojis
            .iter()
            .filter(|emoji| {
                out.text
                    .get(emoji.start..)
                    .is_some_and(|text| text.starts_with(&emoji.token()))
            })
            .cloned()
            .collect();
        out.remote = !out.emojis.is_empty();
    }
    out
}

async fn hydrate_notifications(
    conn: &mut AsyncPgConnection,
    rows: Vec<NoticeRow>,
    viewer: &str,
) -> Result<Vec<Notification>, ServerFnError> {
    let actor_ids: Vec<_> = rows.iter().map(|n| n.actor_id.clone()).collect();
    let mut actors: HashMap<_, _> = accounts::table
        .filter(accounts::id.eq_any(actor_ids))
        .select(UserRow::as_select())
        .load::<UserRow>(conn)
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

    let ids: Vec<_> = rows.iter().filter_map(|n| n.note_id.clone()).collect();
    let subjects: Vec<NoteRow> = visible_notes(Some(viewer))
        .filter(notes::id.eq_any(ids))
        .select(NoteRow::as_select())
        .load::<NoteRow>(conn)
        .await
        .map_err(db::internal)?;
    let subject_authors: Vec<_> = subjects.iter().map(|s| s.author_id.clone()).collect();
    let local_authors: HashSet<String> = accounts::table
        .filter(accounts::id.eq_any(subject_authors))
        .filter(accounts::host.is_null())
        .select(accounts::id)
        .load::<String>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();
    let documents: HashMap<_, nyatilake_mfm::Document> = subjects
        .iter()
        .filter(|subject| {
            subject.is_mfm
                && subject.cw.is_none()
                && notification_excerpt(None, &subject.text).contains(':')
        })
        .map(|subject| (subject.id.clone(), nyatilake_mfm::parse(&subject.text)))
        .collect();

    let reaction_emojis: Vec<&str> = rows
        .iter()
        .filter(|row| row.kind == "reaction")
        .map(|row| row.detail.as_str())
        .collect();
    let mut local_names: Vec<&str> = reaction_emojis
        .iter()
        .copied()
        .filter_map(local_emoji_name)
        .collect();
    for subject in &subjects {
        let parsed = local_authors
            .contains(&subject.author_id)
            .then(|| documents.get(&subject.id))
            .flatten();
        if let Some(parsed) = parsed {
            local_names.extend(
                nyatilake_mfm::custom_emoji_names(parsed)
                    .into_iter()
                    .filter(|name| is_emoji_name(name)),
            );
        }
    }
    local_names.sort_unstable();
    local_names.dedup();
    let local_icons: HashSet<String> = emojis::matching_names(conn, &local_names)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();
    let remote_icons = remote_reaction_icons(conn, reaction_emojis.iter().copied()).await?;
    let remote_body_ids: Vec<&str> = subjects
        .iter()
        .filter(|subject| subject.cw.is_none() && !local_authors.contains(&subject.author_id))
        .map(|subject| subject.id.as_str())
        .collect();
    let remote_bodies = super::emojis::body::by_note(conn, &remote_body_ids)
        .await
        .map_err(db::internal)?;
    let excerpts: HashMap<_, NoticeExcerpt> = subjects
        .iter()
        .map(|subject| {
            let excerpt = notice_excerpt(
                &notification_excerpt(subject.cw.as_deref(), &subject.text),
                subject.cw.is_some(),
                local_authors.contains(&subject.author_id),
                documents.get(&subject.id),
                &local_icons,
                remote_bodies.get(&subject.id),
            );
            (subject.id.clone(), excerpt)
        })
        .collect();

    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let actor = actors.get(&row.actor_id)?;
            let subject = match &row.note_id {
                Some(id) => Some(excerpts.get(id)?),
                None => None,
            };
            let is_reaction = row.kind == "reaction";
            // Reactions keep the emoji token in `text`, as before; the
            // column links them with a fixed label so the chip never echoes
            // the token twice.
            let (text, text_emojis, remote) = if is_reaction {
                (row.detail, Vec::new(), false)
            } else {
                match subject {
                    Some(e) => (e.text.clone(), e.emojis.clone(), e.remote),
                    None => (String::new(), Vec::new(), false),
                }
            };
            Some(Notification {
                reaction_icon_url: is_reaction
                    .then(|| reaction_icon_route(&text, &local_icons, &remote_icons))
                    .flatten(),
                id: row.id,
                kind: row.kind,
                actor: actor.clone(),
                note_id: row.note_id,
                remote_text_emojis: remote,
                text_emojis,
                text,
                created_at: row.created_at.to_rfc3339(),
                read: row.read_at.is_some(),
            })
        })
        .collect())
}

pub async fn notifications(before: Option<String>) -> Result<NotificationPage, ServerFnError> {
    let user = auth::require_user().await?;
    let mut query = visible_notifications(&user.id);
    if let Some(before) = before {
        if before.len() > 64 {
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
    let items = hydrate_notifications(&mut conn, rows, &user.id).await?;
    Ok(NotificationPage { items, next_cursor })
}

pub async fn read_notifications() -> Result<(), ServerFnError> {
    read_notifications_as(auth::mutation_user().await?).await
}

pub async fn read_notifications_as(user: UserRow) -> Result<(), ServerFnError> {
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), TransactionError, _>(async |conn| {
            ensure_outbox_budget(conn).await?;
            let changed = diesel::update(
                notices::table
                    .filter(notices::account_id.eq(&user.id))
                    .filter(notices::read_at.is_null()),
            )
            .set(notices::read_at.eq(Utc::now()))
            .execute(conn)
            .await
            .map_err(db::internal)?;
            if changed > 0 {
                emit_event(
                    conn,
                    "notifications.read",
                    &user.id,
                    1,
                    json!({"account_id":user.id}),
                )
                .await?;
            }
            Ok(())
        })
        .await
        .map_err(|e| e.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notification_excerpt_does_not_expose_warned_body() {
        assert_eq!(
            notification_excerpt(Some("스포일러"), "숨겨진 본문"),
            "스포일러"
        );
        assert_eq!(notification_excerpt(Some(""), "숨겨진 본문"), "");
        assert_eq!(notification_excerpt(None, "공개 본문"), "공개 본문");
        assert_eq!(notification_excerpt(None, ""), "");
        assert_eq!(
            notification_excerpt(Some(&"가".repeat(141)), "숨겨진 본문"),
            "가".repeat(140)
        );
    }

    #[test]
    fn reaction_icons_are_same_origin_routes_only_when_serveable() {
        let local: HashSet<String> = ["tada".to_owned()].into();
        let remote: HashMap<String, String> =
            [(":nyan@remote.example:".to_owned(), "icon-1".to_owned())].into();
        assert_eq!(
            reaction_icon_route(":tada:", &local, &remote).as_deref(),
            Some("/emoji-icons/tada")
        );
        assert_eq!(reaction_icon_route(":ghost:", &local, &remote), None);
        assert_eq!(
            reaction_icon_route(":nyan@remote.example:", &local, &remote).as_deref(),
            Some("/remote-emoji-icons/icon-1")
        );
        assert_eq!(
            reaction_icon_route(":gone@remote.example:", &local, &remote),
            None
        );
        assert_eq!(reaction_icon_route("❤️", &local, &remote), None);
    }

    fn remote_body(
        names: &[&str],
        occurrences: Vec<EmojiOccurrence>,
    ) -> super::super::emojis::body::Resolved {
        super::super::emojis::body::Resolved {
            names: names.iter().map(|name| (*name).to_owned()).collect(),
            html_emojis: occurrences,
            body: None,
        }
    }

    #[test]
    fn notification_excerpts_render_only_registered_or_tagged_emoji() {
        let local: HashSet<String> = ["cat".to_owned()].into();

        // Local MFM: a registered name becomes an image at its offset.
        let document = nyatilake_mfm::parse("고양이 :cat: 안녕 :ghost:");
        let out = notice_excerpt(
            "고양이 :cat: 안녕 :ghost:",
            false,
            true,
            Some(&document),
            &local,
            None,
        );
        assert_eq!(out.text, "고양이 :cat: 안녕 :ghost:");
        assert_eq!(
            out.emojis,
            vec![EmojiOccurrence {
                start: "고양이 ".len(),
                name: "cat".into(),
                image_alt: false
            }]
        );
        assert!(!out.remote);

        // A CW-hidden note never surfaces the body's emoji.
        let out = notice_excerpt("스포일러", true, true, Some(&document), &local, None);
        assert_eq!(out.text, "스포일러");
        assert!(out.emojis.is_empty());

        // Remote MFM: the note's own tag names resolve positions
        // (`html_emojis` is empty for MFM sources).
        let document = nyatilake_mfm::parse("hi :nyan: ok :ghost:");
        let out = notice_excerpt(
            "hi :nyan: ok :ghost:",
            false,
            false,
            Some(&document),
            &local,
            Some(&remote_body(&["nyan"], Vec::new())),
        );
        assert_eq!(
            out.emojis,
            vec![EmojiOccurrence {
                start: 3,
                name: "nyan".into(),
                image_alt: false
            }]
        );
        assert!(out.remote);

        // Remote HTML: only tagged positions the excerpt fully contains.
        let out = notice_excerpt(
            "hi :nyan: ok",
            false,
            false,
            None,
            &local,
            Some(&remote_body(
                &["nyan"],
                vec![
                    EmojiOccurrence {
                        start: 3,
                        name: "nyan".into(),
                        image_alt: false,
                    },
                    EmojiOccurrence {
                        start: 500,
                        name: "gone".into(),
                        image_alt: false,
                    },
                ],
            )),
        );
        assert_eq!(out.emojis.len(), 1);
        assert_eq!(out.emojis[0].name, "nyan");
        assert!(out.remote);
        let out = notice_excerpt(
            "hi :nyan: ok",
            false,
            false,
            None,
            &local,
            Some(&remote_body(&[], Vec::new())),
        );
        assert!(out.emojis.is_empty());
        assert!(!out.remote);
    }

    #[test]
    fn quote_excerpt_tracks_emoji_at_utf8_offsets_without_replacing_code() {
        let parsed = nyatilake_mfm::parse("고양이 `:cat:` **:cat:** :unknown:");
        let (text, emojis) = emoji_excerpt(&parsed, &HashSet::from(["cat".into()]), 280).unwrap();
        assert_eq!(text, "고양이 :cat: :cat: :unknown:");
        assert_eq!(
            emojis,
            vec![EmojiOccurrence {
                start: "고양이 :cat: ".len(),
                name: "cat".into(),
                image_alt: false,
            }]
        );
        let parsed = nyatilake_mfm::parse(&format!("{} :cat:", "가".repeat(276)));
        assert_eq!(
            emoji_excerpt(&parsed, &HashSet::from(["cat".into()]), 280),
            None
        );
    }

    #[test]
    fn note_contract_requires_content_and_unique_bounded_attachments() {
        let mut note = CreateNote {
            recipient_handles: Vec::new(),
            request_id: "test".into(),
            ..Default::default()
        };
        assert!(validate_note(&note).is_err());
        note.text = "안녕 $[tada 고양이]".into();
        assert!(validate_note(&note).is_ok());
        note.attachment_ids = vec!["first".into(), "second".into()];
        note.sensitive_attachment_ids = vec!["first".into()];
        assert!(validate_note(&note).is_ok());
        note.sensitive_attachment_ids.push("first".into());
        assert!(validate_note(&note).is_err());
        note.sensitive_attachment_ids = vec!["other".into()];
        assert!(validate_note(&note).is_err());
        note.sensitive_attachment_ids.clear();
        note.attachment_ids = vec!["same".into(), "same".into()];
        assert!(validate_note(&note).is_err());
    }
}
