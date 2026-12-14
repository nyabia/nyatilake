use super::{
    actor::{self, FederatedActor},
    db,
    fetch::FetchBudget,
    identity, inbox,
    instance::InstanceActor,
    policy, public,
    reference::{self, Fetched, Missing, ReferenceKind, Resolution},
    signature,
};
use crate::server::{
    auth, profile_pins as pins,
    schema::{
        accounts, federation_actors, federation_featured as featured, federation_objects,
        federation_receipts as receipts, notes,
    },
};
use anyhow::{ensure, Context};
use diesel::{
    dsl::{exists, not},
    prelude::*,
    upsert::excluded,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::{OriginalUri, Path},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use reqwest_middleware::ClientWithMiddleware;
use serde_json::{json, Value};
use url::Url;
use uuid::Uuid;

diesel::define_sql_function! { fn clock_timestamp() -> diesel::sql_types::Timestamptz; }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Fence(Option<String>);

pub(super) fn uri(actor: &str) -> String {
    format!("{actor}/collections/featured")
}

pub(super) fn advertise(person: &mut Value, actor: &str) {
    person["@context"].as_array_mut().expect("local actor context is an array")
        .push(json!({"toot":"http://joinmastodon.org/ns#", "featured":{"@id":"toot:featured", "@type":"@id"}}));
    person["featured"] = json!(uri(actor));
}

pub(in crate::server) async fn collection(
    Path(account): Path<String>,
    method: Method,
    OriginalUri(path): OriginalUri,
    headers: HeaderMap,
) -> Response {
    collection_response(serve(&account, &headers, &method, &path).await)
}

pub(in crate::server) async fn legacy_collection(
    Path(id): Path<String>,
    method: Method,
    OriginalUri(path): OriginalUri,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let (account, _) = identity::imported_user(&mut conn, &id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .ok_or(StatusCode::NOT_FOUND)?;
        drop(conn);
        serve(&account, &headers, &method, &path).await
    }
    .await;
    collection_response(result)
}

fn collection_response(result: Result<Response, StatusCode>) -> Response {
    let mut response = result.unwrap_or_else(StatusCode::into_response);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

async fn serve(
    account: &str,
    headers: &HeaderMap,
    method: &Method,
    path: &Uri,
) -> Result<Response, StatusCode> {
    let viewer = auth::current_user_from_headers(headers)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let viewer = viewer.as_ref().map_or("", |user| user.id.as_str());
    let mut conn = db::connection()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let owner = accounts::table
        .find(account)
        .filter(accounts::host.is_null())
        .filter(not(accounts::is_suspended))
        .filter(not(super::outgoing::blocked_by_either(viewer)));
    let active = diesel::select(exists(owner))
        .get_result::<bool>(&mut conn)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !active
        || signed_viewer_blocked(&mut conn, account, headers, method, path)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        return Err(StatusCode::NOT_FOUND);
    }

    let actor = identity::actor(&mut conn, account)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<_> = pins::local_object_ids(&mut conn, account)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .into_iter()
        .map(|(id, old)| identity::note_uri(&id, old.as_deref()))
        .collect();
    Ok(public::response(json!({
        "@context":"https://www.w3.org/ns/activitystreams",
        "id":uri(&actor.uri), "type":"OrderedCollection", "totalItems":items.len(), "orderedItems":items,
    })))
}

async fn signed_viewer_blocked(
    conn: &mut AsyncPgConnection,
    owner: &str,
    headers: &HeaderMap,
    method: &Method,
    path: &Uri,
) -> QueryResult<bool> {
    if !headers.contains_key("signature") {
        return Ok(false);
    }
    let Ok(signed) = signature::prepare_public_get(headers, method, path) else {
        return Ok(false);
    };
    if let Ok(key) = Url::parse(signed.key_id()) {
        if key.host_str().is_some() && !policy::allowed(conn, &key, false).await? {
            return Ok(true);
        }
    }

    let key = federation_actors::table
        .inner_join(accounts::table)
        .filter(federation_actors::public_key_id.eq(signed.key_id()))
        .filter(accounts::is_suspended.or(super::outgoing::blocked_by_either(owner)))
        .filter(federation_actors::public_key.is_not_null())
        .select(federation_actors::public_key.assume_not_null())
        .first::<String>(conn)
        .await
        .optional()?;
    // This is a public collection. Check known signers but never fetch a
    // requester-supplied key or grant access based on an unverified claim.
    Ok(key.is_some_and(|key| signature::verify(&signed, signed.key_id(), &key).is_ok()))
}

fn id(value: &Value) -> Option<&str> {
    value.as_str().or_else(|| value["id"].as_str())
}

fn owned_url(value: &str, actor: &Url) -> Option<Url> {
    if value.len() > 2048 {
        return None;
    }
    let url = Url::parse(value).ok()?;
    (url.as_str() == value
        && url.origin() == actor.origin()
        && matches!(url.scheme(), "https" | "http")
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn advertised(raw: &Value, actor: &Url) -> Option<Url> {
    if raw["suspended"] == true {
        return None;
    }
    owned_url(id(&raw["featured"])?, actor).filter(|url| url != actor)
}

pub(super) async fn remember(
    conn: &mut AsyncPgConnection,
    account: &str,
    raw: &Value,
    actor: &Url,
) -> anyhow::Result<()> {
    let Some(collection) = advertised(raw, actor) else {
        let removed = diesel::delete(featured::table.find(account))
            .execute(conn)
            .await?;
        if removed > 0 && pins::clear(conn, account).await? > 0 {
            changed(conn, account).await?;
        }
        return Ok(());
    };

    let upsert = diesel::insert_into(featured::table)
        .values((
            featured::account_id.eq(account),
            featured::collection_uri.eq(collection.as_str()),
            featured::revision.eq(revision()),
        ))
        .on_conflict(featured::account_id)
        .do_update()
        .set((
            featured::collection_uri.eq(excluded(featured::collection_uri)),
            featured::revision.eq(excluded(featured::revision)),
            featured::initialized.eq(false),
            featured::next_attempt_at.eq(diesel::dsl::now),
        ));
    let updated = diesel::query_dsl::methods::FilterDsl::filter(
        upsert,
        featured::collection_uri.ne(excluded(featured::collection_uri)),
    )
    .execute(conn)
    .await?;
    if updated > 0 && pins::clear(conn, account).await? > 0 {
        changed(conn, account).await?;
    }
    Ok(())
}

fn revision() -> String {
    Uuid::now_v7().to_string()
}

async fn changed(conn: &mut AsyncPgConnection, account: &str) -> anyhow::Result<()> {
    pins::changed(conn, account, None)
        .await
        .map_err(|_| inbox::Retryable)?;
    Ok(())
}

async fn removal_fence(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    object: &str,
) -> QueryResult<Fence> {
    let latest = receipts::table
        .filter(receipts::actor_id.eq(&actor.account_id))
        .filter(receipts::featured_removed_object.eq(object))
        .order_by((receipts::received_at.desc(), receipts::activity_uri.desc()))
        .select(receipts::activity_uri)
        .first::<String>(conn)
        .await
        .optional()?;
    Ok(Fence(latest))
}

pub(super) async fn change(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    object: &str,
    activity_id: &str,
    resolution: Resolution<'_>,
) -> anyhow::Result<()> {
    let expected = featured::table
        .find(&actor.account_id)
        .select(featured::collection_uri)
        .first::<String>(conn)
        .await
        .optional()?;
    ensure!(
        expected
            .as_deref()
            .zip(id(&activity["target"]))
            .is_some_and(|(a, b)| a == b),
        "unknown featured collection"
    );
    let object = owned_url(object, &actor.uri).context("invalid featured note origin")?;
    let add = activity["type"] == "Add";
    if let Some(fence) = resolution
        .notes
        .iter()
        .find_map(|note| note.featured_fence.as_ref())
    {
        // An uncached Add that crosses a newer Remove must not put the post back.
        if *fence != removal_fence(conn, actor, object.as_str()).await? {
            return Ok(());
        }
    }
    let row = federation_objects::table
        .inner_join(notes::table)
        .filter(federation_objects::object_uri.eq(object.as_str()))
        .select((
            federation_objects::actor_id,
            notes::author_id,
            notes::id,
            pins::eligible(),
        ))
        .first::<(String, String, String, bool)>(conn)
        .await
        .optional()?;
    let note = match row {
        Some((owner, author, note, eligible)) => {
            ensure!(
                owner == actor.account_id && author == actor.account_id,
                "foreign featured note"
            );
            ensure!(!add || eligible, "featured note not publicly readable");
            Some(note)
        }
        None if add && resolution.discover(ReferenceKind::FeaturedPost) => {
            let fence = removal_fence(conn, actor, object.as_str()).await?;
            return Err(
                Missing::remote(object.as_str(), ReferenceKind::FeaturedPost)
                    .context("unknown featured note")?
                    .with_featured_fence(fence)
                    .into(),
            );
        }
        None if add => anyhow::bail!("unknown featured note"),
        None => None,
    };
    if !add {
        diesel::update(receipts::table.find(activity_id))
            .set((
                receipts::featured_removed_object.eq(object.as_str()),
                receipts::received_at.eq(clock_timestamp()),
            ))
            .execute(conn)
            .await?;
    }

    // A valid Remove for a not-yet-cached note must also win over any in-flight snapshot.
    diesel::update(featured::table.find(&actor.account_id))
        .set(featured::revision.eq(revision()))
        .execute(conn)
        .await?;
    let Some(note) = note else {
        return Ok(());
    };
    let mut ordered = pins::ordered_ids(conn, &actor.account_id).await?;
    match (add, ordered.iter().position(|id| id == &note)) {
        (true, None) => {
            ordered.insert(0, note);
            ordered.truncate(pins::LIMIT);
        }
        (false, Some(index)) => {
            ordered.remove(index);
        }
        _ => return Ok(()),
    }
    pins::replace(conn, &actor.account_id, &ordered).await?;
    changed(conn, &actor.account_id).await
}

fn items(document: &Value) -> anyhow::Result<&[Value]> {
    if let Some(items) = document["orderedItems"].as_array() {
        return Ok(items);
    }
    ensure!(
        document["orderedItems"].is_null() && document["totalItems"].as_u64() == Some(0),
        "invalid featured order"
    );
    Ok(&[])
}

fn references(items: &[Value], actor: &Url, collection: &Url) -> Vec<Url> {
    let mut urls = Vec::new();
    for entry in items.iter().take(4 * pins::LIMIT) {
        if let Some(url) = id(entry).and_then(|value| owned_url(value, actor)) {
            if &url != actor && &url != collection && !urls.contains(&url) {
                urls.push(url);
                if urls.len() == pins::LIMIT {
                    break;
                }
            }
        }
    }
    urls
}

async fn collect(
    client: &ClientWithMiddleware,
    budget: &mut FetchBudget,
    signer: &InstanceActor,
    actor: &Url,
    collection: &Url,
) -> anyhow::Result<(usize, Vec<Url>)> {
    let document = budget
        .canonical_featured(client, collection, 1, signer)
        .await?;
    ensure!(
        document["type"] == "OrderedCollection",
        "featured collection is not ordered"
    );
    ensure!(
        document["attributedTo"].is_null() || id(&document["attributedTo"]) == Some(actor.as_str()),
        "foreign featured collection"
    );
    let first = document.get("first").filter(|first| !first.is_null());
    if let Some(first) = first.filter(|_| {
        document["orderedItems"].is_null() && document["totalItems"].as_u64() != Some(0)
    }) {
        let page = if first["type"] == "OrderedCollectionPage" && first["orderedItems"].is_array() {
            ensure!(
                first["id"].is_null()
                    || id(first)
                        .and_then(|value| owned_url(value, actor))
                        .is_some(),
                "invalid featured page URI"
            );
            None
        } else {
            let page = id(first)
                .and_then(|value| owned_url(value, actor))
                .context("invalid featured page URI")?;
            Some(budget.canonical_featured(client, &page, 2, signer).await?)
        };
        let page = page.as_ref().unwrap_or(first);
        ensure!(
            page["type"] == "OrderedCollectionPage"
                && id(&page["partOf"]) == Some(collection.as_str()),
            "unrelated featured page"
        );
        return Ok((2, references(items(page)?, actor, collection)));
    }
    Ok((1, references(items(&document)?, actor, collection)))
}

pub(super) async fn refresh(
    raw: &Value,
    actor: &FederatedActor,
    force: bool,
    client: &ClientWithMiddleware,
    budget: &mut FetchBudget,
    signer: &InstanceActor,
) -> anyhow::Result<()> {
    let Some(collection) = advertised(raw, &actor.uri) else {
        return Ok(());
    };
    let version = revision();
    if !start(actor, &collection, force, &version).await? {
        return Ok(());
    }
    let (depth, refs) = collect(client, budget, signer, &actor.uri, &collection).await?;
    let known = cached_notes(&actor.account_id, &refs).await?;

    let mut fetched = Vec::new();
    let mut complete = true;
    for object in &refs {
        if known.iter().any(|uri| uri.as_str() == object.as_str()) {
            continue;
        }
        match budget
            .canonical_featured(client, object, depth + 1, signer)
            .await
        {
            Ok(value)
                if reference::public_owner(&value, object, ReferenceKind::FeaturedPost)
                    .is_ok_and(|owner| owner == actor.uri) =>
            {
                fetched.push(Fetched {
                    kind: ReferenceKind::FeaturedPost,
                    object: value,
                    owner: actor.uri.clone(),
                    person: None,
                    featured_fence: None,
                });
            }
            Err(error) if inbox::is_retryable(&error) => complete = false,
            _ => {}
        }
    }
    commit(actor, &version, &refs, &fetched, complete).await
}

async fn start(
    actor: &FederatedActor,
    collection: &Url,
    force: bool,
    version: &str,
) -> anyhow::Result<bool> {
    let mut conn = db::connection().await.map_err(|_| inbox::Retryable)?;
    let target = featured::table
        .find(&actor.account_id)
        .filter(featured::collection_uri.eq(collection.as_str()))
        .filter(exists(
            accounts::table
                .find(&actor.account_id)
                .filter(not(accounts::is_suspended)),
        ))
        .filter(
            featured::initialized
                .eq(false)
                .and(featured::next_attempt_at.le(diesel::dsl::now))
                .or(force.into_sql::<diesel::sql_types::Bool>()),
        );
    // Claim a generation before fetching; a new snapshot or a signed delta invalidates it.
    let touched = diesel::update(target)
        .set((
            featured::revision.eq(version),
            featured::next_attempt_at.eq(chrono::Utc::now() + chrono::Duration::minutes(5)),
        ))
        .execute(&mut conn)
        .await?;
    Ok(touched != 0)
}

async fn cached_notes(account: &str, refs: &[Url]) -> anyhow::Result<Vec<String>> {
    if refs.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = db::connection().await.map_err(|_| inbox::Retryable)?;
    Ok(federation_objects::table
        .filter(federation_objects::actor_id.eq(account))
        .filter(federation_objects::object_uri.eq_any(refs.iter().map(Url::as_str)))
        .select(federation_objects::object_uri)
        .load::<String>(&mut conn)
        .await?)
}

async fn commit(
    actor: &FederatedActor,
    version: &str,
    refs: &[Url],
    fetched: &[Fetched],
    complete: bool,
) -> anyhow::Result<()> {
    let mut conn = db::connection().await.map_err(|_| inbox::Retryable)?;
    (*conn)
        .transaction::<_, anyhow::Error, _>(async |conn| {
            commit_in(conn, actor, version, refs, fetched, complete).await
        })
        .await
}

async fn commit_in(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    version: &str,
    refs: &[Url],
    fetched: &[Fetched],
    complete: bool,
) -> anyhow::Result<()> {
    actor::lock_person(conn, actor.uri.as_str()).await?;
    if !policy::allowed(conn, &actor.uri, false).await? {
        return Ok(());
    }
    let active = diesel::update(
        featured::table
            .find(&actor.account_id)
            .filter(featured::revision.eq(version))
            .filter(exists(
                accounts::table
                    .find(&actor.account_id)
                    .filter(not(accounts::is_suspended)),
            )),
    )
    .set(featured::initialized.eq(complete))
    .execute(conn)
    .await?;
    if active == 0 {
        return Ok(());
    }

    let resolution = Resolution {
        notes: fetched,
        ..Default::default()
    };
    if !fetched.is_empty() {
        reference::lock_objects(conn, &Value::Null, resolution).await?;
        for note in fetched {
            let result = conn
                .transaction::<_, anyhow::Error, _>(async |conn| {
                    reference::store(conn, actor, note).await
                })
                .await;
            if let Err(error) = result {
                if inbox::is_retryable(&error) {
                    return Err(error);
                }
            }
        }
        reference::attach_waiting(conn, &Value::Null, resolution).await?;
    }
    apply_order(conn, &actor.account_id, refs).await
}

async fn apply_order(
    conn: &mut AsyncPgConnection,
    account: &str,
    refs: &[Url],
) -> anyhow::Result<()> {
    let mut available = if refs.is_empty() {
        Vec::new()
    } else {
        federation_objects::table
            .inner_join(notes::table)
            .filter(federation_objects::actor_id.eq(account))
            .filter(notes::author_id.eq(account))
            .filter(federation_objects::object_uri.eq_any(refs.iter().map(Url::as_str)))
            .filter(pins::eligible())
            .select((federation_objects::object_uri, notes::id))
            .load::<(String, String)>(conn)
            .await?
    };
    let ordered = refs
        .iter()
        .filter_map(|uri| {
            let index = available.iter().position(|(id, _)| id == uri.as_str())?;
            Some(available.swap_remove(index).1)
        })
        .collect::<Vec<_>>();
    if pins::ordered_ids(conn, account).await? != ordered {
        pins::replace(conn, account, &ordered).await?;
        changed(conn, account).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
