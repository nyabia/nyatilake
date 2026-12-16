use super::{live, same_origin, FederatedActor};
use crate::server::{
    emojis,
    federation::{
        identity, inbox, origin,
        reference::{Missing, ReferenceKind},
    },
    note_access, notifications,
    schema::{federation_reactions, notes, reactions, remote_reaction_emojis as remote},
};
use anyhow::{anyhow, ensure, Context};
use diesel::{
    dsl::{exists, not},
    prelude::*,
    sql_types::{Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::{json, Value};
use url::Url;
use uuid::Uuid;

pub(super) async fn undo(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    undone: &str,
    target: Option<&str>,
) -> anyhow::Result<bool> {
    let imported_note = match target {
        Some(uri) => identity::resolve_note(conn, uri).await?,
        None => None,
    };
    let Some(note) = revoke(conn, &actor.account_id, undone, imported_note.as_deref()).await?
    else {
        return Ok(false);
    };
    diesel::delete(reactions::table.find((&note, &actor.account_id)))
        .execute(conn)
        .await?;
    live(
        conn,
        "reaction.changed",
        &note,
        json!({"note_id":note,"actor_id":actor.account_id}),
    )
    .await?;
    Ok(true)
}

async fn revoke(
    conn: &mut AsyncPgConnection,
    actor_id: &str,
    undone: &str,
    note: Option<&str>,
) -> QueryResult<Option<String>> {
    use federation_reactions as r;

    let known = diesel::alias!(r as known_reaction);
    let known_activity = known.filter(known.field(r::activity_uri).eq(undone));
    let note = note.into_sql::<Nullable<Text>>();
    let same_note = r::note_id.nullable().eq(note);
    let exact = r::activity_uri.eq(undone).and(note.is_null().or(same_note));
    let legacy = r::activity_uri
        .is_null()
        .and(same_note)
        .and(not(exists(known_activity)));
    diesel::delete(
        r::table
            .filter(r::actor_id.eq(actor_id))
            .filter(exact.or(legacy)),
    )
    .returning(r::note_id)
    .get_result(conn)
    .await
    .optional()
}

pub(super) async fn like(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    activity_id: &str,
    object: &str,
    discover: bool,
) -> anyhow::Result<()> {
    let (emoji, icon) = incoming_reaction(activity, &actor.uri, &origin())?;
    let id = match identity::resolve_note(conn, object).await? {
        Some(id) => id,
        None => match Missing::remote(object, ReferenceKind::ReactionTarget).filter(|_| discover) {
            Some(missing) => return Err(missing.into()),
            None => anyhow::bail!("unknown reaction object"),
        },
    };
    let visible = diesel::select(exists(
        note_access::visible_notes(Some(&actor.account_id))
            .filter(notes::id.eq(id.clone()))
            .filter(notes::visibility.ne("specified"))
            .filter(not(notes::pure_renote))
            .select(notes::id),
    ))
    .get_result::<bool>(conn)
    .await?;
    ensure!(visible, "note is not visible to actor");

    if let Some(name) = crate::models::emoji::local_emoji_name(&emoji) {
        ensure!(emojis::registered(conn, name).await?, "unknown local Emoji");
    }
    if let Some(url) = icon {
        diesel::insert_into(remote::table)
            .values((
                remote::reaction_key.eq(&emoji),
                remote::icon_id.eq(Uuid::new_v4().to_string()),
                remote::icon_url.eq(url.as_str()),
            ))
            .on_conflict(remote::reaction_key)
            .do_update()
            .set(remote::icon_url.eq(url.as_str()))
            .execute(conn)
            .await?;
    }
    diesel::insert_into(reactions::table)
        .values((
            reactions::note_id.eq(&id),
            reactions::account_id.eq(&actor.account_id),
            reactions::emoji.eq(&emoji),
        ))
        .on_conflict((reactions::note_id, reactions::account_id))
        .do_update()
        .set(reactions::emoji.eq(&emoji))
        .execute(conn)
        .await?;
    diesel::insert_into(federation_reactions::table)
        .values((
            federation_reactions::note_id.eq(&id),
            federation_reactions::actor_id.eq(&actor.account_id),
            federation_reactions::activity_uri.eq(activity_id),
        ))
        .on_conflict((
            federation_reactions::note_id,
            federation_reactions::actor_id,
        ))
        .do_update()
        .set(federation_reactions::activity_uri.eq(activity_id))
        .execute(conn)
        .await?;

    let author = notes::table
        .find(&id)
        .select(notes::author_id)
        .first::<String>(conn)
        .await?;
    notifications::write::notify(
        conn,
        &author,
        &actor.account_id,
        "reaction",
        Some(&id),
        &emoji,
    )
    .await
    .map_err(|_| anyhow!(inbox::Retryable))?;
    live(
        conn,
        "reaction.changed",
        &id,
        json!({"note_id":id,"actor_id":actor.account_id,"reaction_active":true}),
    )
    .await
}

pub(super) fn incoming_reaction(
    activity: &Value,
    actor: &Url,
    local_origin: &str,
) -> anyhow::Result<(String, Option<Url>)> {
    let value = ["_misskey_reaction", "content", "name"]
        .into_iter()
        .find_map(|key| activity.get(key).and_then(Value::as_str));
    let Some(value) = value else {
        return Ok(("❤️".into(), None));
    };
    ensure!(!value.is_empty() && value.len() <= 512, "invalid reaction");

    let shortcode = value
        .strip_prefix(':')
        .and_then(|inner| inner.strip_suffix(':'));
    let custom = shortcode.and_then(|inner| {
        let (name, host) = inner
            .split_once('@')
            .map_or((inner, None), |(name, host)| (name, Some(host)));
        crate::models::emoji::is_emoji_name(name).then_some((name, host))
    });
    if let Some((name, scope)) = custom {
        let scope = scope
            .map(|scope| {
                let uri = Url::parse(&format!("https://{scope}"))?;
                let authority = &uri[url::Position::BeforeHost..url::Position::AfterPort];
                ensure!(
                    authority.eq_ignore_ascii_case(scope),
                    "invalid reaction Emoji authority"
                );
                Ok::<_, anyhow::Error>(authority.to_owned())
            })
            .transpose()?;
        let emoji = match activity.get("tag") {
            None | Some(Value::Null) => {
                let authority = scope
                    .as_deref()
                    .unwrap_or(&actor[url::Position::BeforeHost..url::Position::AfterPort]);
                return Ok((format!(":{name}@{authority}:"), None));
            }
            Some(Value::Array(tags)) if tags.len() == 1 => &tags[0],
            Some(tag @ Value::Object(_)) => tag,
            _ => anyhow::bail!("missing Emoji tag"),
        };
        let label = emoji["name"].as_str().context("missing Emoji name")?;
        ensure!(
            emoji["type"] == "Emoji"
                && (label == name
                    || label == value
                    || crate::models::emoji::local_emoji_name(label) == Some(name)),
            "reaction tag mismatch"
        );
        ensure!(emoji["icon"]["type"] == "Image", "invalid Emoji icon");

        let icon: Url = emoji["icon"]["url"]
            .as_str()
            .context("missing icon")?
            .parse()?;
        ensure!(
            matches!(icon.scheme(), "http" | "https") && icon.host().is_some(),
            "invalid icon URL"
        );
        let identity: Option<Url> = emoji
            .get("id")
            .map(|id| {
                id.as_str()
                    .context("invalid Emoji identity")?
                    .parse()
                    .context("invalid Emoji identity")
            })
            .transpose()?;
        if let Some(id) = &identity {
            ensure!(
                id.host().is_some()
                    && matches!(id.scheme(), "https" | "http")
                    && id.username().is_empty()
                    && id.password().is_none(),
                "invalid Emoji authority"
            );
            if id.as_str() == format!("{local_origin}/emojis/{name}") {
                let authority = &id[url::Position::BeforeHost..url::Position::AfterPort];
                ensure!(
                    scope
                        .as_deref()
                        .is_none_or(|scope| scope.eq_ignore_ascii_case(authority)),
                    "reaction Emoji authority mismatch"
                );
                return Ok((format!(":{name}:"), None));
            }
        }

        let issuer = identity.as_ref().unwrap_or(actor);
        let authority = &issuer[url::Position::BeforeHost..url::Position::AfterPort];
        ensure!(
            scope
                .as_deref()
                .is_none_or(|scope| scope.eq_ignore_ascii_case(authority)),
            "reaction Emoji authority mismatch"
        );
        let trusted_icon = same_origin(issuer, actor).then_some(icon);
        return Ok((format!(":{name}@{authority}:"), trusted_icon));
    }
    let parsed = nyatilake_mfm::parse(value);
    ensure!(
        matches!(parsed.nodes.as_slice(), [nyatilake_mfm::Node::UnicodeEmoji(emoji)] if emoji == value),
        "expected a single emoji"
    );
    Ok((value.to_owned(), None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{db, schema::accounts};
    use diesel_async::AsyncConnection;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn undo_prefers_owned_activity_uri_to_legacy_null_reaction() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values(["undo_actor", "undo_peer"].map(|id| {
                (
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq(id),
                    accounts::password_hash.eq("!"),
                )
            }))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(notes::table)
            .values(["undo_old", "undo_exact"].map(|id| {
                (
                    notes::id.eq(id),
                    notes::author_id.eq("undo_peer"),
                    notes::audience_id.eq("undo_peer"),
                    notes::text.eq(""),
                    notes::request_id.eq(id),
                    notes::visibility.eq("public"),
                )
            }))
            .execute(&mut conn)
            .await
            .unwrap();
        use federation_reactions as r;
        let uri = "https://peer.test/events/current";
        diesel::insert_into(r::table)
            .values([
                (
                    r::note_id.eq("undo_old"),
                    r::actor_id.eq("undo_actor"),
                    r::activity_uri.eq(None::<&str>),
                ),
                (
                    r::note_id.eq("undo_exact"),
                    r::actor_id.eq("undo_actor"),
                    r::activity_uri.eq(Some(uri)),
                ),
            ])
            .execute(&mut conn)
            .await
            .unwrap();
        for (actor, activity, embedded_note, expected) in [
            ("undo_actor", uri, Some("undo_old"), None),
            ("undo_peer", uri, None, None),
            ("undo_actor", uri, None, Some("undo_exact")),
            ("undo_actor", "https://peer.test/events/old", None, None),
            (
                "undo_actor",
                "https://peer.test/events/old",
                Some("undo_old"),
                Some("undo_old"),
            ),
        ] {
            assert_eq!(
                revoke(&mut conn, actor, activity, embedded_note)
                    .await
                    .unwrap()
                    .as_deref(),
                expected
            );
        }
    }
}
