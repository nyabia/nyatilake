use super::*;
use crate::server::federation::context;

#[test]
fn mastodon_attachments_preserve_real_url_not_verification() {
    let actor = context::parse(br#"{
        "@context": ["https://www.w3.org/ns/activitystreams", {"schema":"http://schema.org#", "PropertyValue":"schema:PropertyValue", "value":"schema:value"}],
        "id":"https://mastodon.example/users/gargron", "type":"Person",
        "name":"A display name", "summary":"<p>A distinct biography</p>",
        "attachment":[
            {"type":"IdentityProof","name":"ignore","value":"proof"},
            {"type":"PropertyValue","name":"Homepage","value":"<a href=\"https://example.org/?x=1&amp;y=2\" rel=\"me nofollow noopener noreferrer\" target=\"_blank\"><span class=\"invisible\">https://</span><span>example.org</span></a>","verified_at":"2026-11-23T12:34:56Z"},
            {"type":"PropertyValue","name":"Unsafe","value":"<a href=\"java&#x09;script:evil\" onclick=\"evil()\">label</a><img src=\"https://example.org/tracker\"><script>hidden</script>"}
        ]
    }"#).unwrap();
    let fields = project(&actor).unwrap();
    assert_eq!(
        fields,
        vec![
            ProfileField {
                name: "Homepage".into(),
                value: vec![ProfileFieldPart {
                    text: "https://example.org".into(),
                    href: Some("https://example.org/?x=1&y=2".into()),
                }]
            },
            ProfileField {
                name: "Unsafe".into(),
                value: vec![ProfileFieldPart {
                    text: "label".into(),
                    href: None,
                }]
            },
        ]
    );
    assert_eq!(actor["attachment"][0]["type"], "IdentityProof");
}

#[test]
fn misskey_attachment_singleton_and_reset_are_distinct_from_linked_data() {
    let actor = json!({"attachment": {
        "type":"PropertyValue", "name":"웹사이트", "value":"<a href=\"https://example.org/\" rel=\"me nofollow noopener\" target=\"_blank\">https://example.org</a> 🦁"
    }});
    let fields = project(&actor).unwrap();
    assert_eq!(fields[0].name, "웹사이트");
    assert_eq!(
        fields[0].value[0].href.as_deref(),
        Some("https://example.org/")
    );
    assert_eq!(fields[0].value[1].text, " 🦁");
    for actor in [
        json!({}),
        json!({"attachment":null}),
        json!({"attachment":[]}),
    ] {
        assert_eq!(project(&actor), Some(vec![]));
    }
    assert_eq!(
        project(&json!({"attachment":"https://example.org/collection"})),
        None
    );
}

#[test]
fn schema_value_names_and_remote_field_budget_keep_valid_order() {
    let actor = json!({"@context":["https://www.w3.org/ns/activitystreams", {
        "schema":"https://schema.org/", "PropertyValue":"https://schema.org/PropertyValue", "value":"https://schema.org/value"
    }], "attachment":[
        {"type":"PropertyValue", "name":"not the summary", "summary":"value is absent"},
        {"type":"PropertyValue", "name":"ignored", "value":"x".repeat(MAX_HTML_BYTES + 1)},
        {"type":"https://schema.org/PropertyValue", "name":"첫째", "https://schema.org/value":"🦁".repeat(256)},
        {"type":"PropertyValue", "name":"둘째", "value":"A &amp; B"},
        {"type":"PropertyValue", "name":"셋째", "value":"https://example.org"},
        {"type":"PropertyValue", "name":"넷째", "value":"value"},
        {"type":"PropertyValue", "name":"fifth", "value":"value"}
    ]});
    context::validate(&actor).unwrap();
    let fields = project(&actor).unwrap();
    assert_eq!(
        fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        vec!["첫째", "둘째", "셋째", "넷째"]
    );
    assert_eq!(fields[0].value[0].text, "🦁".repeat(255));
    assert_eq!(fields[1].value[0].text, "A & B");
    assert_eq!(
        fields[2].value[0].href.as_deref(),
        Some("https://example.org")
    );
}

