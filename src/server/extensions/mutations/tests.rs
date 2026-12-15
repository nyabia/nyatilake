use super::*;
use crate::server::{
    extensions::{active_attachment_actions, active_deck_widgets, active_manifests},
    schema::outbox,
};
use uuid::Uuid;

fn example(
    id: &str,
    iri: &str,
    kind: &str,
    version: &str,
    capabilities: &[&str],
    extra: &str,
) -> Bundle {
    let manifest = json!({
        "manifest_version":1, "id":id, "version":version, "name":"Registry fixture", "license":"MIT",
        "capabilities":capabilities, "webapp":{}, "federation":{"properties":[{
            "on":"Person", "iri":iri, "type":kind, "label":"Fixture"
        }]}
    });
    Bundle::load(format!("{manifest}{extra}").as_bytes(), |_| {
        unreachable!("no module declared")
    })
    .unwrap()
}

fn update(approve_new: bool, approve_editor_destination: bool) -> Action<'static> {
    Action::Update {
        approve_new,
        approve_editor_destination,
    }
}

fn fresh_provision() -> Action<'static> {
    Action::Provision { predecessor: None }
}

#[test]
fn updates_do_not_approve_previously_declined_capabilities() {
    let id = "org.example.schema";
    let iri = "https://example.invalid/ns#flag";
    let initial = example(
        id,
        iri,
        "boolean",
        "1.0.0",
        &["profile", "presentation"],
        "",
    );
    let updated = example(
        id,
        iri,
        "boolean",
        "1.1.0",
        &["profile", "presentation", "composer"],
        "",
    );
    let row = Installed {
        id: id.into(),
        digest: initial.digest,
        manifest: json!({}),
        approved: vec!["presentation".into()],
        enabled: true,
        generation: 1,
    };
    let current = Some((&row, &initial.manifest));
    assert!(approved(&updated.manifest, current, &update(false, false)).is_err());
    assert_eq!(
        approved(&updated.manifest, current, &update(true, false)).unwrap(),
        ["presentation", "composer"]
    );
    assert_eq!(
        approved(&updated.manifest, current, &fresh_provision()).unwrap(),
        ["presentation"]
    );
}

