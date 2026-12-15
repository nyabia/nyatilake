use super::*;
use crate::server::{
    polls,
    schema::{accounts, misskey_note_recipients, note_revisions, outbox},
};
use clap::Parser;

const OWNER: &str = "redraft_owner";
const OTHER: &str = "redraft_other";
const BLURHASH: &str = "LEHV6nWB2yk8pyo0adR*.7kCMdnj";

fn prepared(input: CreateNote) -> publication::Prepared {
    publication::Prepared {
        input,
        mentions: Vec::new(),
        execution: None,
    }
}

async fn publish_in(
    conn: &mut AsyncPgConnection,
    original: &str,
    input: CreateNote,
    early: bool,
) -> Result<String, TransactionError> {
    let revision = request_revision(original, &input.request_id)?;
    conn.transaction(async |conn| {
        publish_locked(conn, OWNER, original, prepared(input), early, revision).await
    })
    .await
}

async fn seed_in(conn: &mut AsyncPgConnection, id: &str) -> RedraftSeed {
    let source = locked_source(conn, id, OWNER).await.unwrap();
    read_seed(conn, source).await.unwrap()
}

#[test]
fn ticket_is_scoped_to_the_exact_source_and_revision() {
    let request = format!("source:42:{}", Uuid::new_v4());
    assert_eq!(request_revision("source", &request).unwrap(), 42);
    assert!(request_revision("source:42", &request).is_err());
    assert!(request_revision("sourc", &request).is_err());
    assert!(request_revision("other", &request).is_err());
    assert!(request_revision("source", "source:42:invalid").is_err());
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL and S3 test bucket"]
async fn redraft_rolls_back_and_replays_only_its_owned_original() {
    crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    storage::initialize().await.unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values([OWNER, OTHER, "redraft_recipient"].map(|id| {
            (
                accounts::id.eq(id),
                accounts::username.eq(id),
                accounts::display_name.eq(id),
                accounts::password_hash.eq("!"),
            )
        }))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(accounts::table)
        .values((
            accounts::id.eq("redraft_remote"),
            accounts::username.eq("remote"),
            accounts::display_name.eq("Remote"),
            accounts::password_hash.eq("!"),
            accounts::host.eq("peer.example"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values(
            [
                ("redraft_atomic", OWNER, "specified", false),
                ("redraft_early", OWNER, "followers", false),
                ("redraft_home", OWNER, "home", false),
                ("redraft_unrelated", OWNER, "public", false),
                ("redraft_pure", OWNER, "public", true),
                ("redraft_foreign", OTHER, "public", false),
            ]
            .map(|(id, owner, visibility, pure)| {
                (
                    notes::id.eq(id),
                    notes::author_id.eq(owner),
                    notes::audience_id.eq(owner),
                    notes::local_author.eq(true),
                    notes::request_id.eq(id),
                    notes::text.eq("original"),
                    notes::cw.eq(Some("warning")),
                    notes::visibility.eq(visibility),
                    notes::pure_renote.eq(pure),
                    notes::renote_of.eq(pure.then_some("redraft_unrelated")),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq("redraft_remote_note"),
            notes::author_id.eq("redraft_remote"),
            notes::audience_id.eq("redraft_remote"),
            notes::local_author.eq(false),
            notes::request_id.eq("redraft_remote_note"),
            notes::text.eq("remote"),
            notes::visibility.eq("public"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(misskey_note_recipients::table)
        .values((
            misskey_note_recipients::note_id.eq("redraft_atomic"),
            misskey_note_recipients::account_id.eq("redraft_recipient"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let poll = PollDraft {
        choices: vec!["a".into(), "b".into()],
        multiple: true,
        ..Default::default()
    };
    polls::create(&mut conn, "redraft_atomic", &poll)
        .await
        .unwrap();

    diesel::insert_into(media::table)
        .values(
            [
                ("redraft_owned", OWNER, "redraft_early"),
                ("redraft_unowned", OTHER, "redraft_early"),
                ("redraft_wrong_source", OWNER, "redraft_unrelated"),
            ]
            .map(|(id, owner, note)| {
                (
                    media::id.eq(id),
                    media::owner_id.eq(owner),
                    media::note_id.eq(note),
                    media::storage_key.eq(id),
                    media::mime_type.eq("image/webp"),
                    media::size_bytes.eq(1_i64),
                    media::blurhash.eq(BLURHASH),
                )
            }),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::update(notes::table.find("redraft_early"))
        .set(notes::misskey_id.eq("redraft_import"))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(legacy::table)
        .values((
            legacy::old_id.eq("redraft_missing_legacy"),
            legacy::owner_id.eq(OWNER),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(imports::table)
        .values((
            imports::note_id.eq("redraft_early"),
            imports::position.eq(1),
            imports::file_id.eq("redraft_missing_legacy"),
            imports::media_id.eq("redraft_missing_asset"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    assert!(locked_source(&mut conn, "redraft_foreign", OWNER)
        .await
        .is_err());
    assert!(locked_source(&mut conn, "redraft_pure", OWNER)
        .await
        .is_err());
    assert!(
        locked_source(&mut conn, "redraft_remote_note", "redraft_remote")
            .await
            .is_err()
    );
    assert!(publication::claimable(
        &mut conn,
        OWNER,
        Some("redraft_early"),
        &["redraft_unowned".into()]
    )
    .await
    .is_err());
    assert!(publication::claimable(
        &mut conn,
        OWNER,
        Some("redraft_early"),
        &["redraft_wrong_source".into()]
    )
    .await
    .is_err());
    assert!(
        publication::claimable(&mut conn, OWNER, None, &["redraft_owned".into()])
            .await
            .is_err()
    );

    let atomic = seed_in(&mut conn, "redraft_atomic").await.input;
    assert_eq!(atomic.text, "original");
    assert_eq!(atomic.cw.as_deref(), Some("warning"));
    assert_eq!(atomic.poll, Some(poll));
    assert_eq!(atomic.recipient_handles, ["redraft_recipient"]);
    let mut invalid = atomic.clone();
    invalid.attachment_ids.push("redraft_wrong_source".into());
    assert!(publish_in(&mut conn, "redraft_atomic", invalid, false)
        .await
        .is_err());
    let live = locked_source(&mut conn, "redraft_atomic", OWNER)
        .await
        .unwrap();
    assert!(live.deleted_at.is_none());
    assert_eq!(live.text, "original");
    assert!(receipt(&mut conn, "redraft_atomic")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        outbox::table
            .filter(outbox::object_id.eq("redraft_atomic"))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );

    diesel::insert_into(note_revisions::table)
        .values((
            note_revisions::note_id.eq("redraft_atomic"),
            note_revisions::revision.eq(1),
            note_revisions::revised_at.eq(Utc::now()),
            note_revisions::body.eq("original"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(
        publish_in(&mut conn, "redraft_atomic", atomic.clone(), false)
            .await
            .is_err()
    );
    assert!(publish_in(&mut conn, "redraft_unrelated", atomic, false)
        .await
        .is_err());
    let mut atomic = seed_in(&mut conn, "redraft_atomic").await.input;
    atomic.text = "replacement".into();
    atomic.visibility = Visibility::Public;
    atomic.recipient_handles.clear();
    let [a, z] = [Uuid::new_v4(), Uuid::new_v4()];
    diesel::insert_into(media::table)
        .values([("order_a", a), ("order_z", z)].map(|(id, key)| {
            (
                media::id.eq(id),
                media::owner_id.eq(OWNER),
                media::storage_key.eq(format!("redraft-tests/{key}")),
                media::mime_type.eq("image/webp"),
                media::size_bytes.eq(1_i64),
                media::blurhash.eq((id == "order_z").then_some(BLURHASH)),
            )
        }))
        .execute(&mut conn)
        .await
        .unwrap();
    atomic.attachment_ids = vec!["order_z".into(), "order_a".into()];
    for key in [a, z] {
        storage::storage()
            .write(&format!("redraft-tests/{key}"), vec![1u8])
            .await
            .unwrap();
    }
    let published = publish_in(&mut conn, "redraft_atomic", atomic.clone(), false).await;
    for key in [a, z] {
        storage::storage()
            .delete(&format!("redraft-tests/{key}"))
            .await
            .unwrap();
    }
    let replacement = published.unwrap();
    assert_ne!(replacement, "redraft_atomic");
    let row = locked_source(&mut conn, &replacement, OWNER).await.unwrap();
    assert_eq!(row.visibility, "public");
    assert_eq!(
        misskey_note_recipients::table
            .filter(misskey_note_recipients::note_id.eq(&replacement))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );
    let own = hydration::hydrate(&mut conn, vec![row.clone()], Some(OWNER))
        .await
        .unwrap();
    assert_eq!(
        own[0].own_publish_receipt.as_deref(),
        Some(atomic.request_id.as_str())
    );
    let recipient = hydration::hydrate(&mut conn, vec![row], Some("redraft_recipient"))
        .await
        .unwrap();
    assert!(recipient[0].own_publish_receipt.is_none());

    let ordered = media::table
        .filter(media::note_id.eq(&replacement))
        .order(media::note_position)
        .select(media::id)
        .load::<String>(&mut conn)
        .await
        .unwrap();
    assert_eq!(ordered, ["order_z", "order_a"]);
    let replacement_seed = seed_in(&mut conn, &replacement).await;
    assert_eq!(replacement_seed.input.attachment_ids, atomic.attachment_ids);
    assert_eq!(
        replacement_seed.attachments[0].blurhash.as_deref(),
        Some(BLURHASH)
    );
    assert_eq!(replacement_seed.attachments[1].blurhash, None);
    assert!(locked_source(&mut conn, "redraft_atomic", OWNER)
        .await
        .unwrap()
        .deleted_at
        .is_some());
    assert!(locked_source(&mut conn, "redraft_unrelated", OWNER)
        .await
        .unwrap()
        .deleted_at
        .is_none());
    assert_eq!(
        publish_in(&mut conn, "redraft_atomic", atomic, false)
            .await
            .unwrap(),
        replacement
    );
    assert_eq!(
        outbox::table
            .filter(outbox::object_id.eq(&replacement))
            .filter(outbox::event_type.eq("note.created"))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        outbox::table
            .filter(outbox::object_id.eq("redraft_atomic"))
            .filter(outbox::event_type.eq("note.deleted"))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        1
    );

    let mut home = seed_in(&mut conn, "redraft_home").await.input;
    home.visibility = Visibility::Public;
    let public = publish_in(&mut conn, "redraft_home", home, false)
        .await
        .unwrap();
    assert_eq!(
        locked_source(&mut conn, &public, OWNER)
            .await
            .unwrap()
            .visibility,
        "public"
    );

    let early_seed = seed_in(&mut conn, "redraft_early").await;
    assert!(early_seed
        .attachments
        .iter()
        .any(|file| file.id == "redraft_owned" && file.blurhash.as_deref() == Some(BLURHASH)));
    assert!(early_seed
        .attachments
        .iter()
        .any(|file| file.id == "redraft_unowned" && file.unavailable && file.blurhash.is_none()));
    assert!(early_seed
        .attachments
        .iter()
        .any(|file| file.id == "redraft_missing_asset" && file.unavailable));
    let mut early = early_seed.input;
    early.visibility = Visibility::Public;
    let competing = seed_in(&mut conn, "redraft_early").await.input;
    assert!(publish_in(&mut conn, "redraft_early", early.clone(), true)
        .await
        .is_err());
    for _ in 0..2 {
        conn.transaction::<_, TransactionError, _>(async |conn| {
            delete_original_locked(conn, OWNER, "redraft_early", &early.request_id, 0).await
        })
        .await
        .unwrap();
    }
    assert!(publish_in(&mut conn, "redraft_early", competing, true)
        .await
        .is_err());
    assert!(publish_in(&mut conn, "redraft_early", early.clone(), false)
        .await
        .is_err());
    assert!(publish_in(&mut conn, "redraft_early", early.clone(), true)
        .await
        .is_err());
    let owned = publication::claimable(
        &mut conn,
        OWNER,
        Some("redraft_early"),
        &["redraft_owned".into()],
    )
    .await
    .unwrap();
    assert_eq!(owned.len(), 1);
    let owned_media = || {
        media::table
            .find("redraft_owned")
            .filter(media::note_id.eq_any(storage::collectible_note_media()))
    };
    assert_eq!(
        owned_media()
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        0
    );
    let unowned_media = media::table
        .find("redraft_unowned")
        .filter(media::note_id.eq_any(storage::collectible_note_media()));
    assert_eq!(
        unowned_media
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        1
    );
    diesel::update(note_redrafts::table.find("redraft_early"))
        .set(note_redrafts::keep_media_until.eq(Utc::now() - TimeDelta::seconds(1)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        owned_media()
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        1
    );
    early.attachment_ids.clear();
    let replacement = publish_in(&mut conn, "redraft_early", early.clone(), true)
        .await
        .unwrap();
    assert_eq!(
        locked_source(&mut conn, &replacement, OWNER)
            .await
            .unwrap()
            .visibility,
        "public"
    );
    assert_eq!(
        publish_in(&mut conn, "redraft_early", early, true)
            .await
            .unwrap(),
        replacement
    );
    assert_eq!(
        outbox::table
            .filter(outbox::object_id.eq("redraft_early"))
            .filter(outbox::event_type.eq("note.deleted"))
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        owned_media()
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap(),
        1
    );

    let unrelated = seed_in(&mut conn, "redraft_unrelated").await.input;
    conn.transaction::<_, TransactionError, _>(async |conn| {
        let row = locked_source(conn, "redraft_unrelated", OWNER).await?;
        publication::delete_locked(conn, &row).await
    })
    .await
    .unwrap();
    assert!(publish_in(&mut conn, "redraft_unrelated", unrelated, true)
        .await
        .is_err());
}