#[test]
fn outgoing_fields_escape_text_announce_rel_me_and_preserve_other_attachments() {
    let mut actor = json!({
        "@context":["https://www.w3.org/ns/activitystreams", {"isCat":"misskey:isCat"}],
        "isCat": true, "name":"Display name", "summary":"Bio",
        "attachment":[{"type":"IdentityProof", "name":"unchanged"}, {"type":"PropertyValue", "name":"old", "value":"old"}]
    });
    emit(
        &mut actor,
        vec![
            ProfileFieldInput {
                name: "URL".into(),
                value: "내 웹사이트 (https://example.org/?a=1&b=2).".into(),
            },
            ProfileFieldInput {
                name: "설명".into(),
                value: "<b>raw</b> & keep 🦁".into(),
            },
        ],
    );
    context::validate(&actor).unwrap();
    assert_eq!(
        actor["attachment"][0],
        json!({"type":"IdentityProof", "name":"unchanged"})
    );
    assert_eq!(actor["attachment"][1]["name"], "URL");
    assert_eq!(actor["attachment"][1]["value"], "내 웹사이트 (<a href=\"https://example.org/?a=1&amp;b=2\" rel=\"me nofollow noopener noreferrer\">https://example.org/?a=1&amp;b=2</a>).");
    assert_eq!(
        actor["attachment"][2]["value"],
        "&lt;b&gt;raw&lt;/b&gt; &amp; keep 🦁"
    );
    assert_eq!(actor["name"], "Display name");
    assert_eq!(actor["summary"], "Bio");
    assert_eq!(actor["isCat"], true);
    assert_eq!(actor["@context"][2]["value"], "schema:value");
    let fields = project(&actor).unwrap();
    assert_eq!(fields[1].value[0].text, "<b>raw</b> & keep 🦁");

    let mut empty = json!({"@context":["https://www.w3.org/ns/activitystreams"],"attachment": {"type":"PropertyValue", "name":"old", "value":"old"}});
    emit(&mut empty, Vec::new());
    assert_eq!(empty["attachment"], json!([]));
}

#[test]
fn long_link_labels_are_bounded_without_retargeting_the_url() {
    let href = format!("https://example.org/{}", "a".repeat(300));
    let parts = project_value(&href).unwrap();
    assert_eq!(parts[0].href.as_deref(), Some(href.as_str()));
    assert_eq!(parts[0].text.len(), PROFILE_FIELD_LENGTH);
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn canonical_remote_refresh_replaces_fields_and_preserves_unrelated_raw_attachments() {
    use crate::server::{db, federation::actor, profile_fields, schema::federation_actors};
    use diesel::prelude::*;
    use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    let mut person = json!({
        "@context":["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1", {
            "schema":"http://schema.org#", "PropertyValue":"schema:PropertyValue", "value":"schema:value"
        }],
        "id":"https://field-refresh.example/users/test", "type":"Person", "preferredUsername":"test",
        "inbox":"https://field-refresh.example/users/test/inbox", "name":"Not a field label",
        "summary":"<p>Not a field value</p>",
        "publicKey":{"id":"https://field-refresh.example/users/test#key","owner":"https://field-refresh.example/users/test","publicKeyPem":"PEM fixture"},
        "attachment":[{"type":"PropertyValue","name":"사이트","value":"<a href=\"https://example.org\" rel=\"me\">Website</a>"},
            {"type":"Document","mediaType":"image/png","url":"https://field-refresh.example/document.png"}]
    });
    let uri = url::Url::parse(person["id"].as_str().unwrap()).unwrap();
    let actor = actor::store_person_in(&mut conn, &person, &uri)
        .await
        .unwrap();
    let fields = profile_fields::for_profile(&mut conn, &actor.account_id, false)
        .await
        .unwrap();
    assert_eq!(fields[0].name, "사이트");
    assert_eq!(
        fields[0].value[0].href.as_deref(),
        Some("https://example.org")
    );

    person["attachment"] = json!("https://field-refresh.example/linked-attachments");
    actor::store_person_in(&mut conn, &person, &uri)
        .await
        .unwrap();
    assert_eq!(
        profile_fields::for_profile(&mut conn, &actor.account_id, false)
            .await
            .unwrap(),
        fields
    );

    person["attachment"] = json!([{"type":"Document","mediaType":"image/png","url":"https://field-refresh.example/document.png"}]);
    actor::store_person_in(&mut conn, &person, &uri)
        .await
        .unwrap();
    assert!(
        profile_fields::for_profile(&mut conn, &actor.account_id, false)
            .await
            .unwrap()
            .is_empty()
    );
    let raw = federation_actors::table
        .find(&actor.account_id)
        .select(federation_actors::raw_json)
        .get_result::<Value>(&mut conn)
        .await
        .unwrap();
    assert_eq!(raw["attachment"], person["attachment"]);
}
