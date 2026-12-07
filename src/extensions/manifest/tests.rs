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
fn local_note_text_requires_a_presentation_module_and_capability() {
    let mut value = fixture();
    value["webapp"] = json!({"module": "display.wasm", "local_note_text": true});
    assert!(parse(&value).is_err());
    value["capabilities"] = json!(["presentation", "profile"]);
    assert!(parse(&value).unwrap().webapp.unwrap().local_note_text);
    value["webapp"].as_object_mut().unwrap().remove("module");
    assert!(parse(&value).is_err());
    value["webapp"] = json!({"module": "remote.wasm"});
    assert!(!parse(&value).unwrap().webapp.unwrap().local_note_text);
}

#[test]
fn manifest_rejects_unapproved_surface_and_path_escape() {
    for (field, value) in [
        ("id", json!("org.Example")),
        ("id", json!("example.-test")),
        ("version", json!("01.2.3")),
        ("version", json!("1.0")),
        ("capabilities", json!(["profile", "profile"])),
        ("capabilities", json!(["profile", "network"])),
        ("capabilities", json!([])),
        ("license", json!("not-an-spdx-license")),
        ("webapp", json!({"script": "pack.js"})),
    ] {
        let mut manifest = fixture();
        manifest[field] = value;
        assert!(
            parse(&manifest).is_err(),
            "accepted invalid {field}: {manifest}"
        );
    }
    for path in [
        "../pack.wasm",
        "bin/../pack.wasm",
        "\\pack.wasm",
        "/pack.wasm",
        "pack.js",
    ] {
        let mut manifest = fixture();
        manifest["capabilities"] = json!(["profile", "presentation"]);
        manifest["webapp"] = json!({"module": path});
        assert!(parse(&manifest).is_err(), "accepted invalid path {path}");
    }
    assert!(Manifest::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]).is_err());
}

#[test]
fn attachment_action_requires_a_supported_point_capability_and_editor() {
    let bundled: Value =
        serde_json::from_slice(include_bytes!("../../../plugins/nyatidraw/manifest.json")).unwrap();
    let manifest = parse(&bundled).unwrap();
    assert!(manifest.server.is_none());
    assert!(manifest.webapp.as_ref().unwrap().module.is_none());
    assert!(manifest.attachment().unwrap().editor().is_some());
    for (field, value) in [
        ("point", json!("composer.submit/v1")),
        ("protocol", json!("attachment-editor/v2")),
        ("label", json!("  ")),
        ("icon", json!("package.svg")),
        ("url", json!("http://draw.example.org/editor")),
        ("url", json!("https://draw.example.org@not-the-editor.org/")),
        ("url", json!("https://@draw.example.org/")),
        ("url", json!("https:///draw.example.org/")),
        ("url", json!("https://127.0.0.1/editor")),
        ("script", json!("adapter.js")),
    ] {
        let mut invalid = bundled.clone();
        invalid["webapp"]["actions"][0][field] = value;
        assert!(
            parse(&invalid).is_err(),
            "accepted invalid {field}: {invalid}"
        );
    }

    let mut invalid = bundled.clone();
    invalid["capabilities"] = json!(["presentation"]);
    assert!(parse(&invalid).is_err());
    invalid = bundled;
    let actions = invalid["webapp"]["actions"].as_array_mut().unwrap();
    actions.push(actions[0].clone());
    assert!(parse(&invalid).is_err());
}

#[test]
fn deck_widget_declarations_require_the_capability_and_unique_local_assets() {
    let bundled: Value =
        serde_json::from_slice(include_bytes!("../../../plugins/deck-clock/manifest.json"))
            .unwrap();
    let valid = parse(&bundled).unwrap();
    let web = valid.webapp.unwrap();
    assert!(web.module.is_none());
    assert_eq!(
        web.widgets
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["local-clock", "monthly-calendar", "app-shortcuts"]
    );
    let mut missing_grant = bundled.clone();
    missing_grant["capabilities"] = json!(["presentation"]);
    assert!(parse(&missing_grant).is_err());

    let mut duplicate = bundled.clone();
    let widgets = duplicate["webapp"]["widgets"].as_array_mut().unwrap();
    widgets.push(widgets[0].clone());
    assert!(parse(&duplicate).is_err());

    for path in [
        "https://example.org/widget.json",
        "../clock.json",
        "script.js",
    ] {
        let mut outside = bundled.clone();
        outside["webapp"]["widgets"][0]["module"] = json!(path);
        assert!(parse(&outside).is_err(), "accepted {path}");
    }
}

#[test]
fn site_separation_uses_icann_and_private_suffixes() {
    use crate::extensions::separate_site;
    use url::Url;

    for (app, editor, separate) in [
        (
            "https://app.example.co.uk",
            "https://draw.example.co.uk:8443",
            false,
        ),
        (
            "https://app.example.co.uk",
            "https://draw.other.co.uk",
            true,
        ),
        (
            "https://app.example.co.uk",
            "https://APP.example.co.uk.",
            false,
        ),
        (
            "https://app.alice.github.io",
            "https://draw.alice.github.io",
            false,
        ),
        ("https://app.alice.github.io", "https://bob.github.io", true),
        ("https://app.alice.github.io", "https://github.io", false),
        ("http://localhost:8080", "https://bob.github.io", true),
        ("https://app.example.org", "http://draw.example.net", false),
        (
            "https://app.example.org",
            "https://user@draw.example.net",
            false,
        ),
    ] {
        assert_eq!(
            separate_site(&Url::parse(app).unwrap(), &Url::parse(editor).unwrap()),
            separate,
            "{app}: {editor}"
        );
    }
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
        assert!(
            parse(&manifest).is_err(),
            "accepted protected meaning {iri} / {term:?}"
        );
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

#[test]
fn admin_page_requires_capability_and_rejects_service_workers_or_external_paths() {
    let mut manifest = fixture();
    manifest["capabilities"] = json!(["profile", "admin-page"]);
    manifest["admin_page"] =
        json!({"entry": "admin/index.html", "assets": ["admin/main.js", "admin/main.css"]});
    assert!(parse(&manifest).is_ok());

    manifest["capabilities"] = json!(["profile"]);
    assert!(parse(&manifest).is_err());
    manifest["capabilities"] = json!(["profile", "admin-page"]);
    for path in [
        "https://example.test/admin.js",
        "../admin.js",
        "admin/sw.js",
        "admin/service-worker.js",
        "admin/main.json",
    ] {
        manifest["admin_page"]["entry"] = json!(path);
        assert!(parse(&manifest).is_err(), "accepted admin page path {path}");
    }
}

#[test]
fn admin_page_manifest_accepts_entry_and_assets() {
    let mut manifest = fixture();
    manifest["capabilities"] = json!(["profile", "admin-page"]);
    manifest["admin_page"] = json!({"entry": "admin/index.html", "assets": ["admin/main.js"]});
    assert!(parse(&manifest).is_ok());
}
