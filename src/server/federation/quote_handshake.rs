//! FEP-044f: the quoting server asks; only the original author issues a stamp.
use super::{
    actor::FederatedActor,
    db, identity,
    inbox::Retryable,
    origin, outgoing, quotes, receive,
    reference::{self, Missing, ReferenceKind, Resolution},
};
use crate::server::{
    notifications, outbox,
    schema::{
        accounts, federation_actors as actors, federation_objects as objects,
        federation_quote_grants as grants, federation_quote_requests as requests, notes,
    },
    sql::federation_contact_allowed,
};
use anyhow::{ensure, Context};
use diesel::{dsl::not, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::{json, Value};
use url::Url;
use uuid::Uuid;

const REQUEST: &str = "https://w3id.org/fep/044f#QuoteRequest";
const REQUEST_PATH: &str = "/ap/quote-requests/";
const AS: &str = "https://www.w3.org/ns/activitystreams";
const OWNED_ENDPOINT_BYTE_LIMIT: usize = 2048;

pub(super) fn is_request(kind: &str) -> bool {
    matches!(kind, "QuoteRequest" | REQUEST)
}

pub(super) fn is_request_response(activity: &Value, uri: &str) -> bool {
    activity["object"]["type"].as_str().is_some_and(is_request)
        || identity::path_id(uri, &origin(), REQUEST_PATH).is_some()
}

fn object_id(v: &Value) -> anyhow::Result<&str> {
    v.as_str()
        .or_else(|| v["id"].as_str())
        .context("missing quote object identifier")
}

// Never let a remote request redirect a reply or a signed fetch off the sender's origin.
fn owned_endpoint(uri: &Url, owner: &Url) -> bool {
    uri.origin() == owner.origin()
        && uri.as_str().len() <= OWNED_ENDPOINT_BYTE_LIMIT
        && (uri.scheme() == "https"
            || crate::server::config()
                .federation_test_origins
                .contains(&uri.origin().ascii_serialization()))
        && uri.fragment().is_none()
        && uri.username().is_empty()
        && uri.password().is_none()
}

fn addressed_to(activity: &Value, actor: &str) -> anyhow::Result<()> {
    let to = receive::addressed(activity, "to")?;
    let cc = receive::addressed(activity, "cc")?;
    // Mastodon omits both. When explicitly addressed, require the intended peer.
    ensure!(
        receive::addressed(activity, "bto")?.is_empty()
            && receive::addressed(activity, "bcc")?.is_empty()
            && ((to.is_empty() && cc.is_empty()) || to.iter().chain(&cc).any(|a| a == actor)),
        "wrong quote request audience"
    );
    Ok(())
}

pub(super) async fn approval(
    conn: &mut AsyncPgConnection,
    quote: &str,
    target: &str,
) -> QueryResult<Option<String>> {
    requests::table
        .find(quote)
        .filter(requests::target_id.eq(target))
        .filter(requests::state.eq("accepted"))
        .select(requests::approval_uri.assume_not_null())
        .first(conn)
        .await
        .optional()
}

// Insert alongside Create (including HOME) in the publication transaction. A missing
// policy is legacy compatibility, not a signal to send every peer a QuoteRequest.
pub(super) async fn enqueue(
    conn: &mut AsyncPgConnection,
    quote: &str,
    author: &str,
    original: &str,
    create: &Value,
) -> Result<(), ServerFnError> {
    let Some(target) = quotes::target(conn, original, author)
        .await
        .map_err(db::internal)?
    else {
        return Ok(());
    };
    if !target.uses_quote_requests()
        || !target.permits(author, create["actor"].as_str().unwrap_or_default())
    {
        return Ok(());
    }
    let endpoint = actors::table
        .inner_join(accounts::table)
        .filter(actors::account_id.eq(&target.author))
        .filter(federation_contact_allowed(accounts::host, true))
        .select((actors::actor_uri, actors::inbox_uri))
        .first::<(String, String)>(conn)
        .await
        .optional()
        .map_err(db::internal)?;
    let Some((issuer, inbox)) = endpoint else {
        return Ok(());
    };
    if !Url::parse(&issuer)
        .ok()
        .zip(Url::parse(&inbox).ok())
        .is_some_and(|(actor, inbox)| owned_endpoint(&inbox, &actor))
    {
        return Ok(());
    }
    if diesel::insert_into(requests::table)
        .values((
            requests::quote_id.eq(quote),
            requests::target_id.eq(original),
            requests::issuer_id.eq(&target.author),
        ))
        .on_conflict_do_nothing()
        .execute(conn)
        .await
        .map_err(db::internal)?
        == 0
    {
        return Ok(());
    }
    let id = format!("{}{REQUEST_PATH}{quote}", origin());
    let mut context = create["@context"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![create["@context"].clone()]);
    context.push(json!({"QuoteRequest": REQUEST}));
    let request = json!({"@context":context,"id":id,"type":"QuoteRequest","actor":create["actor"],"to":[issuer],
        "object":create["object"]["quote"],"instrument":create["object"]});
    outgoing::delivery(conn, &id, author, &inbox, request).await
}

/// The inline instrument is authenticated by the request signature; a URI-only
/// instrument must already be known or fetched canonically from this signer.
pub(super) async fn incoming(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    original: &str,
    resolution: Resolution<'_>,
) -> anyhow::Result<()> {
    ensure!(
        owned_endpoint(&actor.inbox, &actor.uri),
        "foreign quote response inbox"
    );
    ensure!(
        Url::parse(original)?.origin() == Url::parse(&origin())?.origin(),
        "not our quoted object"
    );
    let original_id = identity::resolve_note(conn, original)
        .await?
        .context("unknown local quote target")?;
    let target = quotes::target(conn, &original_id, &actor.account_id)
        .await?
        .context("unavailable local quote target")?;
    let issuer = identity::actor(conn, &target.author).await?.uri;
    addressed_to(activity, &issuer)?;
    let instrument = &activity["instrument"];
    let quote = object_id(instrument)?;
    let uri = Url::parse(quote)?;
    ensure!(
        owned_endpoint(&uri, &actor.uri) && uri.as_str() == quote,
        "foreign quote instrument"
    );
    let mut result = None;
    if target.permits(&actor.account_id, actor.uri.as_str()) {
        db::advisory_name_lock(conn, quote, 48112058).await?;
        let doc = if instrument.is_object() {
            Some(instrument)
        } else {
            resolution
                .notes
                .iter()
                .find(|f| f.object["id"].as_str() == Some(quote))
                .map(|f| &f.object)
        };
        if let Some(doc) = doc {
            ensure!(
                reference::public_owner(doc, &uri, ReferenceKind::QuoteInstrument)? == actor.uri
                    && quotes::reference(doc, &crate::server::config().federation_test_origins)
                        == Some(original),
                "instrument does not bind signer and target"
            );
            receive::create_note(
                conn,
                actor,
                doc,
                doc,
                receive::NoteSource::Reference(ReferenceKind::QuoteInstrument),
            )
            .await?;
        } else if identity::resolve_note(conn, quote).await?.is_none() {
            ensure!(
                resolution.discover(ReferenceKind::QuoteInstrument),
                "missing quote instrument"
            );
            return Err(Missing::remote(quote, ReferenceKind::QuoteInstrument)
                .context("invalid quote instrument")?
                .into());
        }
        let id = objects::table
            .inner_join(notes::table)
            .filter(objects::object_uri.eq(quote))
            .filter(objects::actor_id.eq(&actor.account_id))
            .filter(notes::author_id.eq(&actor.account_id))
            .filter(notes::renote_of.eq(&original_id))
            .filter(not(notes::pure_renote))
            .filter(notes::deleted_at.is_null())
            .filter(notes::visibility.eq_any(["public", "home"]))
            .select(notes::id)
            .first::<String>(conn)
            .await
            .optional()?
            .context("stored quote disagrees with request")?;
        diesel::insert_into(grants::table)
            .values((grants::quote_id.eq(&id), grants::target_id.eq(&original_id)))
            .on_conflict_do_nothing()
            .execute(conn)
            .await?;
        result = Some(quotes::proof_uri(&id));
    }
    let reply_id = format!("{}/ap/activities/{}", origin(), Uuid::now_v7());
    let mut reply = json!({"@context":[AS,{"QuoteRequest":REQUEST}],"id":reply_id,"actor":issuer,"to":[actor.uri],
        "type":if result.is_some() {"Accept"} else {"Reject"},
        "object":{"type":"QuoteRequest","id":activity["id"],"actor":actor.uri,"object":original,"instrument":quote}});
    if let Some(result) = result {
        reply["result"] = Value::String(result)
    }
    outgoing::delivery(conn, &reply_id, &target.author, actor.inbox.as_str(), reply)
        .await
        .map_err(|_| Retryable)?;
    Ok(())
}

pub(super) async fn response(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    uri: &str,
    resolution: Resolution<'_>,
) -> anyhow::Result<()> {
    let base = origin();
    let quote = identity::path_id(uri, &base, REQUEST_PATH).context("unknown quote request")?;
    let (original, state) = requests::table
        .find(quote)
        .filter(requests::issuer_id.eq(&actor.account_id))
        .select((requests::target_id, requests::state))
        .for_update()
        .first::<(String, String)>(conn)
        .await
        .optional()?
        .context("unknown request or foreign responder")?;
    let author = notes::table
        .find(quote)
        .filter(notes::local_author.eq(true))
        .select(notes::author_id)
        .first::<String>(conn)
        .await?;
    let author_uri = identity::actor(conn, &author).await?.uri;
    addressed_to(activity, &author_uri)?;
    let instrument_uri = identity::object_uri(conn, quote).await?;
    let request = &activity["object"];
    if request.is_object() {
        ensure!(
            request["type"].as_str().is_some_and(is_request)
                && request["actor"] == author_uri
                && object_id(&request["instrument"])? == instrument_uri
                && object_id(&request["object"])? == identity::object_uri(conn, &original).await?,
            "wrong embedded QuoteRequest"
        );
    }
    if state != "pending" {
        return Ok(());
    }
    if activity["type"] == "Reject" {
        return deny(conn, quote, &original, &author).await;
    }
    let public_quote = notes::table
        .find(quote)
        .filter(notes::deleted_at.is_null())
        .filter(notes::visibility.eq_any(["public", "home"]))
        .filter(not(notes::pure_renote))
        .filter(notes::renote_of.eq(&original))
        .inner_join(accounts::table)
        .filter(not(accounts::is_suspended));
    if !diesel::select(diesel::dsl::exists(public_quote))
        .get_result::<bool>(conn)
        .await?
    {
        return Ok(());
    }
    let Some(target) = quotes::target(conn, &original, &author).await? else {
        return Ok(());
    };
    ensure!(target.author == actor.account_id, "quote issuer changed");
    let stamp = object_id(&activity["result"])?;
    let note = json!({"id":instrument_uri,"quoteAuthorization":stamp});
    let proof = quotes::Proof::requested(
        &note,
        &target,
        &crate::server::config().federation_test_origins,
    )
    .context("foreign quote stamp")?;
    if resolution.discover(ReferenceKind::QuoteAuthorization) && resolution.authorization.is_none()
    {
        return Err(Missing::remote(stamp, ReferenceKind::QuoteAuthorization)
            .context("invalid quote stamp")?
            .into());
    }
    ensure!(
        resolution
            .authorization
            .is_some_and(|doc| proof.matches(doc)),
        "invalid quote stamp binding"
    );
    diesel::update(requests::table.find(quote))
        .set((
            requests::state.eq("accepted"),
            requests::approval_uri.eq(stamp),
        ))
        .execute(conn)
        .await?;
    outgoing::enqueue_edited(conn, quote, chrono::Utc::now())
        .await
        .map_err(|_| Retryable)?;
    Ok(())
}

async fn deny(
    conn: &mut AsyncPgConnection,
    quote: &str,
    original: &str,
    author: &str,
) -> anyhow::Result<()> {
    diesel::update(requests::table.find(quote))
        .set(requests::state.eq("denied"))
        .execute(conn)
        .await?;
    // Keep the writer's own words, but retire the edge from reads, grants and all
    // later Note serializations. Never rewrite a writer's text on a remote actor's behalf.
    let version = diesel::update(
        notes::table
            .find(quote)
            .filter(notes::deleted_at.is_null())
            .filter(notes::renote_of.eq(original)),
    )
    .set((
        notes::renote_of.eq(None::<&str>),
        notes::version.eq(notes::version + 1),
    ))
    .returning(notes::version)
    .get_result::<i64>(conn)
    .await
    .optional()?;
    if let Some(version) = version {
        notifications::write::retract_share_notice(conn, quote, author, false, original)
            .await
            .map_err(|_| Retryable)?;
        outbox::ensure_outbox_budget(conn)
            .await
            .map_err(|_| Retryable)?;
        outbox::emit_event(
            conn,
            "note.updated",
            quote,
            version,
            json!({"note_id":quote}),
        )
        .await
        .map_err(|_| Retryable)?;
        outgoing::enqueue_edited(conn, quote, chrono::Utc::now())
            .await
            .map_err(|_| Retryable)?;
    }
    Ok(())
}

pub(super) async fn withdraw(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    stamp: &str,
) -> anyhow::Result<bool> {
    #[derive(Queryable)]
    struct QuoteRequest {
        quote_id: String,
        target_id: String,
        state: String,
    }
    let row = requests::table
        .filter(requests::issuer_id.eq(&actor.account_id))
        .filter(requests::approval_uri.eq(stamp))
        .select((requests::quote_id, requests::target_id, requests::state))
        .for_update()
        .first::<QuoteRequest>(conn)
        .await
        .optional()?;
    let Some(request) = row else {
        return Ok(false);
    };
    if request.state == "accepted" {
        let author = notes::table
            .find(&request.quote_id)
            .select(notes::author_id)
            .first::<String>(conn)
            .await?;
        deny(conn, &request.quote_id, &request.target_id, &author).await?;
    }
    Ok(true)
}

// Recheck both identities, their current personal inbox, and live grant/request
// at send time; a queued Accept or QuoteRequest isn't itself permission.
pub(super) async fn may_deliver(
    conn: &mut AsyncPgConnection,
    sender: &str,
    inbox: &str,
    activity: &Value,
) -> anyhow::Result<bool> {
    let request = if activity["type"] == "QuoteRequest" {
        activity
    } else {
        &activity["object"]
    };
    let original = object_id(&request["object"])?;
    let Some(original_id) = identity::resolve_note(conn, original).await? else {
        return Ok(false);
    };
    let instrument = object_id(&request["instrument"])?;
    let requesting = activity["type"] == "QuoteRequest";
    let peer_uri = if requesting {
        activity["to"][0].as_str()
    } else {
        request["actor"].as_str()
    }
    .context("missing quote peer")?;
    let peer = actors::table
        .inner_join(accounts::table)
        .filter(actors::actor_uri.eq(peer_uri))
        .filter(actors::inbox_uri.eq(inbox))
        .filter(not(accounts::is_suspended))
        .filter(federation_contact_allowed(accounts::host, true))
        .select(actors::account_id)
        .first::<String>(conn)
        .await
        .optional()?;
    let Some(peer) = peer else { return Ok(false) };
    let quoter = if requesting { sender } else { &peer };
    let Some(target) = quotes::target(conn, &original_id, quoter).await? else {
        return Ok(false);
    };
    if requesting {
        if target.author != peer || !target.permits_local_author(conn, sender).await? {
            return Ok(false);
        }
        let Some(id) = identity::resolve_note(conn, instrument).await? else {
            return Ok(false);
        };
        let pending = requests::table
            .find(&id)
            .filter(requests::target_id.eq(&original_id))
            .filter(requests::issuer_id.eq(peer))
            .filter(requests::state.eq("pending"));
        let live = notes::table
            .find(&id)
            .filter(notes::author_id.eq(sender))
            .filter(notes::local_author.eq(true))
            .filter(notes::deleted_at.is_null())
            .filter(notes::visibility.eq_any(["public", "home"]))
            .filter(not(notes::pure_renote))
            .filter(notes::renote_of.eq(&original_id));
        return Ok(
            diesel::select(diesel::dsl::exists(pending).and(diesel::dsl::exists(live)))
                .get_result(conn)
                .await?,
        );
    }
    if target.author != sender {
        return Ok(false);
    }
    if activity["type"] == "Reject" {
        return Ok(!target.permits(&peer, peer_uri));
    }
    let Some(quote) = identity::resolve_note(conn, instrument).await? else {
        return Ok(false);
    };
    Ok(quotes::read_authorization(conn, &quote)
        .await?
        .is_some_and(|proof| {
            proof["id"] == activity["result"]
                && proof["interactionTarget"] == original
                && proof["attributedTo"] == activity["actor"]
                && proof["interactingObject"] == instrument
        }))
}

#[cfg(test)]
mod tests;
