use super::super::{identity, origin, policy, quotes, receive};
use super::{err, Job};
use crate::server::{
    db,
    schema::{
        accounts, blocks, federation_actors, federation_follows, federation_local_reactions,
        federation_object_recipients as recipients, follows, misskey_note_recipients,
        note_mentions, note_poll_votes, note_polls, notes,
    },
    sql::{federation_contact_allowed, federation_has_rule},
};
use anyhow::Context;
use diesel::{
    dsl::{exists, not},
    prelude::*,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::Value;

diesel::define_sql_function! {
    fn array_position(ids: diesel::sql_types::Nullable<diesel::sql_types::Array<diesel::sql_types::Text>>, id: diesel::sql_types::Text)
        -> diesel::sql_types::Nullable<diesel::sql_types::Integer>;
}

macro_rules! blocked {
    ($left:expr, $right:expr) => {
        exists(
            blocks::table
                .filter(
                    blocks::blocker_id
                        .eq($left)
                        .and(blocks::blocked_id.eq($right))
                        .or(blocks::blocker_id
                            .eq($right)
                            .and(blocks::blocked_id.eq($left))),
                )
                .select(blocks::blocker_id),
        )
    };
}

// Keep this predicate and the activity-specific condition in one DB snapshot.
macro_rules! active_delivery {
    ($job:expr) => {
        exists(
            accounts::table
                .find($job.actor_id.as_str())
                .filter(accounts::host.is_null())
                .filter(not(accounts::is_suspended))
                .select(accounts::id),
        )
        .and(exists(
            federation_actors::table
                .inner_join(accounts::table)
                .filter(federation_actors::inbox_uri.eq($job.inbox_uri.as_str()))
                .filter(not(accounts::is_suspended))
                .filter(not(blocked!($job.actor_id.as_str(), accounts::id)))
                .select(federation_actors::account_id),
        ))
    };
}

pub(super) async fn permitted(job: &Job) -> anyhow::Result<bool> {
    let kind = job.activity["type"].as_str().unwrap_or_default();
    let object = &job.activity["object"];
    let mut conn = db::connection().await.map_err(err)?;
    if !policy::allowed(&mut conn, &job.inbox_uri.parse()?, true).await? {
        return Ok(false);
    }
    let denied: bool = diesel::select(exists(
        federation_actors::table
            .inner_join(accounts::table)
            .filter(federation_actors::inbox_uri.eq(&job.inbox_uri))
            .filter(not(federation_contact_allowed(accounts::host, true)))
            .select(federation_actors::account_id),
    ))
    .get_result(&mut conn)
    .await?;
    if denied {
        return Ok(false);
    }
    if matches!(kind, "Delete" | "Undo") {
        return Ok(true);
    }

    if kind == "QuoteRequest"
        || matches!(kind, "Accept" | "Reject") && object["type"] == "QuoteRequest"
    {
        if job.public_shared
            || !diesel::select(active_delivery!(job))
                .get_result::<bool>(&mut conn)
                .await?
        {
            return Ok(false);
        }
        return super::super::quote_handshake::may_deliver(
            &mut conn,
            &job.actor_id,
            &job.inbox_uri,
            &job.activity,
        )
        .await;
    }

    if let Some(original) = object["quote"].as_str() {
        let Some(id) = identity::resolve_note(&mut conn, original).await? else {
            return Ok(false);
        };
        let Some(source) = quotes::target(&mut conn, &id, &job.actor_id).await? else {
            return Ok(false);
        };
        let Some(quote_uri) = object["id"].as_str() else {
            return Ok(false);
        };
        let Some(quote) = identity::resolve_note(&mut conn, quote_uri).await? else {
            return Ok(false);
        };
        let live_edge = notes::table
            .find(&quote)
            .filter(notes::author_id.eq(&job.actor_id))
            .filter(notes::deleted_at.is_null())
            .filter(notes::renote_of.eq(&id))
            .select(notes::id);
        if !diesel::select(exists(live_edge))
            .get_result::<bool>(&mut conn)
            .await?
        {
            return Ok(false);
        }
        let remote_stamp = match object["quoteAuthorization"].as_str() {
            Some(stamp) if stamp != quotes::proof_uri(&quote) => {
                super::super::quote_handshake::approval(&mut conn, &quote, &id)
                    .await?
                    .as_deref()
                    == Some(stamp)
            }
            _ => false,
        };
        if !remote_stamp
            && !source
                .permits_local_author(&mut conn, &job.actor_id)
                .await?
        {
            return Ok(false);
        }
    }

    let object_type = object["type"].as_str();
    if job.public_shared {
        return if matches!(kind, "Create" | "Update") && object_type == Some("Note") {
            public_follower(&mut conn, job, object).await
        } else {
            Ok(false)
        };
    }

    match (kind, object_type) {
        ("Update", Some("Person")) => profile_update(&mut conn, job, None).await,
        ("Add" | "Remove", _) => {
            let Some(uri) = object.as_str() else {
                return Ok(false);
            };
            let Some(note) = identity::resolve_note(&mut conn, uri).await? else {
                return Ok(false);
            };
            profile_update(&mut conn, job, Some(&note)).await
        }
        ("Announce", _) => announce(&mut conn, job).await,
        ("Create", _) => {
            if let Some(ballot) = object["id"]
                .as_str()
                .and_then(|uri| identity::path_id(uri, &origin(), "/ap/ballots/"))
            {
                ballot_create(&mut conn, job, object, ballot).await
            } else {
                direct_note(&mut conn, job, object).await
            }
        }
        ("Update", Some("Question")) => poll_update(&mut conn, job, object).await,
        ("Update", Some("Note")) => direct_note(&mut conn, job, object).await,
        ("Follow", _) => follow(&mut conn, job).await,
        ("Like" | "EmojiReact", _) => reaction(&mut conn, job).await,
        ("Reject", _) => reject_follow(&mut conn, job).await,
        ("Accept", _) => accept_follow(&mut conn, job).await,
        _ => Ok(false),
    }
}

async fn public_follower(
    conn: &mut AsyncPgConnection,
    job: &Job,
    object: &Value,
) -> anyhow::Result<bool> {
    let uri = object["id"].as_str().context("missing public note")?;
    let Some(note) = identity::resolve_note(conn, uri).await? else {
        return Ok(false);
    };
    let sender = diesel::alias!(accounts as public_sender);
    let eligible = notes::table
        .inner_join(sender.on(sender.field(accounts::id).eq(notes::author_id)))
        .inner_join(recipients::table.on(recipients::note_id.eq(notes::id)))
        .inner_join(accounts::table.on(accounts::id.eq(recipients::account_id)))
        .inner_join(federation_actors::table.on(federation_actors::account_id.eq(accounts::id)))
        .inner_join(
            follows::table.on(follows::follower_id
                .eq(accounts::id)
                .and(follows::followee_id.eq(notes::audience_id))),
        )
        .filter(notes::id.eq(note))
        .filter(notes::author_id.eq(&job.actor_id))
        .filter(notes::visibility.eq("public"))
        .filter(notes::deleted_at.is_null())
        .filter(recipients::inbox_uri.eq(&job.inbox_uri))
        .filter(sender.field(accounts::host).is_null())
        .filter(not(sender.field(accounts::is_suspended)))
        .filter(not(accounts::is_suspended))
        .filter(
            federation_actors::inbox_uri
                .eq(&job.inbox_uri)
                .or(federation_actors::shared_inbox_uri.eq(&job.inbox_uri)),
        )
        .filter(federation_contact_allowed(accounts::host, true))
        .filter(not(blocked!(job.actor_id.as_str(), accounts::id)))
        .select(notes::id);
    Ok(diesel::select(exists(eligible)).get_result(conn).await?)
}

async fn profile_update(
    conn: &mut AsyncPgConnection,
    job: &Job,
    pin: Option<&str>,
) -> anyhow::Result<bool> {
    let follower = follows::table
        .inner_join(
            federation_actors::table.on(federation_actors::account_id.eq(follows::follower_id)),
        )
        .inner_join(accounts::table.on(accounts::id.eq(follows::follower_id)))
        .filter(follows::followee_id.eq(&job.actor_id))
        .filter(federation_actors::inbox_uri.eq(&job.inbox_uri))
        .filter(not(accounts::is_suspended))
        .filter(federation_contact_allowed(accounts::host, true))
        .filter(not(blocked!(job.actor_id.as_str(), accounts::id)))
        .select(follows::follower_id);
    let allowed = active_delivery!(job).and(exists(follower));
    if let Some(note) = pin {
        let visible = exists(
            notes::table
                .find(note)
                .filter(notes::author_id.eq(&job.actor_id))
                .filter(notes::local_author)
                .filter(crate::server::profile_pins::eligible())
                .select(notes::id),
        );
        return Ok(diesel::select(allowed.and(visible))
            .get_result(conn)
            .await?);
    }
    Ok(diesel::select(allowed).get_result(conn).await?)
}

async fn announce(conn: &mut AsyncPgConnection, job: &Job) -> anyhow::Result<bool> {
    let uri = job.activity["id"].as_str().context("missing Announce id")?;
    let share = identity::path_id(uri, &origin(), "/ap/activities/announce/")
        .context("invalid local Announce URI")?;
    let to_public = receive::addressed(&job.activity, "to").is_ok_and(|to| {
        to.iter()
            .any(|v| v == "https://www.w3.org/ns/activitystreams#Public")
    });
    let target = diesel::alias!(notes as announce_target);
    let peer = diesel::alias!(accounts as announce_peer);
    let peer_id = peer.field(accounts::id);

    let followed = exists(
        follows::table
            .filter(follows::follower_id.eq(peer_id))
            .filter(follows::followee_id.eq(&job.actor_id))
            .select(follows::follower_id),
    );
    let audience = recipients::table
        .filter(recipients::note_id.eq(share))
        .filter(recipients::inbox_uri.eq(&job.inbox_uri));
    let ineligible = recipients::table
        .inner_join(peer.on(peer_id.eq(recipients::account_id)))
        .filter(recipients::note_id.eq(share))
        .filter(recipients::inbox_uri.eq(&job.inbox_uri))
        .filter(
            peer.field(accounts::is_suspended)
                .or(not(federation_contact_allowed(
                    peer.field(accounts::host),
                    true,
                )))
                .or(blocked!(peer_id, job.actor_id.as_str()))
                .or(blocked!(peer_id, accounts::id))
                .or(peer_id.ne(accounts::id).and(not(followed))),
        )
        .select(recipients::account_id);
    let eligible = notes::table
        .inner_join(target.on(target.field(notes::id).nullable().eq(notes::renote_of)))
        .inner_join(accounts::table.on(accounts::id.eq(target.field(notes::author_id))))
        .filter(notes::id.eq(share))
        .filter(notes::author_id.eq(&job.actor_id))
        .filter(notes::pure_renote)
        .filter(notes::deleted_at.is_null())
        .filter(target.field(notes::deleted_at).is_null())
        .filter(
            target
                .field(notes::visibility)
                .eq("public".into_sql::<diesel::sql_types::Text>())
                .or(target
                    .field(notes::visibility)
                    .eq("home".into_sql::<diesel::sql_types::Text>())
                    .and((!to_public).into_sql::<diesel::sql_types::Bool>())),
        )
        .filter(not(accounts::is_suspended))
        .filter(not(federation_has_rule(accounts::host, "blocked")))
        .filter(not(blocked!(job.actor_id.as_str(), accounts::id)))
        .filter(exists(audience.select(recipients::account_id)))
        .filter(not(exists(ineligible)))
        .select(notes::id);
    Ok(diesel::select(active_delivery!(job).and(exists(eligible)))
        .get_result(conn)
        .await?)
}

async fn ballot_create(
    conn: &mut AsyncPgConnection,
    job: &Job,
    object: &Value,
    ballot: &str,
) -> anyhow::Result<bool> {
    let note = note_poll_votes::table
        .inner_join(notes::table.on(notes::id.eq(note_poll_votes::note_id)))
        .inner_join(federation_actors::table.on(federation_actors::account_id.eq(notes::author_id)))
        .inner_join(accounts::table.on(accounts::id.eq(federation_actors::account_id)))
        .filter(note_poll_votes::source_id.eq(ballot))
        .filter(note_poll_votes::account_id.eq(&job.actor_id))
        .filter(federation_actors::inbox_uri.eq(&job.inbox_uri))
        .filter(federation_actors::actor_uri.eq(object["to"][0].as_str().unwrap_or_default()))
        .filter(federation_contact_allowed(accounts::host, true))
        .select(notes::id)
        .get_result::<String>(conn)
        .await
        .optional()?;
    let Some(note) = note else {
        return Ok(false);
    };
    let active: bool = diesel::select(active_delivery!(job))
        .get_result(conn)
        .await?;
    Ok(active
        && crate::server::note_access::can_view_note_with(conn, Some(&job.actor_id), &note)
            .await
            .map_err(err)?)
}

async fn poll_update(
    conn: &mut AsyncPgConnection,
    job: &Job,
    object: &Value,
) -> anyhow::Result<bool> {
    let uri = object["id"].as_str().unwrap_or_default();
    let Some(note) = identity::resolve_note(conn, uri).await? else {
        return Ok(false);
    };
    let parent = diesel::alias!(notes as poll_parent);
    let audience = recipients::table
        .filter(recipients::note_id.eq(&note))
        .filter(recipients::inbox_uri.eq(&job.inbox_uri));
    let poll = notes::table
        .inner_join(note_polls::table)
        .filter(notes::id.eq(&note))
        .filter(notes::author_id.eq(&job.actor_id))
        .filter(notes::deleted_at.is_null())
        .select(notes::id);
    let specified = exists(
        misskey_note_recipients::table
            .filter(misskey_note_recipients::note_id.eq(&note))
            .filter(misskey_note_recipients::account_id.eq(accounts::id))
            .select(misskey_note_recipients::account_id),
    );
    let follower = exists(
        follows::table
            .filter(follows::follower_id.eq(accounts::id))
            .filter(follows::followee_id.eq(notes::audience_id))
            .select(follows::follower_id),
    );
    let voter = exists(
        note_poll_votes::table
            .filter(note_poll_votes::note_id.eq(&note))
            .filter(note_poll_votes::account_id.eq(accounts::id))
            .select(note_poll_votes::source_id),
    );
    let mentioned = exists(
        note_mentions::table
            .filter(note_mentions::note_id.eq(&note))
            .filter(note_mentions::account_id.eq(accounts::id))
            .select(note_mentions::account_id),
    );
    let replied_to = exists(
        parent
            .filter(parent.field(notes::id).nullable().eq(notes::reply_to))
            .filter(parent.field(notes::author_id).eq(accounts::id))
            .select(parent.field(notes::id)),
    );
    let eligible = specified
        .or(notes::visibility.ne("specified").and(follower))
        .or(notes::visibility.eq_any(["public", "home"]).and(
            voter
                .or(mentioned)
                .or(array_position(notes::reply_recipient_ids, accounts::id).is_not_null())
                .or(notes::reply_recipient_ids.is_null().and(replied_to)),
        ));
    let ineligible = recipients::table
        .inner_join(notes::table)
        .inner_join(accounts::table.on(accounts::id.eq(recipients::account_id)))
        .filter(recipients::note_id.eq(&note))
        .filter(recipients::inbox_uri.eq(&job.inbox_uri))
        .filter(
            accounts::is_suspended
                .or(not(federation_contact_allowed(accounts::host, true)))
                .or(not(exists(
                    federation_actors::table
                        .filter(federation_actors::account_id.eq(accounts::id))
                        .filter(federation_actors::inbox_uri.eq(&job.inbox_uri))
                        .select(federation_actors::account_id),
                )))
                .or(blocked!(job.actor_id.as_str(), accounts::id))
                .or(not(eligible)),
        )
        .select(recipients::account_id);
    Ok(diesel::select(
        active_delivery!(job)
            .and(exists(poll))
            .and(exists(audience.select(recipients::account_id)))
            .and(not(exists(ineligible))),
    )
    .get_result(conn)
    .await?)
}

async fn direct_note(
    conn: &mut AsyncPgConnection,
    job: &Job,
    object: &Value,
) -> anyhow::Result<bool> {
    let uri = object["id"].as_str().context("missing Create object")?;
    let note = identity::resolve_note(conn, uri)
        .await?
        .context("invalid local note URI")?;
    let parent = diesel::alias!(notes as note_parent);
    let audience = recipients::table
        .inner_join(notes::table)
        .filter(recipients::note_id.eq(&note))
        .filter(recipients::inbox_uri.eq(&job.inbox_uri));
    let live = audience
        .filter(notes::author_id.eq(&job.actor_id))
        .filter(notes::deleted_at.is_null())
        .select(recipients::account_id);
    let follower = exists(
        follows::table
            .filter(follows::follower_id.eq(accounts::id))
            .filter(follows::followee_id.eq(notes::audience_id))
            .select(follows::follower_id),
    );
    let specified = exists(
        misskey_note_recipients::table
            .filter(misskey_note_recipients::note_id.eq(notes::id))
            .filter(misskey_note_recipients::account_id.eq(accounts::id))
            .select(misskey_note_recipients::account_id),
    );
    let mentioned = exists(
        note_mentions::table
            .filter(note_mentions::note_id.eq(notes::id))
            .filter(note_mentions::account_id.eq(accounts::id))
            .select(note_mentions::account_id),
    );
    let replied_to = exists(
        parent
            .filter(
                parent
                    .field(notes::id)
                    .nullable()
                    .eq(notes::reply_to)
                    .or(not(notes::pure_renote)
                        .and(parent.field(notes::id).nullable().eq(notes::renote_of))),
            )
            .filter(parent.field(notes::author_id).eq(accounts::id))
            .select(parent.field(notes::id)),
    );
    let requires_follow = notes::visibility.eq("followers").or(notes::visibility
        .eq_any(["public", "home"])
        .and(not(mentioned))
        .and(array_position(notes::reply_recipient_ids, accounts::id).is_null())
        .and(not(notes::reply_recipient_ids.is_null().and(replied_to))));
    let ineligible = audience
        .inner_join(accounts::table.on(accounts::id.eq(recipients::account_id)))
        .filter(
            accounts::is_suspended
                .or(not(federation_contact_allowed(accounts::host, true)))
                .or(not(exists(
                    federation_actors::table
                        .filter(federation_actors::account_id.eq(accounts::id))
                        .filter(federation_actors::inbox_uri.eq(&job.inbox_uri))
                        .select(federation_actors::account_id),
                )))
                .or(blocked!(job.actor_id.as_str(), accounts::id))
                .or(requires_follow.and(not(follower)))
                .or(notes::visibility.eq("specified").and(not(specified))),
        )
        .select(recipients::account_id);
    Ok(diesel::select(
        active_delivery!(job)
            .and(exists(live))
            .and(not(exists(ineligible))),
    )
    .get_result(conn)
    .await?)
}

async fn follow(conn: &mut AsyncPgConnection, job: &Job) -> anyhow::Result<bool> {
    let id = job.activity["id"].as_str().context("missing Follow id")?;
    let pending = federation_follows::table
        .filter(federation_follows::follower_id.eq(&job.actor_id))
        .filter(federation_follows::follow_uri.eq(id))
        .filter(federation_follows::state.eq("pending"))
        .select(federation_follows::follower_id);
    Ok(diesel::select(active_delivery!(job).and(exists(pending)))
        .get_result(conn)
        .await?)
}

async fn reaction(conn: &mut AsyncPgConnection, job: &Job) -> anyhow::Result<bool> {
    let id = job.activity["id"].as_str().context("missing reaction id")?;
    let live = federation_local_reactions::table
        .filter(federation_local_reactions::account_id.eq(&job.actor_id))
        .filter(federation_local_reactions::activity_uri.eq(id))
        .select(federation_local_reactions::note_id);
    let note_id: Option<String> = live
        .filter(active_delivery!(job))
        .first(conn)
        .await
        .optional()?;
    let Some(note_id) = note_id else {
        return Ok(false);
    };
    use super::super::outgoing::{reaction_destinations, record_reaction_attempt};
    if reaction_destinations(conn, &note_id, &job.actor_id, Some(&job.inbox_uri))
        .await?
        .is_empty()
    {
        return Ok(false);
    }
    Ok(record_reaction_attempt(conn, &note_id, &job.actor_id, id, &job.inbox_uri).await?)
}

async fn reject_follow(conn: &mut AsyncPgConnection, job: &Job) -> anyhow::Result<bool> {
    let object = job
        .activity
        .get("object")
        .context("missing rejected Follow")?;
    let id = object["id"]
        .as_str()
        .context("missing rejected Follow id")?;
    let follower = object["actor"]
        .as_str()
        .context("missing rejected follower")?;
    let followee = object["object"]
        .as_str()
        .context("missing rejected followee")?;
    if identity::actor(conn, &job.actor_id).await?.uri != followee {
        return Ok(false);
    }
    let outstanding = federation_follows::table
        .filter(federation_follows::follower_id.eq(federation_actors::account_id))
        .filter(federation_follows::followee_id.eq(&job.actor_id))
        .filter(federation_follows::follow_uri.eq(id))
        .select(federation_follows::follower_id);
    let eligible = federation_actors::table
        .filter(federation_actors::actor_uri.eq(follower))
        .filter(federation_actors::inbox_uri.eq(&job.inbox_uri))
        .filter(not(exists(outstanding)))
        .select(federation_actors::account_id);
    Ok(diesel::select(exists(eligible)).get_result(conn).await?)
}

async fn accept_follow(conn: &mut AsyncPgConnection, job: &Job) -> anyhow::Result<bool> {
    let object = job
        .activity
        .get("object")
        .context("missing accepted Follow")?;
    let follow = object
        .as_str()
        .or_else(|| object["id"].as_str())
        .context("missing accepted Follow id")?;
    let active = federation_follows::table
        .inner_join(
            follows::table.on(follows::follower_id
                .eq(federation_follows::follower_id)
                .and(follows::followee_id.eq(federation_follows::followee_id))),
        )
        .inner_join(
            federation_actors::table
                .on(federation_actors::account_id.eq(federation_follows::follower_id)),
        )
        .inner_join(accounts::table.on(accounts::id.eq(federation_follows::follower_id)))
        .filter(federation_follows::follow_uri.eq(follow))
        .filter(federation_follows::followee_id.eq(&job.actor_id))
        .filter(federation_follows::state.eq("accepted"))
        .filter(federation_actors::inbox_uri.eq(&job.inbox_uri))
        .filter(not(accounts::is_suspended))
        .filter(not(blocked!(job.actor_id.as_str(), accounts::id)))
        .select(federation_follows::follower_id);
    Ok(diesel::select(active_delivery!(job).and(exists(active)))
        .get_result(conn)
        .await?)
}