#[test]
fn admin_page_approval_is_required_on_install_and_update() {
    let id = "org.example.admin";
    let manifest = json!({
        "manifest_version":1,"id":id,"version":"1.0.0","name":"Admin","license":"MIT",
        "capabilities":["admin-page"],"admin_page":{"entry":"admin/index.html","assets":[]}
    });
    let package = Bundle::load(manifest.to_string().as_bytes(), |path| {
        assert_eq!(path, "admin/index.html");
        Ok(b"<html></html>".as_slice().into())
    })
    .unwrap();
    assert!(approved(&package.manifest, None, &Action::Install { approve: &[] }).is_err());
    assert!(approved(
        &package.manifest,
        None,
        &Action::Install {
            approve: &["profile".into()]
        }
    )
    .is_err());
    assert_eq!(
        approved(
            &package.manifest,
            None,
            &Action::Install {
                approve: &["admin-page".into()]
            }
        )
        .unwrap(),
        ["admin-page"]
    );

    let row = Installed {
        id: id.into(),
        digest: "old".into(),
        manifest: json!({}),
        approved: vec!["admin-page".into()],
        enabled: true,
        generation: 1,
    };
    assert!(approved(
        &package.manifest,
        Some((&row, &package.manifest)),
        &update(false, false)
    )
    .is_err());
    assert_eq!(
        approved(
            &package.manifest,
            Some((&row, &package.manifest)),
            &update(true, false)
        )
        .unwrap(),
        ["admin-page"]
    );
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn activation_is_digest_checked_and_never_partially_committed() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    let result = conn
        .transaction::<(), diesel::result::Error, _>(async |conn| {
            let app = url::Url::parse("https://app.example.org").unwrap();
            let token = Uuid::now_v7().simple().to_string();
            let id = format!("org.example.a{token}");
            let other = format!("org.example.b{token}");
            let iri = format!("https://example.invalid/ns#{token}");
            let a = example(
                &id,
                &iri,
                "boolean",
                "1.0.0",
                &["profile", "presentation"],
                "",
            );
            let b = example(&other, &iri, "string", "1.0.0", &["profile"], "");
            let first = Action::Install {
                approve: &["presentation".to_string()],
            };
            install(conn, &a, first, &app).await.unwrap();
            install(conn, &a, fresh_provision(), &app).await.unwrap();
            let active = active_manifests(conn)
                .await
                .unwrap()
                .into_iter()
                .find(|manifest| manifest.id == id)
                .unwrap();
            assert_eq!(active.federation.properties[0].label, None);
            let first_generation = packages::table
                .find(&id)
                .select(packages::generation)
                .get_result::<i64>(conn)
                .await
                .unwrap();

            assert!(set_enabled(conn, &id, &b.digest, false).await.is_err());
            set_enabled(conn, &id, &a.digest, false).await.unwrap();
            set_enabled(conn, &id, &a.digest, false).await.unwrap();
            install(conn, &a, fresh_provision(), &app).await.unwrap();
            assert!(install(conn, &b, Action::Install { approve: &[] }, &app)
                .await
                .is_err());
            let incompatible = example(
                &id,
                &iri,
                "string",
                "1.1.0",
                &["profile", "presentation"],
                "",
            );
            assert!(install(conn, &incompatible, update(false, false), &app)
                .await
                .is_err());
            let compatible = example(&other, &iri, "boolean", "1.0.0", &["profile"], "");
            install(conn, &compatible, Action::Install { approve: &[] }, &app)
                .await
                .unwrap();
            set_enabled(conn, &id, &a.digest, true).await.unwrap();
            let second_generation = packages::table
                .find(&id)
                .select(packages::generation)
                .get_result::<i64>(conn)
                .await
                .unwrap();
            assert!(second_generation > first_generation);

            let version2 = example(
                &id,
                &iri,
                "boolean",
                "2.0.0",
                &["profile", "presentation", "composer"],
                "",
            );
            assert!(install(conn, &version2, update(false, false), &app)
                .await
                .is_err());
            install(conn, &version2, update(true, false), &app)
                .await
                .unwrap();
            let tampered = example(
                &id,
                &iri,
                "boolean",
                "1.0.0",
                &["profile", "presentation"],
                "\n",
            );
            assert!(install(conn, &tampered, update(false, false), &app)
                .await
                .is_err());
            install(conn, &version2, update(false, false), &app)
                .await
                .unwrap();
            let count = outbox::table
                .filter(outbox::event_type.eq("extensions.changed"))
                .filter(outbox::object_id.eq(&id))
                .count()
                .get_result::<i64>(conn)
                .await
                .unwrap();
            assert_eq!(count, 4);
            Err(diesel::result::Error::RollbackTransaction)
        })
        .await;
    assert!(matches!(
        result,
        Err(diesel::result::Error::RollbackTransaction)
    ));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn operations_points_follow_approval_disable_and_uninstall() {
    use crate::extensions::OperationsPoint;
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    let result = conn.transaction::<(), diesel::result::Error, _>(async |conn| {
        let id = format!("test.ops.a{}", Uuid::new_v4().simple());
        let app = url::Url::parse("https://app.example.org").unwrap();
        let manifest = json!({"manifest_version":1,"id":id,"version":"1.0.0","name":"operations","license":"MIT",
            "capabilities":["admin-node-load","registration-capacity"],"operations":["registration.capacity/v1","admin.node-load/v1"]});
        let b = Bundle::load(manifest.to_string().as_bytes(), |_| panic!("no guest artifacts")).unwrap();
        let listed = |items: Vec<crate::contracts::extension_admin::Package>| items.into_iter().find(|p| p.id == id).map(|p| p.operations);
        install(conn, &b, Action::Install { approve: &["admin-node-load".into()] }, &app).await.unwrap();
        assert_eq!(listed(super::super::list_installed(conn).await.unwrap()), Some(vec![OperationsPoint::NodeLoad]));
        assert!(uninstall(conn, &id, "outdated").await.is_err());
        set_enabled(conn, &id, &b.digest, false).await.unwrap();
        assert_eq!(listed(super::super::list_installed(conn).await.unwrap()), Some(vec![]));
        uninstall(conn, &id, &b.digest).await.unwrap();
        assert_eq!(listed(super::super::list_installed(conn).await.unwrap()), None);
        let modified = Bundle::load(format!("{manifest}\n").as_bytes(), |_| unreachable!()).unwrap();
        assert!(install(conn, &modified, Action::Install { approve: &[] }, &app).await.is_err(), "immutable version pins survive uninstall");
        Err(diesel::result::Error::RollbackTransaction)
    }).await;
    assert!(matches!(
        result,
        Err(diesel::result::Error::RollbackTransaction)
    ));
}

fn editor(id: &str, version: &str, url: &str) -> Bundle {
    let manifest = json!({
        "manifest_version": 1, "id": id, "version": version, "name": "Fixture editor", "license": "MIT",
        "capabilities": ["composer", "profile"],
        "webapp": {"actions": [{
            "point": "composer.attachment/v1", "label": "Draw", "icon": "brush",
            "protocol": "attachment-editor/v1", "url": url
        }]}
    });
    Bundle::load(manifest.to_string().as_bytes(), |_| {
        panic!("declarative action unexpectedly loaded code")
    })
    .unwrap()
}

async fn listed(conn: &mut AsyncPgConnection, app: &url::Url, id: &str) -> Option<String> {
    active_attachment_actions(conn, app)
        .await
        .unwrap()
        .into_iter()
        .find(|action| action.id == id)
        .map(|action| action.url)
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn declarative_attachment_install_update_and_revocation() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    let result = conn
        .transaction::<(), diesel::result::Error, _>(async |conn| {
            let token = Uuid::now_v7().simple().to_string();
            let id = format!("org.example.editor-{token}");
            let unapproved = format!("org.example.no-editor-{token}");
            let app = url::Url::parse("https://app.example.org").unwrap();
            let new_app = url::Url::parse("https://app.example.net").unwrap();
            let old_url = "https://editor.example.net/draw/";
            let new_url = "https://editor.example.net/paint/";
            let v1 = editor(&id, "1.0.0", old_url);
            let v2 = editor(&id, "2.0.0", new_url);
            let fresh = || Action::Install { approve: &[] };

            assert!(install(conn, &v1, fresh(), &new_app).await.is_err());
            install(conn, &v1, fresh(), &app).await.unwrap();
            assert_eq!(listed(conn, &app, &id).await.as_deref(), Some(old_url));
            assert_eq!(listed(conn, &new_app, &id).await, None);
            install(
                conn,
                &editor(&unapproved, "1.0.0", old_url),
                Action::Install {
                    approve: &["profile".to_owned()],
                },
                &app,
            )
            .await
            .unwrap();
            assert_eq!(listed(conn, &app, &unapproved).await, None);

            set_enabled(conn, &id, &v1.digest, false).await.unwrap();
            assert_eq!(listed(conn, &app, &id).await, None);
            install(conn, &v1, fresh_provision(), &app).await.unwrap();
            assert_eq!(listed(conn, &app, &id).await, None);

            assert!(install(conn, &v2, update(true, false), &app).await.is_err());
            install(conn, &v2, update(false, true), &app).await.unwrap();
            assert_eq!(listed(conn, &app, &id).await, None);
            install(conn, &v1, fresh_provision(), &app).await.unwrap();
            assert!(set_enabled(conn, &id, &v1.digest, true).await.is_err());
            set_enabled(conn, &id, &v2.digest, true).await.unwrap();
            assert_eq!(listed(conn, &app, &id).await.as_deref(), Some(new_url));

            let v3 = example(
                &id,
                &format!("https://example.org/ns#{token}"),
                "boolean",
                "3.0.0",
                &["profile"],
                "",
            );
            install(conn, &v3, update(false, false), &app)
                .await
                .unwrap();
            assert_eq!(listed(conn, &app, &id).await, None);
            Err(diesel::result::Error::RollbackTransaction)
        })
        .await;
    assert!(matches!(
        result,
        Err(diesel::result::Error::RollbackTransaction)
    ));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn active_widget_catalog_respects_approval_and_preserves_disabled_provision() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    let result = conn
        .transaction::<(), diesel::result::Error, _>(async |conn| {
            let app = url::Url::parse("https://app.example.org").unwrap();
            let id = format!("org.example.clock-{}", Uuid::now_v7().simple());
            let mut manifest: serde_json::Value =
                serde_json::from_slice(include_bytes!("fixtures/deck-clock-v1.json")).unwrap();
            manifest["id"] = json!(id);
            manifest["capabilities"] = json!(["profile", "deck-widget"]);
            let load = |manifest: &serde_json::Value| {
                Bundle::load(manifest.to_string().as_bytes(), |_| {
                    Ok(include_bytes!("fixtures/clock-v1.json").as_slice().into())
                })
                .unwrap()
            };

            let approved = load(&manifest);
            install(conn, &approved, fresh_provision(), &app)
                .await
                .unwrap();
            let widget_id = format!("{id}/local-clock");
            let visible = active_deck_widgets(conn, false)
                .await
                .unwrap()
                .into_iter()
                .find(|widget| widget.id == widget_id)
                .unwrap();
            assert_eq!(visible.module.period_ms(), Some(1_000));
            let stored = packages::table
                .find(&id)
                .select(packages::manifest)
                .first::<serde_json::Value>(conn)
                .await?;
            assert!(stored.pointer("/webapp/widgets").is_none());

            set_enabled(conn, &id, &approved.digest, false)
                .await
                .unwrap();
            install(conn, &approved, fresh_provision(), &app)
                .await
                .unwrap();
            assert!(!active_deck_widgets(conn, false)
                .await
                .unwrap()
                .iter()
                .any(|widget| widget.id == widget_id));

            manifest["id"] = json!(format!("{id}-denied"));
            let unapproved = load(&manifest);
            install(
                conn,
                &unapproved,
                Action::Install {
                    approve: &["profile".into()],
                },
                &app,
            )
            .await
            .unwrap();
            assert!(!active_deck_widgets(conn, false)
                .await
                .unwrap()
                .iter()
                .any(|widget| widget.id.starts_with(&unapproved.manifest.id)));
            Err(diesel::result::Error::RollbackTransaction)
        })
        .await;
    assert!(matches!(
        result,
        Err(diesel::result::Error::RollbackTransaction)
    ));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn default_server_status_catalog_requires_admin_and_active_approval() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let app = url::Url::parse("https://app.example.org").unwrap();
    let pack = Bundle::builtin_server_status().unwrap();
    let id = SERVER_STATUS_PACK;
    let key = format!("{id}/fleet");
    provision_builtin(&mut conn, &app, id, Bundle::builtin_server_status, None)
        .await
        .unwrap();

    let admin = active_deck_widgets(&mut conn, true).await.unwrap();
    assert!(admin
        .iter()
        .any(|item| item.id == key && item.digest == pack.digest));
    let member = active_deck_widgets(&mut conn, false).await.unwrap();
    assert!(!member.iter().any(|item| item.id == key));

    set_enabled(&mut conn, id, &pack.digest, false)
        .await
        .unwrap();
    provision_builtin(&mut conn, &app, id, Bundle::builtin_server_status, None)
        .await
        .unwrap();
    assert!(!active_deck_widgets(&mut conn, true)
        .await
        .unwrap()
        .iter()
        .any(|item| item.id == key));

    set_enabled(&mut conn, id, &pack.digest, true)
        .await
        .unwrap();
    diesel::update(packages::table.find(id))
        .set(packages::approved.eq(Vec::<String>::new()))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(!active_deck_widgets(&mut conn, true)
        .await
        .unwrap()
        .iter()
        .any(|item| item.id == key));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn local_note_text_opt_in_cannot_survive_an_unrelated_package_replacement() {
    use crate::server::extensions::active_web_descriptors;
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let app = url::Url::parse("https://app.example.org").unwrap();
    let id = format!("org.example.display-{}", Uuid::now_v7().simple());
    let mut manifest: serde_json::Value =
        serde_json::from_slice(include_bytes!("../../../../plugins/iscat/manifest.json")).unwrap();
    manifest["id"] = json!(id);
    let load = |manifest: &serde_json::Value| {
        Bundle::load(manifest.to_string().as_bytes(), |_| {
            Ok(include_bytes!(concat!(env!("OUT_DIR"), "/iscat.wasm"))
                .as_slice()
                .into())
        })
        .unwrap()
    };
    let current = load(&manifest);
    install(&mut conn, &current, fresh_provision(), &app)
        .await
        .unwrap();
    let entry = async |conn: &mut AsyncPgConnection| {
        active_web_descriptors(conn)
            .await
            .unwrap()
            .into_iter()
            .find(|entry| entry.id == id)
    };
    assert!(entry(&mut conn).await.unwrap().local_note_text);
    let stored = packages::table
        .find(&id)
        .select(packages::manifest)
        .first::<serde_json::Value>(&mut conn)
        .await
        .unwrap();
    assert!(stored.pointer("/webapp/local_note_text").is_none());
    set_enabled(&mut conn, &id, &current.digest, false)
        .await
        .unwrap();
    assert!(entry(&mut conn).await.is_none());
    set_enabled(&mut conn, &id, &current.digest, true)
        .await
        .unwrap();

    // Simulate the catalog write of an older server: it cannot clear new columns.
    manifest["webapp"]
        .as_object_mut()
        .unwrap()
        .remove("local_note_text");
    manifest["version"] = json!("0.1.0");
    let replacement = load(&manifest);
    diesel::update(packages::table.find(&id))
        .set((
            packages::digest.eq(&replacement.digest),
            packages::manifest.eq(manifest),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(!entry(&mut conn).await.unwrap().local_note_text);
}

fn legacy_deck_pack(padding: &[u8]) -> Bundle {
    let manifest = include_bytes!("fixtures/deck-clock-v1.json");
    Bundle::load(&[manifest.as_slice(), padding].concat(), |_| {
        Ok(include_bytes!("fixtures/clock-v1.json").as_slice().into())
    })
    .unwrap()
}

#[test]
fn legacy_builtin_digest_matches_the_shipped_v1_bytes() {
    let pristine = legacy_deck_pack(b"");
    assert_eq!(pristine.digest, BUILTIN_DECK_PACK_V1_DIGEST);
    assert_ne!(legacy_deck_pack(b"\n").digest, pristine.digest);
}

async fn installed_deck_pack(conn: &mut AsyncPgConnection) -> Installed {
    packages::table
        .find(BUILTIN_DECK_PACK)
        .select(Installed::as_select())
        .first(conn)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn builtin_deck_pack_provision_updates_only_pristine_installations() {
    use diesel::result::Error::RollbackTransaction;

    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    let result = conn
        .transaction::<(), diesel::result::Error, _>(async |conn| {
            let app = url::Url::parse("https://app.example.org").unwrap();
            let legacy = legacy_deck_pack(b"");
            let current = Bundle::builtin_deck_pack().unwrap();
            let custom_result = conn
                .transaction::<(), diesel::result::Error, _>(async |conn| {
                    let custom = legacy_deck_pack(b"\n");
                    install(conn, &custom, Action::Install { approve: &[] }, &app)
                        .await
                        .unwrap();
                    provision_deck_pack(conn, &app).await.unwrap();
                    assert_eq!(installed_deck_pack(conn).await.digest, custom.digest);
                    Err(RollbackTransaction)
                })
                .await;
            assert!(matches!(custom_result, Err(RollbackTransaction)));

            install(conn, &legacy, fresh_provision(), &app)
                .await
                .unwrap();
            let pinned_result = conn
                .transaction::<(), diesel::result::Error, _>(async |conn| {
                    diesel::insert_into(pins::table)
                        .values((
                            pins::id.eq(BUILTIN_DECK_PACK),
                            pins::version.eq(&current.manifest.version),
                            pins::digest.eq("0".repeat(64)),
                        ))
                        .execute(conn)
                        .await?;
                    provision_deck_pack(conn, &app).await.unwrap();
                    assert_eq!(installed_deck_pack(conn).await.digest, legacy.digest);
                    Err(RollbackTransaction)
                })
                .await;
            assert!(matches!(pinned_result, Err(RollbackTransaction)));

            set_enabled(conn, BUILTIN_DECK_PACK, &legacy.digest, false)
                .await
                .unwrap();
            let disabled = installed_deck_pack(conn).await;
            provision_deck_pack(conn, &app).await.unwrap();
            provision_deck_pack(conn, &app).await.unwrap();
            let upgraded = installed_deck_pack(conn).await;
            assert_eq!(upgraded.digest, current.digest);
            assert_eq!(upgraded.approved, disabled.approved);
            assert_eq!(upgraded.generation, disabled.generation);
            assert!(!upgraded.enabled);

            set_enabled(conn, BUILTIN_DECK_PACK, &upgraded.digest, true)
                .await
                .unwrap();
            let catalog: Vec<_> = active_deck_widgets(conn, false)
                .await
                .unwrap()
                .into_iter()
                .filter_map(|widget| {
                    widget
                        .id
                        .strip_prefix("io.github.nyabia.deck-clock/")
                        .map(str::to_owned)
                })
                .collect();
            assert_eq!(
                catalog,
                ["local-clock", "monthly-calendar", "app-shortcuts"]
            );

            install(conn, &legacy, update(false, false), &app)
                .await
                .unwrap();
            provision_deck_pack(conn, &app).await.unwrap();
            assert_eq!(installed_deck_pack(conn).await.digest, legacy.digest);
            Err(RollbackTransaction)
        })
        .await;
    assert!(matches!(result, Err(RollbackTransaction)));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn compose_snapshot_locks_out_catalog_writers_until_commit() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut reader = AsyncPgConnection::establish(&url).await.unwrap();
    let mut writer = AsyncPgConnection::establish(&url).await.unwrap();
    let lock = || {
        catalog::table
            .find(true)
            .select(catalog::singleton)
            .for_update()
            .skip_locked()
    };
    reader
        .transaction::<_, db::TransactionError, _>(async |conn| {
            crate::server::extensions::active_compose_descriptors(conn).await?;
            assert!(lock()
                .first::<bool>(&mut writer)
                .await
                .optional()?
                .is_none());
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        lock().first::<bool>(&mut writer).await.optional().unwrap(),
        Some(true)
    );
}
