use super::*;
use crate::server::schema::{accounts, misskey_note_recipients as recipients, notes};
use diesel_async::RunQueryDsl;

#[tokio::test]
#[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL"]
async fn delivered_interactions_coalesce_without_tracking_undo_or_replay() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    db::init_pool(&url, 3).await.unwrap();
    let mut conn = db::connection().await.unwrap();
    let owner = uuid::Uuid::now_v7().to_string();
    let username = format!("author{}", &owner[24..]);
    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq(&owner),
            accounts::username.eq(&username),
            accounts::display_name.eq("Interaction"),
            accounts::password_hash.eq("!"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let parent = uuid::Uuid::now_v7().to_string();
    let quote = uuid::Uuid::now_v7().to_string();
    let reply = uuid::Uuid::now_v7().to_string();
    for (id, reply_to, quoted) in [
        (&parent, None, None),
        (&quote, None, None),
        (&reply, Some(&parent), Some(&quote)),
    ] {
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(id),
                notes::author_id.eq(&owner),
                notes::audience_id.eq(&owner),
                notes::text.eq("test"),
                notes::visibility.eq("public"),
                notes::reply_to.eq(reply_to),
                notes::renote_of.eq(quoted),
                notes::request_id.eq(id),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
    }

    let at = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let mut ids = Vec::new();
    for (seconds, kind, subject, payload) in [
        (1, "note.created", &reply, serde_json::json!({})),
        (
            2,
            "reaction.changed",
            &parent,
            serde_json::json!({"reaction_active":true}),
        ),
        (
            3,
            "reaction.changed",
            &parent,
            serde_json::json!({"reaction_active":false}),
        ),
        (4, "note.deleted", &reply, serde_json::json!({})),
        (
            0,
            "reaction.changed",
            &parent,
            serde_json::json!({"reaction_active":true}),
        ),
    ] {
        let id = uuid::Uuid::now_v7().to_string();
        diesel::insert_into(outbox::table)
            .values((
                outbox::id.eq(&id),
                outbox::object_id.eq(subject),
                outbox::object_version.eq(1),
                outbox::event_type.eq(kind),
                outbox::payload.eq(payload),
                outbox::created_at.eq(at + chrono::Duration::seconds(seconds)),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        ids.push(id);
    }

    assert_eq!(mark_delivered(&mut conn, &ids[..4]).await.unwrap(), 2);
    assert_eq!(mark_delivered(&mut conn, &ids).await.unwrap(), 0);
    for (id, offset) in [(parent, Some(2)), (quote, Some(1)), (reply, None)] {
        let recorded = notes::table
            .find(id)
            .select(notes::last_interacted_at)
            .first::<Option<chrono::DateTime<chrono::Utc>>>(&mut conn)
            .await
            .unwrap();
        assert_eq!(recorded, offset.map(|s| at + chrono::Duration::seconds(s)));
    }
    assert_eq!(
        outbox::table
            .filter(outbox::id.eq_any(ids))
            .filter(outbox::delivered_at.is_not_null())
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        5
    );
}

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
    // Account ids are derived from the run's UUID, so they never collide with
    // another test's rows; the values are bound, not interpolated.
    let account_ids: Vec<String> = (0..=34).map(|i| format!("{note}-{i}")).collect();
    diesel::insert_into(accounts::table)
        .values(
            (0..=34)
                .map(|i| {
                    (
                        accounts::id.eq(account_ids[i].clone()),
                        accounts::username.eq(format!("{prefix}{i}")),
                        accounts::display_name.eq("Live"),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(if i == 33 {
                            Some("peer.example".to_owned())
                        } else {
                            None
                        }),
                        accounts::is_suspended.eq(i == 34),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(&note),
            notes::author_id.eq(&account_ids[0]),
            notes::audience_id.eq(&account_ids[0]),
            notes::text.eq(""),
            notes::visibility.eq("specified"),
            notes::request_id.eq("first"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(recipients::table)
        .values(
            account_ids[1..]
                .iter()
                .map(|id| (recipients::note_id.eq(&note), recipients::account_id.eq(id)))
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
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

    diesel::delete(
        recipients::table
            .filter(recipients::note_id.eq(&note))
            .filter(recipients::account_id.eq(&ids[0])),
    )
    .execute(&mut conn)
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
    diesel::delete(notes::table.find(&note))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::delete(accounts::table.filter(accounts::id.eq_any(&account_ids)))
        .execute(&mut conn)
        .await
        .unwrap();
}
