use super::FederatedActor;
use crate::models::mentions::{MAX_DIRECT_RECIPIENTS, MAX_NOTE_MENTIONS};
use crate::server::{
    direct,
    federation::{
        identity, policy,
        receive::{addressed, audience},
    },
    note_access,
    schema::{accounts, blocks, follows, notes},
};
use anyhow::{anyhow, ensure};
use diesel::{
    prelude::*,
    sql_types::{Array, Bool, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::Value;
use std::collections::BTreeSet;

diesel::define_sql_function! {
    fn federation_reply_audience_allows(parent_id: Text, child_visibility: Text, recipients: Array<Text>) -> Bool;
}

pub(super) struct Audience {
    pub(super) visibility: &'static str,
    pub(super) followed: bool,
    pub(super) recipients: Vec<String>,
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
    let tags = object
        .get("tag")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if reference || (tags.is_empty() && visibility != "specified") {
        return Ok(Audience {
            visibility,
            followed,
            recipients: Vec::new(),
            mentions: Vec::new(),
        });
    }

    let object_addresses = [addressed(object, "to")?, addressed(object, "cc")?].concat();
    let activity_addresses = [addressed(activity, "to")?, addressed(activity, "cc")?].concat();
    let activity_addresses: BTreeSet<_> = activity_addresses.iter().map(String::as_str).collect();
    let shared: BTreeSet<_> = object_addresses
        .iter()
        .map(String::as_str)
        .filter(|address| activity_addresses.contains(address))
        .collect();

    ensure!(tags.len() <= 256, "too many tags");
    let mut tagged = BTreeSet::new();
    for tag in tags {
        if tag["type"] != "Mention" {
            continue;
        }
        if let Some(href) = tag["href"].as_str().filter(|href| shared.contains(href)) {
            tagged.insert(href);
        }
    }
    ensure!(
        tagged.len() <= MAX_NOTE_MENTIONS,
        "too many addressed mentions"
    );

    let addressed = if visibility == "specified" {
        ensure!(
            shared.len() <= MAX_DIRECT_RECIPIENTS,
            "too many specified recipients"
        );
        shared
    } else {
        tagged
    };
    let accounts = if addressed.is_empty() {
        Vec::new()
    } else {
        let addressed = addressed.into_iter().map(str::to_owned).collect::<Vec<_>>();
        direct::addressed_accounts(conn, &addressed, &actor.account_id).await?
    };
    ensure!(
        visibility != "specified" || accounts.iter().any(|account| account.local),
        "no addressed local account"
    );

    let mut recipients = Vec::new();
    let mut mentions = Vec::new();
    for account in accounts {
        if account.local {
            mentions.push(account.id.clone());
        }
        if matches!(visibility, "followers" | "specified") {
            recipients.push(account.id);
        }
    }
    Ok(Audience {
        visibility,
        followed,
        recipients,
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
    let Some(uri) = parent_uri else {
        return Ok((None, None));
    };
    let Some(parent) = identity::resolve_note(conn, uri).await? else {
        return Ok((None, None));
    };
    ensure!(
        existing_id != Some(parent.as_str()),
        "reply parent unavailable"
    );
    let author = note_access::visible_notes(Some(&actor.account_id))
        .filter(notes::id.eq(&parent))
        .filter(notes::pure_renote.eq(false))
        .filter(federation_reply_audience_allows(
            &parent,
            audience.visibility,
            &audience.recipients,
        ))
        .select(notes::author_id)
        .first::<String>(conn)
        .await
        .optional()?
        .ok_or_else(|| anyhow!("reply parent unavailable"))?;

    let reply_author = accounts::table
        .find(author)
        .filter(accounts::host.is_null())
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
            audience
                .visibility
                .into_sql::<Text>()
                .eq_any(["public", "home"])
                .or(accounts::id.eq_any(&audience.recipients))
                .or(audience.visibility.into_sql::<Text>().eq("followers").and(
                    diesel::dsl::exists(
                        follows::table
                            .filter(follows::follower_id.eq(accounts::id))
                            .filter(follows::followee_id.eq(&actor.account_id)),
                    ),
                )),
        )
        .select(accounts::id)
        .first::<String>(conn)
        .await
        .optional()?;
    Ok((Some(parent), reply_author))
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
