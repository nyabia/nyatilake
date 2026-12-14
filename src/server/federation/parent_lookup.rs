use super::{
    actor, fetch, identity, inbox,
    instance::InstanceActor,
    network, policy,
    reference::{self, Missing, ReferenceKind, Resolution},
};
use crate::server::{
    config, db,
    schema::{
        accounts, federation_actors as actors, federation_objects as objects,
        federation_pending_replies as pending, notes,
    },
};
use anyhow::{ensure, Context};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use reqwest_middleware::ClientWithMiddleware;
use serde_json::Value;
use url::Url;

mod queue;
#[cfg(test)]
mod tests;

pub(super) async fn schedule(
    conn: &mut AsyncPgConnection,
    child_id: &str,
    kind: ReferenceKind,
    hint: &Value,
) -> QueryResult<()> {
    match kind {
        ReferenceKind::ReplyParent | ReferenceKind::QuoteAuthorization => return Ok(()),
        ReferenceKind::AnnounceTarget
        | ReferenceKind::ReactionTarget
        | ReferenceKind::QuoteTarget
        | ReferenceKind::QuoteInstrument
        | ReferenceKind::FeaturedPost => {}
    }
    if let Some(uri) = reference::lookup_hint(hint) {
        queue::enqueue(conn, child_id, uri).await?;
    }
    Ok(())
}

#[derive(Queryable)]
struct Source {
    object_uri: String,
    actor_uri: String,
    hint: Option<Value>,
}

// The job is a locator, not authority. Recheck the live edge under lock before writing.
async fn source(conn: &mut AsyncPgConnection, job: &queue::Job) -> anyhow::Result<Url> {
    let raw = objects::raw_json;
    let child = pending::table
        .inner_join(notes::table.on(notes::id.eq(pending::note_id)))
        .inner_join(objects::table.on(objects::note_id.eq(notes::id)))
        .inner_join(accounts::table.on(accounts::id.eq(notes::author_id)))
        .inner_join(actors::table.on(actors::account_id.eq(accounts::id)))
        .filter(pending::note_id.eq(&job.child_id))
        .filter(pending::parent_uri.eq(&job.parent_uri))
        .filter(notes::reference_only)
        .filter(notes::local_author.eq(false))
        .filter(notes::pure_renote.eq(false))
        .filter(notes::deleted_at.is_null())
        .filter(notes::reply_to.is_null())
        .filter(notes::visibility.eq_any(["public", "home"]))
        .filter(accounts::host.is_not_null())
        .filter(accounts::is_suspended.eq(false))
        .filter(objects::actor_id.eq(notes::author_id))
        .filter(raw.retrieve_as_text("id").eq(objects::object_uri))
        .filter(raw.retrieve_as_text("attributedTo").eq(actors::actor_uri))
        .select((
            objects::object_uri,
            actors::actor_uri,
            raw.retrieve_as_object("inReplyTo").nullable(),
        ))
        .for_share()
        .first::<Source>(conn)
        .await?;
    let actor = Url::parse(&child.actor_uri)?;
    ensure!(
        child.hint.as_ref().and_then(reference::lookup_hint) == Some(job.parent_uri.as_str())
            && child.object_uri != job.parent_uri
            && Url::parse(&child.object_uri)?.origin() == actor.origin()
            && policy::allowed(conn, &actor, false).await?,
        "indirect reply no longer eligible"
    );
    ensure!(
        identity::resolve_note(conn, &job.parent_uri)
            .await?
            .is_none(),
        "parent already known"
    );
    Ok(actor)
}

async fn resolve(
    client: &ClientWithMiddleware,
    job: &queue::Job,
    mut conn: db::ConnectionHandle,
) -> anyhow::Result<()> {
    let missing = Missing::remote(&job.parent_uri, ReferenceKind::ReplyParent)
        .filter(|missing| missing.uri().as_str() == job.parent_uri)
        .context("invalid parent URI")?;
    let uri = source(&mut conn, job).await?;
    let sender = actor::find_remote_with(&mut conn, &uri)
        .await?
        .context("unknown reply author")?;
    drop(conn);

    let signer = InstanceActor::get().await?;
    ensure!(tokio::time::Instant::now() < job.deadline, fetch::Temporary);
    let fetched = tokio::time::timeout_at(
        job.deadline,
        missing.fetch(
            client,
            &mut fetch::FetchBudget::default(),
            signer,
            &uri,
            &[],
        ),
    )
    .await
    .map_err(|_| fetch::Temporary)??;

    let mut conn = db::connection().await.map_err(|_| inbox::Retryable)?;
    (*conn)
        .transaction::<(), anyhow::Error, _>(async |conn| {
            actor::lock_person(conn, fetched.owner.as_str()).await?;
            let resolution = Resolution {
                notes: std::slice::from_ref(&fetched),
                ..Default::default()
            };
            reference::lock_objects(conn, &Value::Null, resolution).await?;
            ensure!(source(conn, job).await? == uri, "reply author changed");
            reference::store(conn, &sender, &fetched).await?;
            reference::attach_waiting(conn, &Value::Null, resolution).await?;

            let linked = notes::table
                .find(&job.child_id)
                .inner_join(objects::table.on(notes::reply_to.eq(objects::note_id.nullable())))
                .filter(objects::object_uri.eq(&job.parent_uri));
            ensure!(
                diesel::select(exists(linked))
                    .get_result::<bool>(conn)
                    .await?,
                "parent link denied"
            );
            Ok(())
        })
        .await
}

async fn run_once(client: &ClientWithMiddleware) -> anyhow::Result<bool> {
    let mut conn = db::connection().await?;
    let Some(job) = queue::claim(&mut conn).await? else {
        return Ok(false);
    };
    let result = resolve(client, &job, conn).await;
    let retry = result.as_ref().is_err_and(inbox::is_retryable);
    if result.is_err() {
        tracing::debug!(retry, "remote reply parent not linked");
    }
    let mut conn = db::connection().await?;
    queue::finish(&mut conn, &job, retry).await?;
    Ok(true)
}

pub(super) async fn worker() {
    let Ok(client) = network::client(&config().federation_test_origins) else {
        tracing::error!("could not initialize federation parent lookup client");
        return;
    };
    loop {
        if run_once(&client).await.is_err() {
            tracing::warn!("could not process federation parent lookup queue");
        }
        tokio::time::sleep(queue::MIN_GROUP_INTERVAL).await;
    }
}
