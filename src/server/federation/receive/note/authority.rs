use super::FederatedActor;
use crate::models::mentions::{MAX_DIRECT_RECIPIENTS, MAX_NOTE_MENTIONS};
use crate::server::{
    direct,
    federation::{
        identity, inbox, origin, policy,
        receive::{addressed, audience},
    },
    note_access,
    schema::{accounts, blocks, federation_local_keys, follows, notes},
};
use anyhow::{anyhow, ensure};
use diesel::{prelude::*, sql_types::Text};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::Value;

pub(super) struct Audience {
    pub(super) visibility: &'static str,
    pub(super) followed: bool,
    pub(super) direct: Vec<String>,
    pub(super) mentions: Vec<String>,
}

pub(in crate::server::federation::receive) async fn locally_followed(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
) -> anyhow::Result<bool> {
    let present = diesel::select(diesel::dsl::exists(
        follows::table
            .inner_join(accounts::table.on(accounts::id.eq(follows::follower_id)))
            .filter(follows::followee_id.eq(&actor.account_id))
            .filter(accounts::host.is_null())
            .filter(accounts::is_suspended.eq(false))
            .filter(diesel::dsl::not(diesel::dsl::exists(
                blocks::table.filter(
                    blocks::blocker_id
                        .eq(accounts::id)
                        .and(blocks::blocked_id.eq(&actor.account_id))
                        .or(blocks::blocker_id
                            .eq(&actor.account_id)
                            .and(blocks::blocked_id.eq(accounts::id))),
                ),
            ))),
    ))
    .get_result::<bool>(conn)
    .await?;
    Ok(present)
}

pub(super) async fn collect(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    object: &Value,
    reference: bool,
) -> anyhow::Result<Audience> {
    let object_visibility = audience(object, actor.followers.as_ref())?;
    let activity_visibility = audience(activity, actor.followers.as_ref())?;
    let visibility = if object_visibility == "specified" || activity_visibility == "specified" {
        "specified"
    } else if object_visibility == "followers" || activity_visibility == "followers" {
        "followers"
    } else if object_visibility == "home"
        || activity_visibility == "home"
        || policy::silenced(conn, &actor.uri).await?
    {
        "home"
    } else {
        "public"
    };

    ensure!(
        !reference || matches!(visibility, "public" | "home"),
        "reference visibility restricted"
    );
    let followed = !reference && locally_followed(conn, actor).await?;
    let object_addresses = [addressed(object, "to")?, addressed(object, "cc")?].concat();
    let activity_addresses = [addressed(activity, "to")?, addressed(activity, "cc")?].concat();
    let direct = if visibility == "specified" {
        let shared = object_addresses
            .iter()
            .filter(|a| activity_addresses.contains(a))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(
            shared.len() <= MAX_DIRECT_RECIPIENTS,
            "too many specified recipients"
        );
        let accounts = direct::addressed_accounts(
            conn,
            &shared.into_iter().collect::<Vec<_>>(),
            &actor.account_id,
        )
        .await?;
        ensure!(
            accounts.iter().any(|a| a.local),
            "no addressed local account"
        );
        accounts.into_iter().map(|a| a.id).collect::<Vec<_>>()
    } else {
        vec![]
    };

    let mut mention_ids = Vec::<String>::new();
    let mut legacy_mentions = Vec::<String>::new();
    if let Some(tags) = object.get("tag").and_then(Value::as_array) {
        ensure!(tags.len() <= 256, "too many tags");
        let base = origin();
        for tag in tags {
            if tag.get("type").and_then(Value::as_str) != Some("Mention") {
                continue;
            }
            if let Some(href) = tag.get("href").and_then(Value::as_str) {
                if object_addresses.iter().any(|v| v == href)
                    && activity_addresses.iter().any(|v| v == href)
                {
                    if let Some(id) = identity::path_id(href, &base, "/ap/actors/") {
                        mention_ids.push(id.to_owned());
                    } else if let Some(id) = identity::path_id(href, &base, "/users/") {
                        legacy_mentions.push(id.to_owned());
                    }
                }
            }
        }
    }

    mention_ids.sort();
    mention_ids.dedup();
    legacy_mentions.sort();
    legacy_mentions.dedup();
    ensure!(
        mention_ids.len() + legacy_mentions.len() <= MAX_NOTE_MENTIONS,
        "too many local mentions"
    );

    let mut mentions: Vec<String> = accounts::table
        .left_join(
            federation_local_keys::table.on(federation_local_keys::account_id.eq(accounts::id)),
        )
        .filter(
            federation_local_keys::misskey_id
                .is_null()
                .and(accounts::id.eq_any(&mention_ids))
                .or(federation_local_keys::misskey_id.eq_any(&legacy_mentions)),
        )
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .filter(diesel::dsl::not(diesel::dsl::exists(
            blocks::table.filter(
                blocks::blocker_id
                    .eq(accounts::id)
                    .and(blocks::blocked_id.eq(&actor.account_id))
                    .or(blocks::blocker_id
                        .eq(&actor.account_id)
                        .and(blocks::blocked_id.eq(accounts::id))),
            ),
        )))
        .filter(
            visibility
                .into_sql::<Text>()
                .ne("followers")
                .or(diesel::dsl::exists(
                    follows::table
                        .filter(follows::follower_id.eq(accounts::id))
                        .filter(follows::followee_id.eq(&actor.account_id)),
                )),
        )
        .select(accounts::id)
        .load::<String>(conn)
        .await?;
    if visibility == "specified" {
        mentions.retain(|m| direct.contains(m));
        for recipient in &direct {
            if !mentions.iter().any(|m| m == recipient) {
                mentions.push(recipient.clone());
            }
        }
    }
    Ok(Audience {
        visibility,
        followed,
        direct,
        mentions,
    })
}

