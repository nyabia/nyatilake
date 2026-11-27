use super::*;
use crate::server::{extensions::active_manifests, schema::outbox};
use uuid::Uuid;

fn example(id: &str, iri: &str, kind: &str, version: &str, capabilities: &[&str], extra: &str) -> Bundle {
    let manifest = json!({
        "manifest_version":1, "id":id, "version":version, "name":"Registry fixture", "license":"MIT",
        "capabilities":capabilities, "webapp":{}, "federation":{"properties":[{
            "on":"Person", "iri":iri, "type":kind, "label":"Fixture"
        }]}
    });
    Bundle::load(format!("{manifest}{extra}").as_bytes(), |_| unreachable!("no module declared")).unwrap()
}

#[test]
fn updates_do_not_approve_previously_declined_capabilities() {
    let id = "org.example.schema";
    let iri = "https://example.invalid/ns#flag";
    let initial = example(id, iri, "boolean", "1.0.0", &["profile", "presentation"], "");
    let update = example(id, iri, "boolean", "1.1.0", &["profile", "presentation", "composer"], "");
    let row = Installed {
        id: id.into(), digest: initial.digest, manifest: json!({}),
        approved: vec!["presentation".into()], enabled: true, generation: 1,
    };
    let current = Some((&row, &initial.manifest));
    assert!(approved(&update.manifest, current, &Action::Update { approve_new: false }).is_err());
    assert_eq!(approved(&update.manifest, current, &Action::Update { approve_new: true }).unwrap(), ["presentation", "composer"]);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn activation_is_digest_checked_and_never_partially_committed() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    let result = conn.transaction::<(), diesel::result::Error, _>(async |conn| {
        let token = Uuid::now_v7().simple().to_string();
        let id = format!("org.example.a{token}");
        let other = format!("org.example.b{token}");
        let iri = format!("https://example.invalid/ns#{token}");
        let a = example(&id, &iri, "boolean", "1.0.0", &["profile", "presentation"], "");
        let b = example(&other, &iri, "string", "1.0.0", &["profile"], "");
        let first = Action::Install { approve: &["presentation".to_string()] };
        install(conn, &a, first).await.unwrap();
        install(conn, &a, Action::Provision).await.unwrap();
        let active = active_manifests(conn).await.unwrap().into_iter().find(|manifest| manifest.id == id).unwrap();
        assert_eq!(active.federation.properties[0].label, None);
        let first_generation = packages::table.find(&id).select(packages::generation).get_result::<i64>(conn).await.unwrap();

        assert!(set_enabled(conn, &id, &b.digest, false).await.is_err());
        set_enabled(conn, &id, &a.digest, false).await.unwrap();
        set_enabled(conn, &id, &a.digest, false).await.unwrap();
        install(conn, &a, Action::Provision).await.unwrap();
        assert!(install(conn, &b, Action::Install { approve: &[] }).await.is_err());
        let incompatible = example(&id, &iri, "string", "1.1.0", &["profile", "presentation"], "");
        assert!(install(conn, &incompatible, Action::Update { approve_new: false }).await.is_err());
        let compatible = example(&other, &iri, "boolean", "1.0.0", &["profile"], "");
        install(conn, &compatible, Action::Install { approve: &[] }).await.unwrap();
        set_enabled(conn, &id, &a.digest, true).await.unwrap();
        let second_generation = packages::table.find(&id).select(packages::generation).get_result::<i64>(conn).await.unwrap();
        assert!(second_generation > first_generation);

        let version2 = example(&id, &iri, "boolean", "2.0.0", &["profile", "presentation", "composer"], "");
        assert!(install(conn, &version2, Action::Update { approve_new: false }).await.is_err());
        install(conn, &version2, Action::Update { approve_new: true }).await.unwrap();
        let tampered = example(&id, &iri, "boolean", "1.0.0", &["profile", "presentation"], "\n");
        assert!(install(conn, &tampered, Action::Update { approve_new: false }).await.is_err());
        install(conn, &version2, Action::Update { approve_new: false }).await.unwrap();
        let count = outbox::table.filter(outbox::event_type.eq("extensions.changed"))
            .filter(outbox::object_id.eq(&id)).count().get_result::<i64>(conn).await.unwrap();
        assert_eq!(count, 4);
        Err(diesel::result::Error::RollbackTransaction)
    }).await;
    assert!(matches!(result, Err(diesel::result::Error::RollbackTransaction)));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn compose_snapshot_locks_out_catalog_writers_until_commit() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut reader = AsyncPgConnection::establish(&url).await.unwrap();
    let mut writer = AsyncPgConnection::establish(&url).await.unwrap();
    let lock = || catalog::table.find(true).select(catalog::singleton).for_update().skip_locked();
    reader.transaction::<_, db::TransactionError, _>(async |conn| {
        crate::server::extensions::active_compose_descriptors(conn).await?;
        assert!(lock().first::<bool>(&mut writer).await.optional()?.is_none());
        Ok(())
    }).await.unwrap();
    assert_eq!(lock().first::<bool>(&mut writer).await.optional().unwrap(), Some(true));
}
