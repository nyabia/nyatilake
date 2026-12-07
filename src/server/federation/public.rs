use super::{db, identity, origin};
use crate::server::sql::federation_has_rule;
use crate::server::{
    posts::thread,
    schema::{accounts, follows, notes},
};
use diesel::{dsl::not, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::{Path, Query},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

pub(super) fn response(value: Value) -> Response {
    (
        [(header::CONTENT_TYPE, "application/activity+json")],
        Json(value),
    )
        .into_response()
}
#[derive(Queryable)]
struct Note {
    id: String,
    deleted_at: Option<chrono::DateTime<chrono::Utc>>,
    renote_of: Option<String>,
    pure_renote: bool,
    misskey_id: Option<String>,
    author_id: String,
    text: String,
    is_mfm: bool,
    cw: Option<String>,
    visibility: String,
    allow_quotes: bool,
    reply_to: Option<String>,
    reply_recipient_ids: Option<Vec<String>>,
    created_at: chrono::DateTime<chrono::Utc>,
}
async fn public_object_uri(
    conn: &mut diesel_async::AsyncPgConnection,
    target: Option<&str>,
) -> Result<Option<String>, StatusCode> {
    let Some(id) = target else {
        return Ok(None);
    };
    use crate::server::schema::{accounts, notes};
    let available = diesel::select(diesel::dsl::exists(
        notes::table
            .inner_join(accounts::table)
            .filter(notes::id.eq(id))
            .filter(notes::visibility.eq_any(["public", "home"]))
            .filter(notes::deleted_at.is_null())
            .filter(accounts::is_suspended.eq(false))
            .filter(diesel::dsl::not(federation_has_rule(
                accounts::host,
                "blocked",
            ))),
    ))
    .get_result::<bool>(conn)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !available {
        return Ok(None);
    }
    identity::object_uri(conn, id)
        .await
        .map(Some)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn local_note(
    conn: &mut AsyncPgConnection,
    id: &str,
    web_path: bool,
) -> Result<Note, StatusCode> {
    let query = notes::table
        .inner_join(accounts::table)
        .filter(notes::visibility.eq_any(["public", "home"]))
        .filter(not(notes::reference_only))
        .filter(accounts::host.is_null())
        .filter(not(accounts::is_suspended))
        .into_boxed();
    let query = if web_path {
        query.filter(notes::id.eq_any(thread::note_ids_for_path(id)))
    } else {
        query.filter(notes::id.eq(id))
    };

    query
        .select((
            notes::id,
            notes::deleted_at,
            notes::renote_of,
            notes::pure_renote,
            notes::misskey_id,
            notes::author_id,
            notes::text,
            notes::is_mfm,
            notes::cw,
            notes::visibility,
            notes::allow_quotes,
            notes::reply_to,
            notes::reply_recipient_ids,
            notes::created_at,
        ))
        .get_result(conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)
}

/// A deleted, formerly public/local object remains identified by its own URI,
/// including when a redraft publishes a replacement. Never expose that link here.
fn tombstone(note: &Note, deleted_at: chrono::DateTime<chrono::Utc>) -> Value {
    json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": identity::note_uri(&note.id, note.misskey_id.as_deref()),
        "type": "Tombstone",
        "formerType": "Note",
        "deleted": deleted_at.to_rfc3339(),
    })
}

pub async fn note(Path(id): Path<String>) -> Response {
    serve_note(&id, false).await
}

pub(super) async fn web_note(id: &str) -> Response {
    serve_note(id, true).await
}

