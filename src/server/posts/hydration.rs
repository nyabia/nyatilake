mod batches;
mod parents;
mod previews;

use super::reactions::{reaction_icon_route, remote_reaction_icons};
use crate::models::{
    emoji::{is_emoji_name, local_emoji_name},
    mentions::{reply_html_handles, reply_mfm_handles, MentionTargets},
    note::{Note, Reaction},
    note_html::text::LEGACY_STRIKE,
    note_id::note_path_id,
};
use crate::server::{
    accounts::AccountRow,
    auth, db, emojis, federation,
    feeds::global,
    note_access::{parse_visibility, visible_notes, visible_to},
    note_history,
    note_row::NoteRow,
    profiles::MentionBatch,
    schema::{
        accounts, blocks, follows, misskey_note_recipients as recipients, note_mentions,
        note_revisions, notes, reactions,
    },
};
use diesel::{
    dsl::count_star,
    prelude::*,
    sql_types::{Integer, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::{HashMap, HashSet};

diesel::define_sql_function! { #[sql_name = "left"] fn text_prefix(value: Text, length: Integer) -> Text; }
diesel::define_sql_function! { fn concat_ws(separator: Text, username: Text, host: Nullable<Text>) -> Text; }

async fn blocked_renotes(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
) -> diesel::QueryResult<HashSet<String>> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let original = diesel::alias!(crate::server::schema::notes as original);
    let author = original.field(notes::author_id);
    notes::table
        .inner_join(original.on(original.field(notes::id).nullable().eq(notes::renote_of)))
        .inner_join(
            blocks::table.on(blocks::blocker_id
                .eq(author)
                .and(blocks::blocked_id.eq(notes::author_id))
                .or(blocks::blocker_id
                    .eq(notes::author_id)
                    .and(blocks::blocked_id.eq(author)))),
        )
        .filter(notes::id.eq_any(ids))
        .select(notes::id)
        .distinct()
        .load(conn)
        .await
        .map(|rows: Vec<String>| rows.into_iter().collect())
}

pub(super) async fn recipient_handles(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
) -> diesel::QueryResult<HashMap<String, Vec<String>>> {
    let mut result = HashMap::<String, Vec<String>>::new();
    if !ids.is_empty() {
        let handle = concat_ws("@", accounts::username, accounts::host);
        let rows = recipients::table
            .inner_join(accounts::table.on(accounts::id.eq(recipients::account_id)))
            .filter(recipients::note_id.eq_any(ids))
            .order_by((recipients::note_id, handle))
            .select((recipients::note_id, handle))
            .load::<(String, String)>(conn)
            .await?;
        for (id, handle) in rows {
            result.entry(id).or_default().push(handle);
        }
    }
    Ok(result)
}

/// Never load another actor's receipt (including for embedded renotes).
async fn own_publish_receipts(
    conn: &mut AsyncPgConnection,
    rows: &[NoteRow],
    viewer: Option<&str>,
) -> diesel::QueryResult<HashMap<String, String>> {
    use crate::server::schema::note_redrafts;
    let Some(viewer) = viewer else {
        return Ok(HashMap::new());
    };
    let ids: Vec<_> = rows
        .iter()
        .filter(|row| row.author_id == viewer && !row.pure_renote)
        .map(|row| &row.id)
        .collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let receipts = notes::table
        .left_join(note_redrafts::table.on(note_redrafts::replacement_id.eq(notes::id.nullable())))
        .filter(notes::id.eq_any(ids))
        .filter(notes::author_id.eq(viewer))
        .filter(notes::local_author)
        .select((
            notes::id,
            notes::request_id,
            note_redrafts::request_id.nullable(),
        ))
        .load::<(String, String, Option<String>)>(conn)
        .await?;
    Ok(receipts
        .into_iter()
        .map(|(id, create, redraft)| (id, redraft.unwrap_or(create)))
        .collect())
}

type ContextNotes = fn(Option<&str>) -> notes::BoxedQuery<'static, diesel::pg::Pg>;

pub(in crate::server) async fn hydrate(
    conn: &mut AsyncPgConnection,
    rows: Vec<NoteRow>,
    viewer: Option<&str>,
) -> Result<Vec<Note>, ServerFnError> {
    hydrate_with_context(conn, rows, viewer, visible_notes, visible_notes).await
}

pub(in crate::server) async fn hydrate_global(
    conn: &mut AsyncPgConnection,
    rows: Vec<NoteRow>,
    viewer: Option<&str>,
) -> Result<Vec<Note>, ServerFnError> {
    hydrate_with_context(
        conn,
        rows,
        viewer,
        global::context_notes,
        global::quote_context_notes,
    )
    .await
}

async fn hydrate_with_context(
    conn: &mut AsyncPgConnection,
    mut rows: Vec<NoteRow>,
    viewer: Option<&str>,
    context_notes: ContextNotes,
    quote_context_notes: ContextNotes,
) -> Result<Vec<Note>, ServerFnError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let page_len = rows.len();
    let target_positions = batches::append_renote_targets(conn, &mut rows, viewer, context_notes)
        .await
        .map_err(db::internal)?;
    // Recover only on rows rendered as notes, not on the immediate excerpts we fetch below.
    federation::quotes::recover_cards(conn, &mut rows)
        .await
        .map_err(db::internal)?;
    let mut receipts = own_publish_receipts(conn, &rows, viewer)
        .await
        .map_err(db::internal)?;
    let ids: Vec<_> = rows.iter().map(|n| n.id.as_str()).collect();
    let parents = parents::load(conn, &rows, viewer, context_notes)
        .await
        .map_err(db::internal)?;
    let shares: Vec<_> = rows
        .iter()
        .filter(|r| r.renote_of.is_some())
        .map(|r| r.id.as_str())
        .collect();

    let blocked_shares = blocked_renotes(conn, &shares).await.map_err(db::internal)?;
    let previews = previews::load(
        conn,
        &rows,
        viewer,
        &blocked_shares,
        &target_positions,
        quote_context_notes,
    )
    .await
    .map_err(db::internal)?;

    let history_ids: Vec<_> = rows
        .iter()
        .map(|r| r.id.clone())
        .chain(
            previews
                .iter()
                .filter(|source| !source.cw)
                .map(|source| source.id.clone()),
        )
        .collect();
    let mut history = note_history::read(conn, &history_ids, viewer)
        .await
        .map_err(db::internal)?;
    let edited: HashSet<String> = note_revisions::table
        .filter(note_revisions::note_id.eq_any(&ids))
        .filter(note_revisions::revision.gt(0))
        .select(note_revisions::note_id)
        .distinct()
        .load::<String>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();

    let author_ids: Vec<_> = rows
        .iter()
        .map(|n| n.author_id.clone())
        .chain(previews.iter().map(|source| source.author_id.clone()))
        .chain(parents.iter().map(|source| source.author_id.clone()))
        .collect();
    let users = accounts::table
        .filter(accounts::id.eq_any(&author_ids))
        .select(AccountRow::as_select())
        .load::<AccountRow>(conn)
        .await
        .map_err(db::internal)?;
    let user_map: HashMap<_, _> = users.into_iter().map(|u| (u.id.clone(), u)).collect();

    let local_body_sources: HashSet<_> = rows
        .iter()
        .map(|row| (&row.id, &row.author_id))
        .chain(
            previews
                .iter()
                .map(|source| (&source.id, &source.author_id)),
        )
        .chain(parents.iter().map(|source| (&source.id, &source.author_id)))
        .filter(|(_, author_id)| {
            user_map
                .get(*author_id)
                .is_some_and(|author| author.host.is_none())
        })
        .map(|(id, _)| id.clone())
        .collect();
    let excerpt_documents: HashMap<_, _> = previews
        .iter()
        .filter_map(|source| {
            source
                .mfm_source
                .as_ref()
                .map(|text| (source.id.clone(), nyatilake_mfm::parse(text)))
        })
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

    let mut authors: HashMap<_, _> = user_map
        .values()
        .map(|author| {
            (
                author.id.as_str(),
                author.account(following.contains(&author.id)),
            )
        })
        .collect();
    federation::actor::apply_remote_avatars(conn, viewer, authors.values_mut()).await;
    emojis::name::apply(conn, authors.values_mut())
        .await
        .map_err(db::internal)?;

    let mut attachment_map = batches::local_attachments(conn, &ids).await?;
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

    let site_profiles = federation::site_profile::labels(conn, &site_hosts)
        .await
        .map_err(db::internal)?;
    let mut source_urls = federation::source_urls(conn, &remote_ids)
        .await
        .map_err(db::internal)?;
    federation::attachments::append(conn, remote_ids, &mut attachment_map).await?;
    let imported_ids = rows
        .iter()
        .filter(|row| row.misskey_id.is_some())
        .map(|row| row.id.as_str())
        .collect();
    crate::server::media::append_imported(conn, imported_ids, &mut attachment_map).await?;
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
        .map(|r| r.id.as_str())
        .collect::<Vec<_>>();

    let mut recipients = recipient_handles(conn, &direct_ids)
        .await
        .map_err(db::internal)?;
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
        .chain(
            parents
                .iter()
                .filter(|source| local_body_sources.contains(&source.id))
                .flat_map(parents::Source::mfm_emoji_names),
        )
        .collect();
    local_names.sort_unstable();
    local_names.dedup();
    let local_icons: HashSet<String> = emojis::matching_names(conn, &local_names)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();

    let mut remote_body_sources: Vec<_> = rows
        .iter()
        .filter(|row| {
            !row.is_mfm
                || row.text.contains('@')
                || body_emoji_names.contains_key(&row.id)
                || row.cw.as_ref().is_some_and(|cw| cw.contains(LEGACY_STRIKE))
        })
        .map(|row| row.id.as_str())
        .chain(
            previews
                .iter()
                .filter(|source| source.needs_remote_body())
                .map(|source| source.id.as_str()),
        )
        .chain(
            parents
                .iter()
                .filter(|source| source.needs_remote_body())
                .map(|source| source.id.as_str()),
        )
        .filter(|id| !local_body_sources.contains(*id))
        .collect();
    remote_body_sources.sort_unstable();
    remote_body_sources.dedup();
    let mut remote_body_icons = emojis::body::by_note(conn, &remote_body_sources)
        .await
        .map_err(db::internal)?;

    let local_domain = url::Url::parse(&crate::server::config().public_url)
        .map(|url| url[url::Position::BeforeHost..url::Position::AfterPort].to_ascii_lowercase())
        .unwrap_or_default();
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
    let visible_parents: HashMap<_, _> = parents
        .into_iter()
        .filter_map(|source| {
            let author = authors.get(source.author_id.as_str())?;
            let names = body_icons(&source.id);
            let remote = remote_body_icons.get(&source.id);
            let parent = source.project(author, names, remote);
            Some((parent.id.clone(), parent))
        })
        .collect();
    let renotes: HashMap<_, _> = previews
        .into_iter()
        .filter_map(|source| {
            let id = source.id.clone();
            let author = authors.get(source.author_id.as_str())?;
            let preview = source.project(
                author,
                excerpt_documents.get(&id),
                body_icons(&id),
                remote_body_icons.get(&id),
                &local_domain,
                history.get(&id),
            );
            Some((id, preview))
        })
        .collect();

    let note_targets: HashMap<_, _> = rows
        .iter()
        .filter_map(|row| {
            let remote = remote_body_icons.get(&row.id);
            let targets = if let Some(body) = remote.and_then(|r| r.body.as_ref()) {
                MentionTargets::html(body, None)
            } else if row.is_mfm {
                let author_host = user_map
                    .get(&row.author_id)
                    .and_then(|author| author.host.as_deref());
                let aliases = remote.map(|r| &r.mfm_mention_aliases);
                MentionTargets::mfm(&row.text, author_host, &local_domain, aliases)
            } else {
                return None;
            };
            (!targets.is_empty()).then(|| (row.id.clone(), targets))
        })
        .collect();
    let quote_targets: Vec<_> = renotes
        .iter()
        .filter_map(|(id, quote)| {
            let aliases = remote_body_icons.get(id).map(|r| &r.mfm_mention_aliases);
            let targets = MentionTargets::html(quote.mention_body()?, aliases);
            (!targets.is_empty()).then_some((id.as_str(), targets))
        })
        .collect();
    let mentions = MentionBatch::load(
        conn,
        viewer,
        note_targets
            .values()
            .chain(quote_targets.iter().map(|(_, targets)| targets)),
    )
    .await
    .map_err(db::internal)?;
    let quote_mention_media: HashMap<_, _> = quote_targets
        .into_iter()
        .map(|(id, targets)| (id, mentions.for_targets(targets)))
        .collect();
    let mut note_mention_media: HashMap<_, _> = note_targets
        .into_iter()
        .map(|(id, targets)| (id, mentions.for_targets(targets)))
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
    let mut marks = batches::viewer_marks(conn, &ids, viewer)
        .await
        .map_err(db::internal)?;
    let profile_pins = match viewer.filter(|viewer| rows.iter().any(|row| row.author_id == *viewer))
    {
        Some(viewer) => super::super::profile_pins::ordered_ids(conn, viewer)
            .await
            .map_err(db::internal)?,
        None => Vec::new(),
    };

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
        .map(|mut row| {
            let author = authors
                .get(row.author_id.as_str())
                .ok_or_else(|| auth::error(500, "작성자를 찾을 수 없습니다."))?;

            let mut reactions = reaction_map.remove(&row.id).unwrap_or_default();
            reactions.sort_by(|a, b| b.count.cmp(&a.count).then(a.emoji.cmp(&b.emoji)));
            let content = history.remove(&row.id).unwrap_or_default();
            let remote_body = remote_body_icons.remove(&row.id);
            let body_icons = if local_body_sources.contains(row.id.as_str()) {
                &local_icons
            } else {
                remote_body
                    .as_ref()
                    .map(|body| &body.names)
                    .unwrap_or(&no_icons)
            };
            let body_emojis = body_emoji_names
                .remove(&row.id)
                .unwrap_or_default()
                .into_iter()
                .filter(|name| body_icons.contains(name))
                .collect();
            let (html, html_emojis, mfm_mention_urls, aliases) = remote_body
                .map(|body| {
                    if let Some(text) = body.restored_text {
                        row.text = text;
                    }
                    if let Some(warning) = body.restored_warning {
                        row.cw = Some(warning);
                    }
                    (
                        body.body,
                        body.html_emojis,
                        body.mfm_mention_urls,
                        body.mfm_mention_aliases,
                    )
                })
                .unwrap_or_default();
            let body_mention_handles = if let Some(body) = &html {
                reply_html_handles(body)
            } else if row.is_mfm {
                reply_mfm_handles(&row.text, author.host.as_deref(), &local_domain, &aliases)
            } else {
                Vec::new()
            };
            Ok(Note {
                link_card: None,
                recipient_handles: recipients.remove(&row.id).unwrap_or_default(),
                allow_quotes: row.allow_quotes,
                title: content.title,
                poll: content.poll,
                my_renote_id: marks.renotes.remove(&row.id),
                pure_renote: row.pure_renote,
                renote: row
                    .renote_of
                    .as_ref()
                    .filter(|_| !blocked_shares.contains(&row.id))
                    .filter(|id| !row.pure_renote || target_positions.contains_key(*id))
                    .and_then(|id| {
                        renotes
                            .get(id)?
                            .for_share(row.pure_renote, quote_mention_media.get(id.as_str()))
                    }),
                renote_target: None,
                has_renote: row.renote_of.is_some(),
                public_id: row.misskey_id.unwrap_or_else(|| note_path_id(&row.id)),
                source_url: source_urls.remove(&row.id),
                source_site: site_profiles
                    .get(author.host.as_deref().unwrap_or(""))
                    .cloned(),
                id: row.id.clone(),
                author: author.clone(),

                text: row.text,
                html,
                is_mfm: row.is_mfm,
                body_emojis,
                html_emojis,
                mfm_mention_urls,
                mention_media: note_mention_media.remove(&row.id).unwrap_or_default(),
                cw: row.cw,
                visibility: parse_visibility(&row.visibility),
                created_at: row.created_at.to_rfc3339(),
                edited: edited.contains(&row.id),
                reply_to_handle: row
                    .reply_to
                    .as_ref()
                    .and_then(|id| visible_parents.get(id))
                    .map(|parent| parent.handle.clone()),
                reply_parent: row
                    .reply_to
                    .as_ref()
                    .and_then(|id| visible_parents.get(id))
                    .cloned(),
                reply_to: row.reply_to.filter(|id| visible_parents.contains_key(id)),
                attachments: attachment_map.remove(&row.id).unwrap_or_default(),
                reactions,
                reply_count: reply_map.get(&row.id).copied().unwrap_or(0),
                bookmarked: marks.bookmarks.contains(&row.id),
                profile_pinned: profile_pins.contains(&row.id),
                is_mine: viewer == Some(row.author_id.as_str()),
                own_publish_receipt: receipts.remove(&row.id),
                mentions: mention_map.remove(&row.id).unwrap_or_default(),
                body_mention_handles,
            })
        })
        .collect::<Result<Vec<_>, ServerFnError>>()?;

    crate::server::link_cards::project(conn, &mut hydrated, viewer).await?;

    for (index, target) in renote_targets.into_iter().enumerate() {
        if let Some(target) = target {
            hydrated[index].renote_target = Some(Box::new(hydrated[target].clone()));
        }
    }

    hydrated.truncate(page_len);
    Ok(hydrated)
}
