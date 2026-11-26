use super::{db, identity, origin};
use crate::server::schema::{accounts, follows, media, misskey_note_attachments, notes};
use crate::server::sql::federation_has_rule;
use diesel::{dsl::not, prelude::*};
use diesel_async::RunQueryDsl;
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
    renote_of: Option<String>,
    pure_renote: bool,
    misskey_id: Option<String>,
    author_id: String,
    text: String,
    is_mfm: bool,
    cw: Option<String>,
    visibility: String,
    reply_to: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
}
#[derive(Queryable)]
struct Attachment {
    sensitive: bool,
    id: String,
    mime_type: String,
    alt: String,
    storage_key: String,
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
            .filter(diesel::dsl::not(federation_has_rule(accounts::host, "blocked"))),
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

async fn local_note(conn: &mut diesel_async::AsyncPgConnection, id: &str) -> Result<Note, StatusCode> {
    notes::table
        .inner_join(accounts::table)
        .filter(notes::id.eq(id))
        .filter(notes::deleted_at.is_null())
        .filter(notes::visibility.eq_any(["public", "home"]))
        .filter(accounts::host.is_null())
        .filter(not(accounts::is_suspended))
        .select((
            notes::renote_of, notes::pure_renote, notes::misskey_id, notes::author_id, notes::text,
            notes::is_mfm, notes::cw, notes::visibility, notes::reply_to, notes::created_at,
        ))
        .get_result(conn)
        .await
        .optional()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)
}

pub async fn note(Path(id): Path<String>) -> Response {
    let result=async {
        let mut conn=db::connection().await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
        let n=local_note(&mut conn, &id).await?;
        let attachments = media::table
            .left_join(misskey_note_attachments::table.on(misskey_note_attachments::media_id.eq(media::id)))
            .filter(media::note_id.eq(&id))
            .order((misskey_note_attachments::position.nullable().asc().nulls_last(), media::id))
            .select((media::sensitive, media::id, media::mime_type, media::alt, media::storage_key))
            .load::<Attachment>(&mut conn)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let sensitive=attachments.iter().any(|a|a.sensitive);
        let attachments:Vec<_>=attachments.into_iter().map(|a|Ok(json!({"type":"Document","mediaType":a.mime_type,"url":super::ap_media_url(&a.id,&a.storage_key).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?,"name":a.alt,"sensitive":a.sensitive}))).collect::<Result<Vec<_>,StatusCode>>()?;
        let reply=public_object_uri(&mut conn, n.reply_to.as_deref()).await?;
        let public="https://www.w3.org/ns/activitystreams#Public";
        let author=identity::actor(&mut conn,&n.author_id).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.uri;
        let followers=format!("{author}/followers");
        let (to,cc)=if n.visibility=="public" {(vec![public.to_owned()],vec![followers])} else {(vec![followers],vec![public.to_owned()])};

        let document = n.is_mfm.then(|| nyatilake_mfm::parse(&n.text));
        let mut object = json!({"@context":["https://www.w3.org/ns/activitystreams",{"misskey":"https://misskey-hub.net/ns#","_misskey_content":"misskey:_misskey_content","_misskey_quote":"misskey:_misskey_quote","quoteUrl":"as:quoteUrl"}],
            "id":identity::note_uri(&id, n.misskey_id.as_deref()),"type":"Note","attributedTo":author,"url":format!("{}/notes/{}",origin(),n.misskey_id.clone().unwrap_or_else(|| crate::models::note_path_id(&id))),"published":n.created_at.to_rfc3339(),
            "to":to,"cc":cc,"summary":n.cw.map(|s|if n.is_mfm { nyatilake_mfm::to_html(&nyatilake_mfm::parse(&s)) } else { super::outgoing::html_text(&s) }),
            "inReplyTo":reply,"attachment":attachments,"sensitive":sensitive});
        super::note_content::set(&mut object, &n.text, document.as_ref());
        if let Some((_, at)) = crate::server::posts::revisions::latest(&mut conn, &id).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)? {
            object["updated"] = json!(at.to_rfc3339());
        }
        {
            let mut history=crate::server::note_history::read(&mut conn,std::slice::from_ref(&id),None)
                .await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
            if let Some(history)=history.remove(&id) {
                if let Some(title)=history.title {object["name"]=json!(title);}
                if let Some(poll)=history.poll {
                    crate::server::polls::render(&mut object,poll);
                }
            }
        }
        if !n.pure_renote {
            super::quotes::decorate(&mut conn, &id, &n.author_id, n.renote_of.as_deref(), &mut object).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        if let Some(document) = &document {
            super::super::emojis::add_note_tags(&mut conn, document, &mut object)
                .await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        Ok::<_,StatusCode>(object)
    }.await;
    match result {
        Ok(v) => response(v),
        Err(e) => e.into_response(),
    }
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
        let note=local_note(&mut conn, &id).await?;
        let author=identity::actor(&mut conn,&note.author_id).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.uri;
        let followers=format!("{author}/followers");
        let public="https://www.w3.org/ns/activitystreams#Public";
        let (to,cc)=if note.visibility=="public" {(vec![public.to_owned()],vec![followers])} else {(vec![followers],vec![public.to_owned()])};
        if note.pure_renote {
            let object = public_object_uri(&mut conn,note.renote_of.as_deref()).await?.ok_or(StatusCode::NOT_FOUND)?;
            return Ok(json!({"@context":"https://www.w3.org/ns/activitystreams","id":identity::activity_uri(&id,note.misskey_id.as_deref(),true),"type":"Announce","actor":author,"to":to,"cc":cc,"object":object,"published":note.created_at.to_rfc3339()}));
        }
        Ok::<_,StatusCode>(json!({"@context":"https://www.w3.org/ns/activitystreams","id":identity::create_uri(&id, note.misskey_id.as_deref()),"type":"Create","actor":author,"to":to,"cc":cc,"object":identity::note_uri(&id, note.misskey_id.as_deref())}))
    }.await;
    match result {
        Ok(v) => response(v),
        Err(e) => e.into_response(),
    }
}
