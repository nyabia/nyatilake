use super::{identity, origin};
use crate::server::{db, media, posts};
use anyhow::{ensure, Context};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use diesel::{
    prelude::*,
    sql_types::{Binary, Text},
};
use diesel_async::RunQueryDsl;
use dioxus::server::axum::{
    extract::{rejection::QueryRejection, Path, Query},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::Value;
use sha2::Sha256;

#[derive(QueryableByName)]
struct Grant {
    #[diesel(sql_type=Text)]
    account_id: String,
    #[diesel(sql_type=Binary)]
    secret: Vec<u8>,
}

impl Grant {
    fn proof(&self, media: &str) -> anyhow::Result<Vec<u8>> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret)?;
        mac.update(media.as_bytes());
        Ok(mac.finalize().into_bytes().to_vec())
    }

    fn verify_proof(&self, media: &str, supplied: &[u8]) -> anyhow::Result<()> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret)?;
        mac.update(media.as_bytes());
        Ok(mac.verify_slice(supplied)?)
    }
}

pub(super) async fn address(activity: &mut Value, author: &str, inbox: &str) -> anyhow::Result<()> {
    if !matches!(activity["type"].as_str(), Some("Create" | "Update")) {
        return Ok(());
    }
    let object = &mut activity["object"];
    let has_files = object["attachment"]
        .as_array()
        .is_some_and(|files| !files.is_empty());
    let public = ["to", "cc"]
        .iter()
        .filter_map(|k| object[*k].as_array())
        .flatten()
        .any(|a| a == "https://www.w3.org/ns/activitystreams#Public");
    if !has_files || public {
        return Ok(());
    }

    let mut conn = db::connection()
        .await
        .map_err(|_| anyhow::anyhow!("database unavailable"))?;
    let note = identity::resolve_note(
        &mut conn,
        object["id"].as_str().context("missing attachment owner")?,
    )
    .await?
    .context("unknown note")?;
    let grant=diesel::sql_query("INSERT INTO federation_media_grants(note_id,account_id)
        SELECT r.note_id,r.account_id FROM federation_object_recipients r JOIN notes n ON n.id=r.note_id
        JOIN federation_actors f ON f.account_id=r.account_id AND f.inbox_uri=r.inbox_uri
        JOIN accounts a ON a.id=r.account_id
        WHERE n.id=$1 AND n.author_id=$2 AND n.deleted_at IS NULL AND n.visibility IN ('followers','specified')
          AND r.inbox_uri=$3 AND NOT a.is_suspended AND federation_contact_allowed(a.host,true)
          AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id)))
          AND (EXISTS(SELECT FROM misskey_note_recipients g WHERE g.note_id=n.id AND g.account_id=a.id)
            OR n.visibility='followers' AND EXISTS(SELECT FROM follows WHERE follower_id=a.id AND followee_id=n.audience_id))
        ORDER BY r.account_id LIMIT 1
        ON CONFLICT(note_id,account_id) DO UPDATE SET note_id=EXCLUDED.note_id RETURNING account_id,secret")
        .bind::<Text,_>(&note).bind::<Text,_>(author).bind::<Text,_>(inbox).get_result::<Grant>(&mut conn).await?;

    let base = origin();
    for file in object["attachment"]
        .as_array_mut()
        .context("missing attachments")?
    {
        let id = identity::path_id(
            file["url"].as_str().context("missing attachment URL")?,
            &base,
            "/media/",
        )
        .context("unexpected attachment URL")?;
        let proof = URL_SAFE_NO_PAD.encode(grant.proof(id)?);
        let mut url = url::Url::parse(&format!("{base}/ap/media/{id}"))?;
        url.query_pairs_mut()
            .append_pair("recipient", &grant.account_id)
            .append_pair("proof", &proof);
        file["url"] = Value::String(url.into());
    }
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct Access {
    recipient: String,
    proof: String,
}

pub(crate) async fn serve(
    Path(id): Path<String>,
    query: Result<Query<Access>, QueryRejection>,
    headers: HeaderMap,
) -> Response {
    let result = match query {
        Ok(Query(access)) => read(&id, &access, &headers).await.ok(),
        Err(_) => None,
    };
    let mut response = result.unwrap_or_else(|| StatusCode::NOT_FOUND.into_response());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    response
}

async fn read(id: &str, access: &Access, headers: &HeaderMap) -> anyhow::Result<Response> {
    use crate::server::schema::media as files;
    ensure!(
        id.len() <= 128 && access.recipient.len() <= 128 && access.proof.len() == 43,
        "invalid media reference"
    );

    let proof = URL_SAFE_NO_PAD.decode(&access.proof)?;
    let mut conn = db::connection()
        .await
        .map_err(|_| anyhow::anyhow!("database unavailable"))?;
    let grant=diesel::sql_query("SELECT g.secret,g.account_id FROM media m JOIN notes n ON n.id=m.note_id
        JOIN federation_media_grants g ON g.note_id=n.id
        JOIN federation_object_recipients r ON r.note_id=g.note_id AND r.account_id=g.account_id
        JOIN accounts a ON a.id=g.account_id
        JOIN federation_actors f ON f.account_id=a.id AND f.inbox_uri=r.inbox_uri
        WHERE m.id=$1 AND g.account_id=$2 AND n.deleted_at IS NULL AND n.visibility IN ('followers','specified')
          AND NOT a.is_suspended AND federation_contact_allowed(a.host,true) AND m.owner_id=n.author_id")
        .bind::<Text,_>(id).bind::<Text,_>(&access.recipient).get_result::<Grant>(&mut conn).await?;

    grant
        .verify_proof(id, &proof)
        .context("invalid media reference")?;

    let row = files::table
        .find(id)
        .select(db::MediaRow::as_select())
        .first::<db::MediaRow>(&mut conn)
        .await?;
    let note = row.note_id.as_deref().context("detached media")?;
    ensure!(
        posts::can_view_note_with(&mut conn, Some(&grant.account_id), note)
            .await
            .map_err(|_| anyhow::anyhow!("database unavailable"))?,
        "access revoked"
    );
    drop(conn);
    media::stream(&row, headers)
        .await
        .map_err(|_| anyhow::anyhow!("media unavailable"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_proof_is_specific_to_its_file_and_recipient_secret() {
        let recipient = Grant {
            account_id: "one".into(),
            secret: vec![1; 32],
        };
        let other = Grant {
            account_id: "two".into(),
            secret: vec![2; 32],
        };
        let proof = recipient.proof("first").unwrap();
        assert_eq!(proof, recipient.proof("first").unwrap());
        assert_ne!(proof, recipient.proof("second").unwrap());
        assert_ne!(proof, other.proof("first").unwrap());
    }
}
