use crate::server::{
    schema::{accounts, federation_actors, federation_local_keys, follows, note_mentions, notes},
    sql::federation_contact_allowed,
};
use diesel::{dsl::not, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::{json, Value};

pub(super) const MFM_MEDIA_TYPE: &str = "text/x.misskeymarkdown";

pub(super) fn set(object: &mut Value, text: &str, document: Option<&nyatilake_mfm::Document>) {
    let (media_type, html) = match document {
        Some(document) => {
            object["_misskey_content"] = json!(text);
            (MFM_MEDIA_TYPE, nyatilake_mfm::to_html(document))
        }
        None => ("text/plain", super::outgoing::html_text(text)),
    };
    object["source"] = json!({"mediaType": media_type, "content": text});
    object["content"] = json!(html);
}

pub(super) async fn set_mentions(
    conn: &mut AsyncPgConnection,
    object: &mut Value,
    note: &str,
    author: &str,
    reply_to: Option<&str>,
    followers_of: Option<&str>,
) -> QueryResult<()> {
    let mentioned = note_mentions::table.filter(note_mentions::note_id.eq(note))
        .select(note_mentions::account_id);
    let participants = if let Some(parent) = reply_to {
        let replied_to = notes::table.find(parent).filter(notes::author_id.ne(author))
            .select(notes::author_id);
        mentioned.union(replied_to).load::<String>(conn).await?
    } else {
        mentioned.load::<String>(conn).await?
    };
    if participants.is_empty() {
        return Ok(());
    }

    let mut actors = accounts::table
        .left_join(federation_actors::table.on(federation_actors::account_id.eq(accounts::id)))
        .left_join(federation_local_keys::table.on(federation_local_keys::account_id.eq(accounts::id)))
        .filter(accounts::id.eq_any(participants))
        .filter(not(accounts::is_suspended))
        .filter(not(super::outgoing::blocked_by_either(author)))
        .filter(accounts::host.is_null().or(federation_contact_allowed(accounts::host, true)))
        .select((accounts::id, accounts::username, accounts::host,
            federation_actors::actor_uri.nullable(), federation_local_keys::misskey_id.nullable()))
        .order(accounts::id)
        .into_boxed();
    if let Some(owner) = followers_of {
        actors = actors.filter(accounts::id.eq(owner).or(accounts::id.eq_any(
            follows::table.filter(follows::followee_id.eq(owner)).select(follows::follower_id),
        )));
    }

    let rows = actors.load::<(String, String, Option<String>, Option<String>, Option<String>)>(conn).await?;
    let tags: Vec<_> = rows.into_iter().filter_map(|(id, username, host, remote, legacy)| {
        let (href, name) = match host {
            Some(host) => (remote?, format!("@{username}@{host}")),
            None => (super::identity::local_actor_uri(&id, legacy.as_deref()), format!("@{username}")),
        };
        Some(json!({"type":"Mention","href":href,"name":name}))
    }).collect();
    if !tags.is_empty() {
        object["tag"] = Value::Array(tags);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_explicit_source_and_preserves_the_misskey_compatibility_field() {
        let text = "$[spin test] <html>";
        let mut plain = json!({});
        set(&mut plain, text, None);
        assert_eq!(
            plain["source"],
            json!({"mediaType":"text/plain", "content":text})
        );
        assert!(plain.get("_misskey_content").is_none());
        assert_eq!(plain["content"], "$[spin test] &lt;html&gt;");

        let mut mfm = json!({});
        set(&mut mfm, text, Some(&nyatilake_mfm::parse(text)));
        assert_eq!(
            mfm["source"],
            json!({"mediaType":MFM_MEDIA_TYPE, "content":text})
        );
        assert_eq!(mfm["_misskey_content"], text);
    }
}
