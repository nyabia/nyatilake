use super::{identity, origin};
use crate::server::media::row::MediaRow;
use crate::server::{
    db, media, note_access,
    schema::{
        accounts, blocks, federation_actors, federation_media_grants as grants,
        federation_object_recipients as recipients, follows, misskey_note_recipients, notes,
    },
    sql::federation_contact_allowed,
};
use anyhow::{ensure, Context};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use diesel::{
    dsl::{exists, not},
    prelude::*,
    upsert::excluded,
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

#[derive(Queryable)]
struct Grant {
    account_id: String,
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
    let blocked = blocks::table
        .filter(
            blocks::blocker_id
                .eq(accounts::id)
                .and(blocks::blocked_id.eq(author))
                .or(blocks::blocker_id
                    .eq(author)
                    .and(blocks::blocked_id.eq(accounts::id))),
        )
        .select(blocks::blocker_id);
    let specified = misskey_note_recipients::table
        .filter(misskey_note_recipients::note_id.eq(notes::id))
        .filter(misskey_note_recipients::account_id.eq(accounts::id))
        .select(misskey_note_recipients::account_id);
    let follower = follows::table
        .filter(follows::follower_id.eq(accounts::id))
        .filter(follows::followee_id.eq(notes::audience_id))
        .select(follows::follower_id);
    let eligible = recipients::table
        .inner_join(notes::table)
        .inner_join(
            federation_actors::table.on(federation_actors::account_id
                .eq(recipients::account_id)
                .and(federation_actors::inbox_uri.eq(recipients::inbox_uri))),
        )
        .inner_join(accounts::table.on(accounts::id.eq(recipients::account_id)))
        .filter(notes::id.eq(&note))
        .filter(notes::author_id.eq(author))
        .filter(notes::deleted_at.is_null())
        .filter(notes::visibility.eq_any(["followers", "specified"]))
        .filter(recipients::inbox_uri.eq(inbox))
        .filter(not(accounts::is_suspended))
        .filter(federation_contact_allowed(accounts::host, true))
        .filter(not(exists(blocked)))
        .filter(exists(specified).or(notes::visibility.eq("followers").and(exists(follower))))
        .order(recipients::account_id)
        .limit(1)
        .select((recipients::note_id, recipients::account_id));
    let grant = diesel::insert_into(grants::table)
        .values(eligible)
        .into_columns((grants::note_id, grants::account_id))
        .on_conflict((grants::note_id, grants::account_id))
        .do_update()
        .set(grants::note_id.eq(excluded(grants::note_id)))
        .returning((grants::account_id, grants::secret))
        .get_result::<Grant>(&mut conn)
        .await?;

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
    let grant = files::table
        .inner_join(notes::table)
        .inner_join(grants::table.on(grants::note_id.eq(notes::id)))
        .inner_join(
            recipients::table.on(recipients::note_id
                .eq(grants::note_id)
                .and(recipients::account_id.eq(grants::account_id))),
        )
        .inner_join(accounts::table.on(accounts::id.eq(grants::account_id)))
        .inner_join(
            federation_actors::table.on(federation_actors::account_id
                .eq(accounts::id)
                .and(federation_actors::inbox_uri.eq(recipients::inbox_uri))),
        )
        .filter(files::id.eq(id))
        .filter(grants::account_id.eq(&access.recipient))
        .filter(notes::deleted_at.is_null())
        .filter(notes::visibility.eq_any(["followers", "specified"]))
        .filter(not(accounts::is_suspended))
        .filter(federation_contact_allowed(accounts::host, true))
        .filter(files::owner_id.eq(notes::author_id))
        .select((grants::account_id, grants::secret))
        .get_result::<Grant>(&mut conn)
        .await?;

    grant
        .verify_proof(id, &proof)
        .context("invalid media reference")?;

    let row = files::table
        .find(id)
        .select(MediaRow::as_select())
        .first::<MediaRow>(&mut conn)
        .await?;
    let note = row.note_id.as_deref().context("detached media")?;
    ensure!(
        note_access::can_view_note_with(&mut conn, Some(&grant.account_id), note)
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

    #[tokio::test]
    #[ignore = "requires a disposable NYATILAKE_TEST_DATABASE_URL"]
    async fn private_grants_are_issued_only_for_the_authorized_inbox() {
        use clap::Parser;

        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        db::init_pool(&url, 2).await.unwrap();
        let mut conn = db::connection().await.unwrap();
        // `address` uses its own connection, so the fixture rows must be committed.
        diesel::insert_into(accounts::table)
            .values([
                (
                    accounts::id.eq("grant_sender"),
                    accounts::username.eq("grant_sender"),
                    accounts::display_name.eq("Sender"),
                    accounts::password_hash.eq("!"),
                    accounts::host.eq(Option::<String>::None),
                ),
                (
                    accounts::id.eq("grant_reader"),
                    accounts::username.eq("grant_reader"),
                    accounts::display_name.eq("Reader"),
                    accounts::password_hash.eq("!"),
                    accounts::host.eq(Some("peer.example".to_owned())),
                ),
                (
                    accounts::id.eq("grant_outside"),
                    accounts::username.eq("grant_outside"),
                    accounts::display_name.eq("Outside"),
                    accounts::password_hash.eq("!"),
                    accounts::host.eq(Some("peer.example".to_owned())),
                ),
            ])
            .execute(&mut *conn)
            .await
            .unwrap();
        diesel::insert_into(federation_actors::table)
            .values([
                (
                    federation_actors::account_id.eq("grant_reader"),
                    federation_actors::actor_uri.eq("https://peer.example/reader"),
                    federation_actors::inbox_uri.eq("https://peer.example/reader/inbox"),
                    federation_actors::public_key_id.eq("unused"),
                    federation_actors::public_key.eq("unused"),
                    federation_actors::raw_json.eq(serde_json::json!({})),
                ),
                (
                    federation_actors::account_id.eq("grant_outside"),
                    federation_actors::actor_uri.eq("https://peer.example/outside"),
                    federation_actors::inbox_uri.eq("https://peer.example/outside/inbox"),
                    federation_actors::public_key_id.eq("unused"),
                    federation_actors::public_key.eq("unused"),
                    federation_actors::raw_json.eq(serde_json::json!({})),
                ),
            ])
            .execute(&mut *conn)
            .await
            .unwrap();
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq("grant_note"),
                notes::author_id.eq("grant_sender"),
                notes::audience_id.eq("grant_sender"),
                notes::text.eq(""),
                notes::visibility.eq("specified"),
                notes::request_id.eq("grant_note"),
                notes::local_author.eq(true),
            ))
            .execute(&mut *conn)
            .await
            .unwrap();
        diesel::insert_into(misskey_note_recipients::table)
            .values((
                misskey_note_recipients::note_id.eq("grant_note"),
                misskey_note_recipients::account_id.eq("grant_reader"),
            ))
            .execute(&mut *conn)
            .await
            .unwrap();
        diesel::insert_into(recipients::table)
            .values([
                (
                    recipients::note_id.eq("grant_note"),
                    recipients::account_id.eq("grant_reader"),
                    recipients::inbox_uri.eq("https://peer.example/reader/inbox"),
                ),
                (
                    recipients::note_id.eq("grant_note"),
                    recipients::account_id.eq("grant_outside"),
                    recipients::inbox_uri.eq("https://peer.example/outside/inbox"),
                ),
            ])
            .execute(&mut *conn)
            .await
            .unwrap();

        let base = origin();
        let activity = serde_json::json!({"type":"Create","object":{
            "id":format!("{base}/ap/notes/grant_note"),
            "attachment":[{"url":format!("{base}/media/grant_file"),"blurhash":"000000","sensitive":true}]
        }});
        let grants = grants::table.filter(grants::note_id.eq("grant_note"));
        let mut wrong = activity.clone();
        let err = address(
            &mut wrong,
            "grant_sender",
            "https://peer.example/outside/inbox",
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref(),
            Some(diesel::result::Error::NotFound)
        ));
        assert_eq!(wrong, activity);
        assert_eq!(
            grants.count().get_result::<i64>(&mut conn).await.unwrap(),
            0
        );

        let mut authorized = activity.clone();
        address(
            &mut authorized,
            "grant_sender",
            "https://peer.example/reader/inbox",
        )
        .await
        .unwrap();
        let link = url::Url::parse(
            authorized["object"]["attachment"][0]["url"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(link.path(), "/ap/media/grant_file");
        assert_eq!(authorized["object"]["attachment"][0]["blurhash"], "000000");
        assert_eq!(authorized["object"]["attachment"][0]["sensitive"], true);
        let stored = grants
            .select((grants::account_id, grants::secret))
            .get_result::<Grant>(&mut conn)
            .await
            .unwrap();
        assert_eq!(stored.account_id, "grant_reader");
        let params = link
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(params["recipient"], "grant_reader");
        let proof = URL_SAFE_NO_PAD.decode(params["proof"].as_bytes()).unwrap();
        stored.verify_proof("grant_file", &proof).unwrap();

        let mut retry = activity;
        address(
            &mut retry,
            "grant_sender",
            "https://peer.example/reader/inbox",
        )
        .await
        .unwrap();
        assert_eq!(retry, authorized);
        assert_eq!(
            grants.count().get_result::<i64>(&mut conn).await.unwrap(),
            1
        );
    }
}
