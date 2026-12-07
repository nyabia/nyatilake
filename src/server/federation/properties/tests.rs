use super::*;
use crate::server::federation::context;

const AS: &str = "https://www.w3.org/ns/activitystreams";
const VOCAB: &str = "https://test.invalid/actor-vocab#";
const LABEL: &str = "https://test.invalid/actor-vocab#label";
const FLAG: &str = "https://test.invalid/actor-vocab#flag";
const DORMANT: &str = "https://test.invalid/actor-vocab#dormant";

fn declarations() -> Declarations {
    BTreeMap::from([
        (CAT_IRI.into(), (PropertyKind::Boolean, None)),
        (
            LABEL.into(),
            (PropertyKind::String, Some("demoLabel".into())),
        ),
        (FLAG.into(), (PropertyKind::Boolean, None)),
    ])
}

#[test]
fn misskey_welcome_is_public_bounded_and_removed_on_refresh() {
    let declared = Declarations::from([(FOLLOW_WELCOME.into(), (PropertyKind::String, None))]);
    let message = "냥".repeat(256);
    let mut actor = json!({"type":"Person", "@context":[AS]});
    emit(&mut actor, &json!({(FOLLOW_WELCOME):message}), &declared);
    context::validate(&actor).unwrap();
    let stored = Value::Object(extract(&actor, &declared));
    assert_eq!(stored[FOLLOW_WELCOME], message);
    for value in [
        Value::Null,
        json!("  "),
        json!("냥".repeat(257)),
        json!(["not public text"]),
    ] {
        actor["_misskey_followedMessage"] = value;
        assert_eq!(refresh(stored.clone(), &actor, &declared), json!({}));
    }
}

#[test]
fn declared_scalars_use_iris_not_remote_key_spelling() {
    let mut actor = json!({
        "@context": [AS, {"demo": VOCAB, "other": VOCAB,
            "spelling": {"@id": "demo:label"}, "notDeclared": "demo:unknown"}],
        "type": "Person", "name": "plain name", "spelling": "value",
        "other:label": "value", "other:flag": false, "notDeclared": "opaque",
        "isCat": true
    });
    let declared = declarations();
    context::validate(&actor).unwrap();
    let expected = json!({(LABEL): "value", (FLAG): false, (CAT_IRI): true});
    assert_eq!(Value::Object(extract(&actor, &declared)), expected);

    // A conflicting spelling cannot win because of lexical key order.
    for (left, right) in [("value", "other"), ("other", "value")] {
        actor["spelling"] = json!(left);
        actor["other:label"] = json!(right);
        assert_eq!(
            Value::Object(extract(&actor, &declared)),
            json!({(FLAG): false, (CAT_IRI): true})
        );
    }
    actor["type"] = json!("Service");
    assert!(extract(&actor, &declared).is_empty());
}

#[test]
fn active_person_scope_controls_only_its_declared_scalar() {
    let mut actor = json!({
        "@context": [AS, {
            "as": "https://www.w3.org/ns/activitystreams#", "alias": FLAG,
            "Person": {"@id": "as:Person", "@context": {"alias": LABEL}}
        }],
        "type": "Person", "alias": "visible"
    });
    context::validate(&actor).unwrap();
    assert_eq!(
        Value::Object(extract(&actor, &declarations())),
        json!({(LABEL): "visible"})
    );
    actor["@context"][1]["Person"]["@context"]["alias"] = json!({"@id": LABEL, "@type": "@json"});
    context::validate(&actor).unwrap();
    assert!(extract(&actor, &declarations()).is_empty());
}

#[test]
fn full_refresh_removes_absent_or_invalid_declared_values_only() {
    let stored = json!({(LABEL): "old", (FLAG): false, (DORMANT): "retained", (CAT_IRI): true});
    let mut actor = json!({
        "@context": [AS, {"link": {"@id": LABEL, "@type": "@id"}}],
        "type": "Person", "link": "https://peer.invalid/value", (FLAG): "false"
    });
    context::validate(&actor).unwrap();
    assert_eq!(
        refresh(stored.clone(), &actor, &declarations()),
        json!({(DORMANT): "retained"})
    );
    actor[LABEL] = json!("a".repeat(1025));
    assert_eq!(
        refresh(stored, &actor, &declarations()),
        json!({(DORMANT): "retained"})
    );
}

