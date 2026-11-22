use super::*;
use diesel_async::SimpleAsyncConnection;

#[test]
fn oversized_metadata_retains_only_a_reset() {
    let mut change = Change {
        target_id: "x".repeat(REVISION_BYTES),
        ..Default::default()
    };
    assert_eq!(retained_payload(&mut change).unwrap(), br#"{"reset":true}"#);
    assert!(!change.reset);
}

#[tokio::test]
#[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL and NYATILAKE_TEST_NATS_URL"]
async fn oversized_direct_event_recovers_its_audience_and_acks() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    db::init_pool(&url, 3).await.unwrap();
    initialize_with(&std::env::var("NYATILAKE_TEST_NATS_URL").unwrap())
        .await
        .unwrap();

    let events = EVENTS.get().unwrap();
    let note = uuid::Uuid::new_v4().to_string();
    let prefix = &note[..8];
    let mut conn = db::connection().await.unwrap();
    conn.batch_execute(&format!(
        "INSERT INTO accounts(id,username,display_name,password_hash,host,is_suspended)
         SELECT md5('{note}'||i)::uuid::text, '{prefix}'||i, 'Live', '!',
                CASE WHEN i=33 THEN 'peer.example' END, i=34 FROM generate_series(0,34) i;
         INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id)
         SELECT '{note}',id,id,'','specified','first' FROM accounts WHERE username='{prefix}0';
         INSERT INTO misskey_note_recipients(note_id,account_id)
         SELECT '{note}',md5('{note}'||i)::uuid::text FROM generate_series(1,34) i;"
    ))
    .await
    .unwrap();

    let ids = local_recipients(&mut conn, &note).await.unwrap();
    assert_eq!(ids.len(), 32);
    let old_value = serde_json::to_vec(&Change {
        explicit_recipients: ids.clone(),
        ..Default::default()
    })
    .unwrap();
    assert!(old_value.len() > REVISION_BYTES);

    assert!(events
        .revision
        .put("legacy_probe", old_value.into())
        .await
        .is_err());

    let mut core = events.client.subscribe("nyatilake.live").await.unwrap();
    events.client.flush().await.unwrap();
    let worker = tokio::spawn(consume());

    events
        .jetstream
        .publish(
            "nyatilake.jobs.reaction.changed",
            serde_json::to_vec(&serde_json::json!({"note_id": note}))
                .unwrap()
                .into(),
        )
        .await
        .unwrap()
        .await
        .unwrap();

    let message = tokio::time::timeout(Duration::from_secs(5), core.next())
        .await
        .unwrap()
        .unwrap();
    let live: Change = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(live.explicit_recipients, ids);
    assert!(!live.reset);
    let entry = events.revision.entry("revision").await.unwrap().unwrap();
    assert_eq!(entry.revision, live.revision);
    assert!(entry.value.len() <= REVISION_BYTES);
    eprintln!(
        "{} local recipients, {} Core bytes, {} retained bytes",
        ids.len(),
        message.payload.len(),
        entry.value.len()
    );

    let mut marker: Change = serde_json::from_slice(&entry.value).unwrap();
    assert!(
        marker.reset && marker.recover_audience.is_some() && marker.explicit_recipients.is_empty()
    );
    marker.revision = entry.revision;
    let (tx, mut recovered) = broadcast::channel(4);
    deliver_revision(&tx, &Mutex::new(entry.revision - 1), marker.clone()).await;
    let replay = recovered.recv().await.unwrap();
    assert!(!replay.reset);
    let interests = Interests::default();
    for id in &ids {
        assert_eq!(scoped(&replay, id, &interests).note_ids, [note.as_str()]);
    }
    assert!(scoped(&replay, "outsider", &interests).note_ids.is_empty());

    conn.batch_execute(&format!(
        "DELETE FROM misskey_note_recipients WHERE note_id='{note}' AND account_id='{}'",
        ids[0]
    ))
    .await
    .unwrap();
    deliver_revision(&tx, &Mutex::new(entry.revision - 1), marker).await;
    let stale = recovered.recv().await.unwrap();
    assert!(stale.reset && stale.note_id.is_empty() && stale.explicit_recipients.is_empty());

    events
        .jetstream
        .publish("nyatilake.jobs.settings.updated", "{}".into())
        .await
        .unwrap()
        .await
        .unwrap();
    let message = tokio::time::timeout(Duration::from_secs(5), core.next())
        .await
        .unwrap()
        .unwrap();
    let next: Change = serde_json::from_slice(&message.payload).unwrap();
    assert_eq!(next.revision, live.revision + 1);
    assert!(!next.reset && next.recover_audience.is_none());
    let mut stream = events.jetstream.get_stream("NYATILAKE_JOBS").await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while stream.info().await.unwrap().state.messages != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    conn.batch_execute(&format!("DELETE FROM notes WHERE id='{note}';
        DELETE FROM accounts WHERE id IN (SELECT md5('{note}'||i)::uuid::text FROM generate_series(0,34) i);")).await.unwrap();
}
