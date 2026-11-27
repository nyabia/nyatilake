use super::*;
use serde_json::{json, Value};

fn fixture() -> Value {
    json!({
        "manifest_version": 1, "id": "org.example.schema", "name": "Schema",
        "version": "1.0.0", "license": "MIT", "capabilities": ["profile"], "webapp": {},
        "federation": {"properties": [{
            "on": "Person", "iri": "https://example.test/ns#badge", "type": "string", "label": "Badge"
        }]}
    })
}

fn parse(value: &Value) -> anyhow::Result<Manifest> {
    Manifest::parse(&serde_json::to_vec(value).unwrap())
}

#[test]
fn schema_only_and_ear_declarations_are_real_packages() {
    let mut value = fixture();
    assert!(parse(&value).is_ok());
    value["webapp"] = json!({"avatar_ears": true, "when": {"iri": "https://example.test/ns#badge", "equals": "cat"}});
    assert!(parse(&value).is_err());
    value["capabilities"] = json!(["profile", "presentation"]);
    assert!(parse(&value).is_ok());
    value["webapp"]["when"]["equals"] = json!(true);
    assert!(parse(&value).is_err());
    value["webapp"]["when"]["iri"] = json!("https://example.test/ns#notDeclared");
    assert!(parse(&value).is_err());
}

#[test]
fn manifest_rejects_unapproved_surface_and_path_escape() {
    for (field, value) in [
        ("id", json!("org.Example")), ("id", json!("example.-test")),
        ("version", json!("01.2.3")), ("version", json!("1.0")),
        ("capabilities", json!(["profile", "profile"])), ("capabilities", json!(["profile", "network"])),
        ("capabilities", json!([])),
        ("license", json!("not-an-spdx-license")),
        ("webapp", json!({"actions": []})),
    ] {
        let mut manifest = fixture();
        manifest[field] = value;
        assert!(parse(&manifest).is_err(), "accepted invalid {field}: {manifest}");
    }
    for path in ["../pack.wasm", "bin/../pack.wasm", "\\pack.wasm", "/pack.wasm", "pack.js"] {
        let mut manifest = fixture();
        manifest["capabilities"] = json!(["profile", "presentation"]);
        manifest["webapp"] = json!({"module": path});
        assert!(parse(&manifest).is_err(), "accepted invalid path {path}");
    }
    assert!(Manifest::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]).is_err());
}

#[test]
fn properties_cannot_claim_fixed_activitypub_meanings() {
    for (iri, term) in [
        ("https://www.w3.org/ns/activitystreams#name", None),
        ("https://WWW.W3.ORG/ns/activitystreams#name", None),
        ("https://w3id.org/security#publicKey", None),
        ("https://misskey-hub.net/ns#_misskey_quote", None),
        ("https://example.test/ns#badge", Some("preferredUsername")),
        ("https://example.test/ns#badge", Some("isCat")),
        ("https://example.test/ns#badge", Some("@id")),
        ("https://misskey-hub.net/ns#isCat", None),
    ] {
        let mut manifest = fixture();
        let property = &mut manifest["federation"]["properties"][0];
        property["iri"] = json!(iri);
        property["term"] = json!(term);
        assert!(parse(&manifest).is_err(), "accepted protected meaning {iri} / {term:?}");
    }
    let mut manifest = fixture();
    manifest["federation"]["properties"] = json!([
        {"on":"Person", "iri": CAT_IRI, "type":"boolean", "term":"isCat"},
        {"on":"Person", "iri":"https://misskey-hub.net/ns#newBadge", "type":"string"}
    ]);
    assert!(parse(&manifest).is_ok());
}

#[test]
fn declaration_cannot_repeat_an_iri_or_a_legacy_term() {
    let mut manifest = fixture();
    let property = &mut manifest["federation"]["properties"][0];
    property["term"] = json!("badge");
    let mut duplicate = property.clone();
    let properties = manifest["federation"]["properties"].as_array_mut().unwrap();
    properties.push(duplicate.clone());
    assert!(parse(&manifest).is_err());

    duplicate["iri"] = json!("https://other.test/ns#badge");
    manifest["federation"]["properties"][1] = duplicate;
    assert!(parse(&manifest).is_err());
}
