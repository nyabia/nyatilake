use super::hydration::hydrate;
use crate::models::{
    emoji::{local_emoji_name, REACTION_CHOICES},
    note::Note,
};
use crate::server::{
    accounts::UserRow,
    auth,
    db::{self, TransactionError},
    emojis,
    federation::outgoing,
    note_access::{can_view_note_with, visible_row},
    note_row::NoteRow,
    notifications::write::notify,
    outbox::{emit_event, ensure_outbox_budget},
    schema::{accounts, notes, reactions, remote_reaction_emojis},
};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;
use std::collections::{HashMap, HashSet};

/// Batched `reaction_key -> icon_id` for the remote `:name@host:` tokens in
/// `emojis`, shared by note reaction chips and notification projection.
pub(in crate::server) async fn remote_reaction_icons<'a>(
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
                    Some(name) => emojis::registered(conn, name).await?,
                    None => {
                        REACTION_CHOICES.contains(&value.as_str())
                            || nyatilake_mfm::is_display_emoji(value)
                    }
                };
                if !allowed {
                    return Err(auth::error(400, "지원하지 않는 리액션입니다.").into());
                }
            }
            ensure_outbox_budget(conn).await?;
            outgoing::enqueue_reaction(conn, &id, &actor_id, emoji.as_deref()).await?;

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
            let author_local = accounts::table
                .find(&note.author_id)
                .select(accounts::host.is_null())
                .first::<bool>(conn)
                .await
                .map_err(db::internal)?;
            emit_event(
                conn,
                "reaction.changed",
                &id,
                note.version + 1,
                json!({
                    "note_id": id, "author_id": note.author_id, "actor_id": actor_id,
                    "audience_id": note.audience_id, "visibility": note.visibility,
                    "reply_to": note.reply_to, "author_local": author_local,
                    "reaction_active": emoji.is_some(),
                }),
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

/// Same-origin icon route for a reaction emoji, shared by note reaction
/// chips and notification projection: a remote `:name@host:` token resolves
/// through the ingested icon table, a local `:shortcode:` only when the name
/// is a registered emoji. Anything else, a unicode emoji or an emoji whose
/// icon this instance cannot serve, renders as its own text.
pub(in crate::server) fn reaction_icon_route(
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