async fn render_note(conn: &mut AsyncPgConnection, n: &Note) -> Result<Value, StatusCode> {
    let id = &n.id;
    let (attachments, sensitive) = super::outgoing::attachments(conn, id, &n.visibility)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let context = super::context::note_context(
        json!({"misskey":"https://misskey-hub.net/ns#","_misskey_content":"misskey:_misskey_content"}),
        &attachments,
    );
    let reply = public_object_uri(conn, n.reply_to.as_deref()).await?;
    let public = "https://www.w3.org/ns/activitystreams#Public";
    let author = identity::actor(conn, &n.author_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .uri;
    let followers = format!("{author}/followers");
    let (to, cc) = if n.visibility == "public" {
        (vec![public.to_owned()], vec![followers])
    } else {
        (vec![followers], vec![public.to_owned()])
    };
    let document = n.is_mfm.then(|| nyatilake_mfm::parse(&n.text));
    let mut object = json!({"@context":context,
        "id":identity::note_uri(id, n.misskey_id.as_deref()),"type":"Note","attributedTo":author,"url":format!("{}/notes/{}",origin(),n.misskey_id.clone().unwrap_or_else(|| crate::models::note_id::note_path_id(id))),"published":n.created_at.to_rfc3339(),
        "to":to,"cc":cc,"summary":n.cw.as_deref().map(|s|if n.is_mfm { nyatilake_mfm::to_html(&nyatilake_mfm::parse(s)) } else { super::outgoing::html_text(s) }),
        "inReplyTo":reply,"attachment":attachments,"sensitive":sensitive});
    super::note_content::set(&mut object, &n.text, document.as_ref());
    let parent = n.reply_to.as_deref().filter(|_| reply.is_some());
    super::note_content::set_mentions(
        conn,
        &mut object,
        id,
        &n.author_id,
        parent,
        n.reply_recipient_ids
            .as_deref()
            .filter(|_| parent.is_some()),
        None,
    )
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if let Some((_, at)) = crate::server::posts::revisions::latest(conn, id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        object["updated"] = json!(at.to_rfc3339());
    }
    let mut history = crate::server::note_history::read(conn, std::slice::from_ref(id), None)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if let Some(history) = history.remove(id) {
        if let Some(title) = history.title {
            object["name"] = json!(title);
        }
        if let Some(poll) = history.poll {
            crate::server::polls::render(&mut object, poll);
        }
    }
    super::quotes::advertise(&mut object, &author, &n.visibility, n.allow_quotes);
    if !n.pure_renote {
        super::quotes::decorate(
            conn,
            id,
            &n.author_id,
            n.renote_of.as_deref(),
            &n.visibility,
            &mut object,
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    if let Some(document) = &document {
        super::super::emojis::add_note_tags(conn, document, &mut object)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    Ok(object)
}

async fn serve_note(id: &str, web_path: bool) -> Response {
    let result = async {
        let mut conn = db::connection()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let n = local_note(&mut conn, id, web_path).await?;
        if let Some(deleted_at) = n.deleted_at {
            return Ok((StatusCode::GONE, tombstone(&n, deleted_at)));
        }
        Ok::<_, StatusCode>((StatusCode::OK, render_note(&mut conn, &n).await?))
    }
    .await;
    let mut result = match result {
        Ok((status, value)) => (status, response(value)).into_response(),
        Err(error) => error.into_response(),
    };
    result.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    result
}
#[derive(Deserialize)]
pub struct Page {
    page: Option<bool>,
    before: Option<String>,
}
async fn local_exists(
    conn: &mut diesel_async::AsyncPgConnection,
    id: &str,
) -> Result<(), StatusCode> {
    accounts::table
        .filter(accounts::id.eq(id))
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .select(accounts::id)
        .first::<String>(conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(())
}
pub async fn followers(Path(id): Path<String>) -> Response {
    let result=async {
        let mut conn=db::connection().await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
        local_exists(&mut conn,&id).await?;
        use crate::server::schema::account_follow_policies as policy;
        let hidden = diesel::select(diesel::dsl::exists(policy::table.find(&id).filter(policy::public_followers.eq(false))))
            .get_result::<bool>(&mut conn).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
        if hidden { return Err(StatusCode::NOT_FOUND); }
        let count = follows::table
            .filter(follows::followee_id.eq(&id))
            .select(diesel::dsl::count_star())
            .first::<i64>(&mut conn)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok::<_,StatusCode>(json!({"@context":"https://www.w3.org/ns/activitystreams","id":format!("{}/followers",identity::actor(&mut conn, &id).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.uri),"type":"Collection","totalItems":count}))
    }.await;
    match result {
        Ok(v) => response(v),
        Err(e) => e.into_response(),
    }
}
pub async fn outbox(Path(id): Path<String>, Query(page): Query<Page>) -> Response {
    let result=async {
        let mut conn=db::connection().await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
        local_exists(&mut conn,&id).await?;
        let url=format!("{}/outbox",identity::actor(&mut conn, &id).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.uri);
        if page.page!=Some(true) {
            let count = notes::table
                .filter(notes::author_id.eq(&id))
                .filter(notes::visibility.eq("public"))
                .filter(notes::deleted_at.is_null())
                .select(diesel::dsl::count_star())
                .first::<i64>(&mut conn)
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            return Ok(json!({"@context":"https://www.w3.org/ns/activitystreams","id":url,"type":"OrderedCollection","totalItems":count,"first":format!("{url}?page=true")}));
        }
        if page.before.as_ref().is_some_and(|v|v.len()>64) {return Err(StatusCode::BAD_REQUEST)}
        #[derive(Queryable)]
        struct OutboxNote {
            id: String,
            misskey_id: Option<String>,
            pure_renote: bool,
        }
        let mut query = notes::table
            .filter(notes::author_id.eq(&id))
            .filter(notes::visibility.eq("public"))
            .filter(notes::deleted_at.is_null())
            .select((notes::id, notes::misskey_id, notes::pure_renote))
            .order(notes::id.desc())
            .limit(21)
            .into_boxed();
        if let Some(before) = &page.before {
            query = query.filter(notes::id.lt(before.as_str()));
        }
        let mut ids = query
            .load::<OutboxNote>(&mut conn)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let has_more=ids.len()>20; ids.truncate(20);
        let next=if has_more {ids.last().map(|v|format!("{url}?page=true&before={}",v.id))} else {None};
        let items:Vec<_>=ids.iter().map(|v|identity::activity_uri(&v.id, v.misskey_id.as_deref(), v.pure_renote)).collect();
        Ok::<_,StatusCode>(json!({"@context":"https://www.w3.org/ns/activitystreams","id":format!("{url}?page=true"),"type":"OrderedCollectionPage","partOf":url,"orderedItems":items,"next":next}))
    }.await;
    match result {
        Ok(v) => response(v),
        Err(e) => e.into_response(),
    }
}

/// Canonical Create activities expose only publicly retrievable local notes.
pub async fn announce_activity(Path(id): Path<String>) -> Response {
    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    use crate::server::schema::notes;
    match notes::table
        .find(&id)
        .filter(notes::pure_renote)
        .select(notes::id)
        .first::<String>(&mut conn)
        .await
        .optional()
    {
        Ok(Some(_)) => {
            drop(conn);
            create_activity(Path(id)).await
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub async fn create_activity(Path(id): Path<String>) -> Response {
    let result=async {
        let mut conn=db::connection().await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
        let note = local_note(&mut conn, &id, false).await?;
        if note.deleted_at.is_some() {
            return Err(StatusCode::NOT_FOUND);
        }

        if note.pure_renote {
            let author = identity::actor(&mut conn, &note.author_id).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?.uri;
            let followers = format!("{author}/followers");
            let public = "https://www.w3.org/ns/activitystreams#Public";
            let (to, cc) = if note.visibility == "public" { (vec![public.to_owned()], vec![followers]) } else { (vec![followers], vec![public.to_owned()]) };
            let object = public_object_uri(&mut conn,note.renote_of.as_deref()).await?.ok_or(StatusCode::NOT_FOUND)?;
            return Ok(json!({"@context":"https://www.w3.org/ns/activitystreams","id":identity::activity_uri(&id,note.misskey_id.as_deref(),true),"type":"Announce","actor":author,"to":to,"cc":cc,"object":object,"published":note.created_at.to_rfc3339()}));
        }
        let mut object = render_note(&mut conn, &note).await?;
        let context = object.as_object_mut().unwrap().remove("@context").unwrap();
        Ok::<_,StatusCode>(json!({"@context":context,"id":identity::create_uri(&id, note.misskey_id.as_deref()),"type":"Create","actor":object["attributedTo"],"to":object["to"],"cc":object["cc"],"object":object,"published":note.created_at.to_rfc3339()}))
    }.await;
    let mut result = match result {
        Ok(v) => response(v),
        Err(e) => e.into_response(),
    };
    result.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    result
}
