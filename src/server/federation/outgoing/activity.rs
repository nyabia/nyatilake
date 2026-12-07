use super::super::{ap_media_url, context, note_content, quotes};
use super::{
    audience::Recipient, blocked_by_either, html_text, identity, internal, origin, NoteChange,
    OutNote,
};
use crate::models::media_blurhash::valid_media_blurhash;
use crate::server::{
    auth, emojis, note_history, polls,
    schema::{accounts, media, misskey_note_attachments, misskey_note_recipients, notes},
};
use diesel::{dsl::not, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::{json, Value};
use uuid::Uuid;

async fn followers_uri(
    conn: &mut AsyncPgConnection,
    account_id: &str,
) -> Result<String, ServerFnError> {
    use crate::server::schema::federation_actors;

    let (host, followers_uri) = accounts::table
        .left_join(federation_actors::table)
        .filter(accounts::id.eq(account_id))
        .select((accounts::host, federation_actors::followers_uri.nullable()))
        .get_result::<(Option<String>, Option<String>)>(conn)
        .await
        .map_err(internal)?;
    if host.is_none() {
        Ok(format!(
            "{}/followers",
            identity::actor(conn, account_id)
                .await
                .map_err(internal)?
                .uri
        ))
    } else {
        followers_uri.ok_or_else(|| auth::error(409, "팔로워 공개 범위를 확인할 수 없습니다."))
    }
}

async fn shared_parent<'a>(
    conn: &mut AsyncPgConnection,
    note: &'a OutNote,
) -> Result<Option<&'a str>, ServerFnError> {
    let Some(parent) = note.reply_to.as_deref() else {
        return Ok(None);
    };
    // Private thread URIs can travel only inside the original audience.
    let allowed = notes::table
        .find(parent)
        .filter(notes::deleted_at.is_null())
        .filter(
            notes::visibility
                .eq_any(["public", "home"])
                .or(notes::visibility
                    .eq("followers")
                    .and(notes::visibility.eq(&note.visibility))
                    .and(notes::audience_id.eq(&note.audience_id)))
                .or(notes::visibility
                    .eq("specified")
                    .and(notes::visibility.eq(&note.visibility))),
        );
    let shared = diesel::select(diesel::dsl::exists(allowed))
        .get_result::<bool>(conn)
        .await
        .map_err(internal)?;
    Ok(shared.then_some(parent))
}