pub(super) async fn reply_target(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    parent_uri: Option<&str>,
    audience: &Audience,
    existing_id: Option<&str>,
) -> anyhow::Result<(Option<String>, Option<String>)> {
    let visibility = audience.visibility;
    let direct = &audience.direct;
    let parent = match parent_uri {
        Some(parent) => identity::resolve_note(conn, parent).await?,
        None => None,
    };
    if let Some(id) = &parent {
        let parent_visibility = notes::table
            .find(id)
            .select(notes::visibility)
            .first::<String>(conn)
            .await?;
        ensure!(
            existing_id != Some(id.as_str())
                && note_access::can_view_note_with(conn, Some(&actor.account_id), id)
                    .await
                    .map_err(|_| anyhow!(inbox::Retryable))?,
            "reply parent unavailable"
        );
        if parent_visibility == "specified" {
            let members = direct::participants(conn, id).await?;
            ensure!(
                visibility == "specified"
                    && members.contains(&actor.account_id)
                    && direct.iter().all(|a| members.contains(a)),
                "reply exceeds original audience"
            );
        }
        ensure!(
            parent_visibility != "followers" || visibility == "followers",
            "unsupported reply audience"
        );
    }

    let mut reply_author = if let Some(parent_id) = &parent {
        notes::table
            .inner_join(accounts::table.on(accounts::id.eq(notes::author_id)))
            .filter(notes::id.eq(parent_id))
            .filter(accounts::host.is_null())
            .filter(accounts::is_suspended.eq(false))
            .filter(notes::deleted_at.is_null())
            .filter(
                notes::visibility
                    .ne("followers")
                    .or(notes::author_id.eq(&actor.account_id))
                    .or(notes::audience_id.eq(&actor.account_id))
                    .or(diesel::dsl::exists(
                        follows::table
                            .filter(follows::follower_id.eq(&actor.account_id))
                            .filter(follows::followee_id.eq(notes::audience_id)),
                    )),
            )
            .filter(
                visibility
                    .into_sql::<Text>()
                    .ne("followers")
                    .or(diesel::dsl::exists(
                        follows::table
                            .filter(follows::follower_id.eq(accounts::id))
                            .filter(follows::followee_id.eq(&actor.account_id)),
                    )),
            )
            .filter(diesel::dsl::not(diesel::dsl::exists(
                blocks::table.filter(
                    blocks::blocker_id
                        .eq(accounts::id)
                        .and(blocks::blocked_id.eq(&actor.account_id))
                        .or(blocks::blocker_id
                            .eq(&actor.account_id)
                            .and(blocks::blocked_id.eq(accounts::id))),
                ),
            )))
            .select(accounts::id)
            .first::<String>(conn)
            .await
            .optional()?
    } else {
        None
    };
    if visibility == "specified" {
        reply_author = reply_author.filter(|a| direct.contains(a));
    }
    Ok((parent, reply_author))
}

pub(super) async fn ensure_eligible(
    conn: &mut AsyncPgConnection,
    audience: &Audience,
    reference: bool,
    reply_author: Option<&str>,
    quoted: Option<&str>,
) -> anyhow::Result<()> {
    let local_quote =
        if let Some(id) = quoted.filter(|_| matches!(audience.visibility, "public" | "home")) {
            diesel::select(diesel::dsl::exists(
                notes::table
                    .inner_join(accounts::table.on(accounts::id.eq(notes::author_id)))
                    .filter(notes::id.eq(id))
                    .filter(accounts::host.is_null()),
            ))
            .get_result::<bool>(conn)
            .await?
        } else {
            false
        };
    ensure!(
        reference
            || audience.followed
            || !audience.mentions.is_empty()
            || reply_author.is_some()
            || local_quote,
        "no eligible local recipient"
    );
    Ok(())
}
