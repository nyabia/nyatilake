use super::{parse, validate};
use serde_json::{json, Value};

const AS: &str = "https://www.w3.org/ns/activitystreams";
const SECURITY: &str = "https://w3id.org/security/v1";
const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
const EXT: &str = "https://independent.example/vocab#";

fn observed_definitions() -> Value {
    json!({
        "toot": "http://joinmastodon.org/ns#",
        "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
        "discoverable": "toot:discoverable",
        "featured": {"@id": "toot:featured", "@type": "@id"},
        "attributionDomains": {"@id": "toot:attributionDomains", "@type": "@id"},
        "fedibird": "http://fedibird.com/ns#",
        "quoteUri": "fedibird:quoteUri",
        "firefish": "https://joinfirefish.org/ns#",
        "speakAsCat": "firefish:speakAsCat",
        "sharkey": "https://joinsharkey.org/ns#",
        "hideOnlineStatus": "sharkey:hideOnlineStatus",
        "backgroundUrl": "sharkey:backgroundUrl",
        "listenbrainz": "sharkey:listenbrainz",
        "enableRss": "sharkey:enableRss",
        "noindex": "sharkey:noindex"
    })
}

#[test]
fn sharkey_actor_and_public_note_keep_extension_values() {
    let actor = json!({
        "@context": [AS, SECURITY, "https://purl.archive.org/socialweb/webfinger", observed_definitions()],
        "id": "https://sharkey.example/users/someone",
        "type": "Person",
        "preferredUsername": "someone",
        "inbox": "https://sharkey.example/users/someone/inbox",
        "followers": "https://sharkey.example/users/someone/followers",
        "publicKey": {"id": "https://sharkey.example/users/someone#main-key", "owner": "https://sharkey.example/users/someone", "publicKeyPem": "-----BEGIN PUBLIC KEY-----\npeer\n-----END PUBLIC KEY-----\n"},
        "manuallyApprovesFollowers": false,
        "discoverable": true,
        "attributionDomains": ["sharkey.example"],
        "hideOnlineStatus": true,
        "backgroundUrl": "https://sharkey.example/background.png",
        "noindex": false,
        "speakAsCat": true,
        "quoteUri": "https://sharkey.example/notes/1"
    });
    let note = json!({
        "@context": [AS, SECURITY, observed_definitions()],
        "id": "https://sharkey.example/notes/2",
        "type": "Note",
        "attributedTo": "https://sharkey.example/users/someone",
        "to": [PUBLIC],
        "cc": ["https://sharkey.example/users/someone/followers"],
        "content": "<p>hello federation</p>",
        "noindex": false,
        "speakAsCat": false
    });
    for document in [actor, note] {
        let parsed = parse(&serde_json::to_vec(&document).unwrap())
            .unwrap_or_else(|error| panic!("refused: {error}"));
        assert_eq!(parsed, document, "raw extension value was not preserved");
    }
}

#[test]
fn never_allowlisted_independent_definitions_are_opaque_data() {
    let document = json!({
        "@context": [AS, {
            "indep": EXT,
            "demoFull": "https://independent.example/vocab#demoFull",
            "demoId": {"@id": "indep:demoId", "@type": "@id"},
            "demoTag": "indep:demoTag"
        }],
        "type": "Note",
        "demoTag": {"opaque": [1, null, "value"]}
    });
    assert_eq!(
        parse(&serde_json::to_vec(&document).unwrap()).unwrap(),
        document
    );
}

#[test]
fn protected_semantics_stay_refused_alongside_extensions() {
    for (key, definition) in [
        ("actor", json!("https://independent.example/vocab#actor")),
        (
            "attributedTo",
            json!({"@id": "https://independent.example/vocab#attributedTo"}),
        ),
        ("to", json!("https://independent.example/vocab#to")),
        (
            "endpoints",
            json!("https://independent.example/vocab#endpoints"),
        ),
        (
            "publicKeyPem",
            json!("https://independent.example/vocab#publicKeyPem"),
        ),
        (
            "https://www.w3.org/ns/activitystreams#actor",
            json!("indep:actor"),
        ),
        ("as:actor", json!("indep:actor")),
        ("alias", json!("as:object")),
        ("alias", json!("https://www.w3.org/ns/activitystreams#to")),
        ("alias", json!("https://w3id.org/security#publicKeyPem")),
        ("alias", json!("@id")),
        (
            "alias",
            json!({"@id": "indep:demo", "@context": {"@vocab": EXT}}),
        ),
        ("sec", json!(EXT)),
        ("fedibird", json!(EXT)),
        ("quoteUri", json!("fedibird:quoteUri")),
    ] {
        let document = json!({
            "@context": [AS, {
                "as": "https://www.w3.org/ns/activitystreams#",
                "indep": EXT,
                "demoTag": "indep:demoTag",
                (key): definition
            }],
            "type": "Note"
        });
        assert!(validate(&document).is_err(), "{key}: accepted {definition}");
    }

    let rebound = json!({
        "@context": [AS, {"toot": "http://joinmastodon.org/ns#", "featured": "toot:featured"},
                         {"toot": EXT}]
    });
    assert!(validate(&rebound).is_err());
}