pub(super) async fn compose(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    note: &OutNote,
    recipients: &[Recipient],
    change: NoteChange,
) -> Result<(String, Value), ServerFnError> {
    let followers = followers_uri(conn, &note.audience_id).await?;
    const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
    let (mut to, mut cc) = match note.visibility.as_str() {
        "public" => (vec![PUBLIC.to_owned()], vec![followers]),
        "home" => (vec![followers], vec![PUBLIC.to_owned()]),
        "followers" => (vec![followers], vec![]),
        "specified" => (vec![], vec![]),
        _ => return Err(auth::error(400, "지원하지 않는 공개 범위입니다.")),
    };
    for recipient in recipients.iter().filter(|r| r.explicit) {
        let addresses = if matches!(note.visibility.as_str(), "followers" | "specified") {
            &mut to
        } else {
            &mut cc
        };
        if !addresses.contains(&recipient.actor_uri) {
            addresses.push(recipient.actor_uri.clone());
        }
    }

    if note.visibility == "specified" {
        let local = misskey_note_recipients::table
            .inner_join(accounts::table.on(accounts::id.eq(misskey_note_recipients::account_id)))
            .filter(misskey_note_recipients::note_id.eq(note_id))
            .filter(accounts::host.is_null())
            .filter(not(accounts::is_suspended))
            .filter(not(blocked_by_either(&note.author_id)))
            .select(accounts::id)
            .load::<String>(conn)
            .await
            .map_err(internal)?;
        for account in local {
            to.push(identity::actor(conn, &account).await.map_err(internal)?.uri);
        }
    }

    let actor = identity::actor(conn, &note.author_id)
        .await
        .map_err(internal)?
        .uri;
    let id = match change {
        NoteChange::Create => {
            identity::activity_uri(note_id, note.misskey_id.as_deref(), note.pure_renote)
        }
        NoteChange::Poll => format!("{}/ap/activities/poll-update/{}", origin(), Uuid::now_v7()),
        NoteChange::Edit(_) => format!("{}/ap/activities/note-update/{}", origin(), Uuid::now_v7()),
    };

    let payload = if note.pure_renote {
        let target = note
            .renote_of
            .as_deref()
            .ok_or_else(|| auth::error(500, "리노트 원문이 없습니다."))?;
        json!({"@context":"https://www.w3.org/ns/activitystreams","id":id,"type":"Announce","actor":actor,
               "object":identity::object_uri(conn,target).await.map_err(internal)?,
               "published":note.created_at.to_rfc3339(),"to":to,"cc":cc})
    } else {
        let (attachments, sensitive) = attachments(conn, note_id, &note.visibility).await?;
        let context = context::note_context(
            json!({"misskey":"https://misskey-hub.net/ns#","_misskey_content":"misskey:_misskey_content"}),
            &attachments,
        );
        let shared_parent = shared_parent(conn, note).await?;
        let reply = if let Some(parent) = shared_parent {
            Some(identity::object_uri(conn, parent).await.map_err(internal)?)
        } else {
            None
        };
        let document = note.is_mfm.then(|| nyatilake_mfm::parse(&note.text));
        let mut object = json!({"id":identity::note_uri(note_id, note.misskey_id.as_deref()),"type":"Note","attributedTo":actor,"published":note.created_at.to_rfc3339(),
            "url":format!("{}/notes/{}",origin(), note.misskey_id.clone().unwrap_or_else(|| crate::models::note_id::note_path_id(note_id))),"to":to,"cc":cc,
            "@context":context,"summary":note.cw.as_deref().map(html_text),"inReplyTo":reply,"attachment":attachments,"sensitive":sensitive});
        note_content::set(&mut object, &note.text, document.as_ref());
        if note.visibility == "specified" {
            object["tag"] = json!(to
                .iter()
                .map(|uri| json!({"type":"Mention","href":uri}))
                .collect::<Vec<_>>());
        } else {
            let followers_of =
                (note.visibility == "followers").then_some(note.audience_id.as_str());
            note_content::set_mentions(
                conn,
                &mut object,
                note_id,
                &note.author_id,
                shared_parent,
                note.reply_recipient_ids.as_deref(),
                followers_of,
            )
            .await
            .map_err(internal)?;
        }

        let mut history = note_history::read(conn, &[note_id.to_owned()], None)
            .await
            .map_err(internal)?;
        if let Some(content) = history.remove(note_id) {
            if let Some(title) = content.title {
                object["name"] = json!(title);
            }
            if let Some(poll) = content.poll {
                polls::render(&mut object, poll);
            }
        }
        quotes::advertise(&mut object, &actor, &note.visibility, note.allow_quotes);
        quotes::decorate(
            conn,
            note_id,
            &note.author_id,
            note.renote_of.as_deref(),
            &note.visibility,
            &mut object,
        )
        .await
        .map_err(internal)?;
        if let Some(document) = &document {
            emojis::add_note_tags(conn, document, &mut object)
                .await
                .map_err(|_| auth::error(500, "본문 이모지 주소를 만들 수 없습니다."))?;
        }
        match change {
            NoteChange::Edit(at) => object["updated"] = json!(at.to_rfc3339()),
            NoteChange::Poll => object["updated"] = json!(chrono::Utc::now().to_rfc3339()),
            NoteChange::Create => {}
        }
        let kind = if matches!(change, NoteChange::Create) {
            "Create"
        } else {
            "Update"
        };
        let context = object.as_object_mut().unwrap().remove("@context").unwrap();
        json!({"@context":context,"id":id,"type":kind,"actor":actor,"to":object["to"],"cc":object["cc"],"object":object})
    };
    Ok((id, payload))
}

pub(in crate::server::federation) async fn attachments(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    visibility: &str,
) -> Result<(Vec<Value>, bool), ServerFnError> {
    let files = media::table
        .left_join(
            misskey_note_attachments::table.on(misskey_note_attachments::media_id
                .eq(media::id)
                .and(
                    misskey_note_attachments::note_id
                        .nullable()
                        .eq(media::note_id),
                )),
        )
        .filter(media::note_id.eq(note_id))
        .order((
            media::note_position.asc().nulls_last(),
            misskey_note_attachments::position
                .nullable()
                .asc()
                .nulls_last(),
            media::created_at,
            media::id,
        ))
        .select((
            media::id,
            media::mime_type,
            media::alt,
            media::sensitive,
            media::storage_key,
            media::blurhash,
        ))
        .load::<(String, String, String, bool, String, Option<String>)>(conn)
        .await
        .map_err(internal)?;
    let mut sensitive = false;
    // Restricted links keep the app route for the send-time per-recipient rewrite.
    let open = matches!(visibility, "public" | "home");
    let mut attachments = Vec::with_capacity(files.len());
    for (id, mime, alt, file_sensitive, storage_key, blurhash) in files {
        sensitive |= file_sensitive;
        let url = if open {
            ap_media_url(&id, &storage_key)
                .map_err(|_| auth::error(500, "첨부 주소를 만들 수 없습니다."))?
        } else {
            format!("{}/media/{id}", origin())
        };
        let mut file = json!({"type":"Document","mediaType":mime,"url":url,"name":alt,"sensitive":file_sensitive});
        if let Some(hash) =
            blurhash.filter(|hash| mime.starts_with("image/") && valid_media_blurhash(hash))
        {
            file["blurhash"] = Value::String(hash);
        }
        attachments.push(file);
    }
    Ok((attachments, sensitive))
}
