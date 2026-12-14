use super::*;
use crate::server::{
    config::Config,
    db,
    federation::note_content::MAX_REMOTE_NOTE_BODY_CHARS,
    schema::{accounts, federation_actors, note_revisions},
};
use clap::Parser;
use diesel_async::AsyncConnection;
use serde_json::json;

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn edits_preserve_identity_and_reject_stale_or_narrower_copies() -> anyhow::Result<()> {
    crate::server::CONFIG.get_or_init(|| Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL")?;
    db::migrate(url.clone(), None)
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let mut conn = AsyncPgConnection::establish(&url).await?;
    conn.begin_test_transaction().await?;
    let actor = FederatedActor {
        account_id: "revision-author".into(),
        uri: "https://peer.example/users/author".parse()?,
        inbox: "https://peer.example/users/author/inbox".parse()?,
        followers: None,
    };
    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(&actor.account_id),
            accounts::username.eq("author"),
            accounts::display_name.eq("Author"),
            accounts::host.eq("peer.example"),
            accounts::password_hash.eq("!"),
        ))
        .execute(&mut conn)
        .await?;
    diesel::insert_into(federation_actors::table)
        .values((
            federation_actors::account_id.eq(&actor.account_id),
            federation_actors::actor_uri.eq(actor.uri.as_str()),
            federation_actors::inbox_uri.eq(actor.inbox.as_str()),
            federation_actors::raw_json.eq(json!({})),
        ))
        .execute(&mut conn)
        .await?;

    let id = "revision-note";
    let uri = "https://peer.example/notes/one";
    let public = "https://www.w3.org/ns/activitystreams#Public";
    let old = json!({"id":uri,"type":"Note","attributedTo":actor.uri,"content":"first","attachment":[{"name":"original"}],"to":[public]});
    let created = DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")?.with_timezone(&Utc);
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(id),
            notes::author_id.eq(&actor.account_id),
            notes::audience_id.eq(&actor.account_id),
            notes::text.eq("first"),
            notes::visibility.eq("public"),
            notes::request_id.eq(uri),
            notes::created_at.eq(created),
            notes::is_mfm.eq(false),
        ))
        .execute(&mut conn)
        .await?;
    diesel::insert_into(objects::table)
        .values((
            objects::object_uri.eq(uri),
            objects::actor_id.eq(&actor.account_id),
            objects::note_id.eq(id),
            objects::raw_json.eq(&old),
        ))
        .execute(&mut conn)
        .await?;

    let mut message = json!({"type":"Update","to":[public],"object":old});
    message["object"]["updated"] = json!("2025-01-03T00:00:00Z");
    let edited = "글".repeat(MAX_REMOTE_NOTE_BODY_CHARS);
    message["object"]["content"] = json!("<p>fallback</p>");
    message["object"]["source"] = json!({"mediaType":"text/x.misskeymarkdown", "content":edited});
    message["object"]["summary"] = json!("");
    message["object"]["attachment"] = json!([]);
    update(&mut conn, &actor, &message, Default::default()).await?;

    message["object"]["updated"] = json!("2025-01-04T00:00:00Z");
    message["object"]["source"]["content"] = json!(format!("{edited}글"));
    let error = update(&mut conn, &actor, &message, Default::default())
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "note text too long");

    message["object"]["updated"] = json!("2025-01-02T00:00:00Z");
    message["object"]["content"] = json!("stale");
    update(&mut conn, &actor, &message, Default::default()).await?;
    message["object"]["updated"] = json!("2025-01-04T00:00:00Z");
    message["to"] = json!(["https://example.test/users/one"]);
    message["object"]["content"] = json!("private copy");
    update(&mut conn, &actor, &message, Default::default()).await?;

    let snapshot = objects::table
        .find(uri)
        .select(objects::raw_json)
        .first::<Value>(&mut conn)
        .await?;
    assert_eq!(
        snapshot["source"]["content"].as_str(),
        Some(edited.as_str())
    );
    assert_eq!(
        notes::table
            .find(id)
            .select(notes::cw)
            .first::<Option<String>>(&mut conn)
            .await?,
        None
    );
    assert_eq!(snapshot["attachment"][0]["name"], "original");
    let history = note_revisions::table.filter(note_revisions::note_id.eq(id));
    assert_eq!(
        history
            .order(note_revisions::revision)
            .select(note_revisions::body)
            .load::<String>(&mut conn)
            .await?,
        ["first", edited.as_str()]
    );
    diesel::update(notes::table.find(id))
        .set(notes::deleted_at.eq(Utc::now()))
        .execute(&mut conn)
        .await?;
    assert_eq!(history.count().first::<i64>(&mut conn).await?, 0);
    Ok(())
}