#[test]
fn projected_person_only_emits_active_typed_values_and_legacy_cat() {
    let stored = json!({
        (LABEL): "public", (FLAG): "wrong type", (CAT_IRI): false, (DORMANT): "disabled",
        "https://www.w3.org/ns/activitystreams#inbox": "protected",
        "https://test.invalid/raw": {"secret": "opaque"}
    });
    let mut actor = json!({"@context": [AS], "type": "Person"});
    emit(&mut actor, &stored, &declarations());
    context::validate(&actor).unwrap();
    assert_eq!(actor["isCat"], false);
    assert_eq!(actor["demoLabel"], "public");
    assert!(actor.get(DORMANT).is_none());
    assert!(actor.get(FLAG).is_none());
    assert_eq!(
        Value::Object(extract(&actor, &declarations())),
        json!({(LABEL): "public", (CAT_IRI): false})
    );
    let projected = public_projection(&stored);
    assert!(!projected.contains_key("https://www.w3.org/ns/activitystreams#inbox"));
    assert!(!projected.contains_key("https://test.invalid/raw"));
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn rolling_cat_bridge_preserves_shared_values_and_revisions() {
    use crate::server::schema::accounts as a;
    use diesel::prelude::*;
    use diesel_async::{AsyncConnection, RunQueryDsl};

    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    assert!(url::Url::parse(&url).unwrap().path().contains("test"));
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let id = "rolling_cat_bridge";
    let columns = (a::is_cat, a::extension_properties, a::extension_revision);
    type Snapshot = (bool, Value, i64);
    let state = diesel::insert_into(a::table)
        .values((
            a::id.eq(id),
            a::username.eq(id),
            a::display_name.eq(id),
            a::password_hash.eq("!"),
            a::is_cat.eq(true),
        ))
        .returning(columns)
        .get_result::<Snapshot>(&mut conn)
        .await
        .unwrap();
    assert_eq!(state, (true, json!({(CAT_IRI): true}), 0));

    let shared = json!({(CAT_IRI): true, (LABEL): "not a cat alias"});
    let updated = diesel::update(a::table.find(id))
        .set(a::extension_properties.eq(&shared))
        .returning(columns)
        .get_result::<Snapshot>(&mut conn)
        .await
        .unwrap();
    assert_eq!(updated, (true, shared, 1));

    let legacy_write = diesel::update(a::table.find(id))
        .set(a::is_cat.eq(false))
        .returning(columns)
        .get_result::<Snapshot>(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        legacy_write,
        (
            false,
            json!({(CAT_IRI): false, (LABEL): "not a cat alias"}),
            2
        )
    );

    let new_write = diesel::update(a::table.find(id))
        .set(a::extension_properties.eq(json!({(CAT_IRI): true, (LABEL): "not a cat alias"})))
        .returning(columns)
        .get_result::<Snapshot>(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        new_write,
        (
            true,
            json!({(CAT_IRI): true, (LABEL): "not a cat alias"}),
            3
        )
    );

    let remaining = json!({(LABEL): "not a cat alias"});
    let removed = diesel::update(a::table.find(id))
        .set(a::extension_properties.eq(&remaining))
        .returning(columns)
        .get_result::<Snapshot>(&mut conn)
        .await
        .unwrap();
    assert_eq!(removed, (false, remaining, 4));

    let unrelated = diesel::update(a::table.find(id))
        .set(a::display_name.eq("Renamed"))
        .returning(columns)
        .get_result::<Snapshot>(&mut conn)
        .await
        .unwrap();
    assert_eq!(unrelated, removed);
}
