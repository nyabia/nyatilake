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

// Public `mastodon.social` actors (5.0.0-nightly) ship definition shapes the
// fixed vocabulary has never seen; each must remain parseable inert data.
#[test]
fn public_mastodon_actor_extension_definitions_are_accepted() {
    let actor = json!({
        "@context": [
            AS,
            SECURITY,
            {
                "toot": "http://joinmastodon.org/ns#",
                "discoverable": "toot:discoverable",
                "indexable": "toot:indexable",
                "featured": {"@id": "toot:featured", "@type": "@id"},
                "featuredTags": {"@id": "toot:featuredTags", "@type": "@id"},
                "featuredCollections": {"@id": "https://w3id.org/fep/7aa9#featuredCollections", "@type": "@id"},
                "focalPoint": {"@id": "toot:focalPoint", "@container": "@list"}
            }
        ],
        "id": "https://mastodon.social/ap/users/117211217565455108",
        "type": "Person",
        "preferredUsername": "someone",
        "inbox": "https://mastodon.social/ap/users/117211217565455108/inbox",
        "outbox": "https://mastodon.social/ap/users/117211217565455108/outbox",
        "icon": {
            "type": "Image",
            "mediaType": "image/png",
            "url": "https://files.mastodon.social/accounts/avatars/avatar.png",
            "focalPoint": [0.1, -0.3]
        },
        "manuallyApprovesFollowers": false,
        "publicKey": {"id": "https://mastodon.social/ap/users/117211217565455108#main-key", "owner": "https://mastodon.social/ap/users/117211217565455108", "publicKeyPem": "-----BEGIN PUBLIC KEY-----\npeer\n-----END PUBLIC KEY-----\n"},
        "discoverable": true,
        "featured": "https://mastodon.social/ap/users/117211217565455108/featured",
        "featuredTags": "https://mastodon.social/ap/users/117211217565455108/tags/featured",
        "featuredCollections": "https://mastodon.social/ap/users/117211217565455108/collections/featured"
    });
    let parsed = parse(&serde_json::to_vec(&actor).unwrap())
        .unwrap_or_else(|error| panic!("refused public Mastodon actor: {error}"));
    assert_eq!(
        parsed, actor,
        "Mastodon extension values were not preserved"
    );
}

// A term the fixed vocabulary has never seen under an already-known extension
// namespace must not be rejected merely for sharing the protected prefix.
#[test]
fn unseen_terms_in_known_vocabularies_are_inert() {
    let document = json!({
        "@context": [AS, SECURITY, {
            "toot": "http://joinmastodon.org/ns#",
            "fedibird": "http://fedibird.com/ns#",
            "misskey": "https://misskey-hub.net/ns#",
            "newTootCompact": "toot:neverSeenTootTerm",
            "newTootFull": "http://joinmastodon.org/ns#neverSeenFullTootTerm",
            "newFedibirdFull": "http://fedibird.com/ns#neverSeenFedibirdTerm",
            "newMisskeyCompact": "misskey:neverSeenMisskeyTerm",
            "newFepFull": "https://w3id.org/fep/7aa9#neverSeenFeatureTerm"
        }],
        "id": "https://known-vocab.example/notes/1",
        "type": "Note",
        "content": "<p>unseen terms</p>",
        "newTootCompact": "https://known-vocab.example/flag",
        "newTootFull": true,
        "newFedibirdFull": ["opaque", 1, null],
        "newMisskeyCompact": 42,
        "newFepFull": {"deep": {"opaque": [true]}}
    });
    assert_eq!(
        parse(&serde_json::to_vec(&document).unwrap()).unwrap(),
        document,
        "unseen known-vocabulary terms must stay opaque data"
    );
}

// `@container: "@list"` / `"@set"`, each optionally combined with
// `"@type": "@id"`, is a definition shape peers emit for ordered or boxed
// extension values and must not alter acceptance of the document.
#[test]
fn inert_container_definitions_are_accepted() {
    let document = json!({
        "@context": [AS, {
            "indep": EXT,
            "orderedTags": {"@id": "indep:orderedTags", "@container": "@list"},
            "tagSet": {"@id": "https://independent.example/vocab#tagSet", "@container": "@set"},
            "referenceList": {"@id": "indep:referenceList", "@type": "@id", "@container": "@list"},
            "referenceSet": {"@id": "indep:referenceSet", "@type": "@id", "@container": "@set"}
        }],
        "id": "https://independent.example/notes/1",
        "type": "Note",
        "orderedTags": ["one", "two", "three"],
        "tagSet": {"opaque": [1, null, true]},
        "referenceList": ["https://independent.example/a", "https://independent.example/b"],
        "referenceSet": "https://independent.example/c"
    });
    assert_eq!(
        parse(&serde_json::to_vec(&document).unwrap()).unwrap(),
        document,
        "inert @list/@set definitions must preserve raw values"
    );
}

#[test]
fn actor_with_json_literal_chat_extension_keeps_its_profile() {
    let mut actor = json!({
        "@context": [AS, {
            "misskey": "https://misskey-hub.net/ns#",
            "_misskey_chatChannels": {"@id": "misskey:_misskey_chatChannels", "@type": "@json"}
        }],
        "type": "Person",
        "preferredUsername": "reader",
        "_misskey_chatChannels": [{"name": "chat"}]
    });
    assert_eq!(parse(&serde_json::to_vec(&actor).unwrap()).unwrap(), actor);

    actor["@context"][1]["_misskey_chatChannels"]["@id"] = json!("https://w3id.org/security#owner");
    assert!(validate(&actor).is_err());
}

#[test]
fn known_extension_aliases_and_unsafe_shapes_stay_refused() {
    for (key, definition) in [
        // Aliases of exact recognized extension semantics, full IRI form...
        ("alias", json!("http://joinmastodon.org/ns#featured")),
        ("alias", json!("http://joinmastodon.org/ns#discoverable")),
        ("alias", json!("http://fedibird.com/ns#quoteUri")),
        ("alias", json!("https://misskey-hub.net/ns#_misskey_quote")),
        ("alias", json!("https://gotosocial.org/ns#canQuote")),
        (
            "alias",
            json!("https://w3id.org/fep/044f#quoteAuthorization"),
        ),
        ("alias", json!("https://w3id.org/fep/7aa9#canFeature")),
        // ...and compact form resolved via a pinned prefix.
        ("alias", json!("toot:featured")),
        ("alias", json!("misskey:_misskey_quote")),
        ("alias", json!("gts:canQuote")),
        // Whole trusted namespaces stay protected even for unseen terms.
        (
            "alias",
            json!("https://w3id.org/security#neverSeenSecurityTerm"),
        ),
        (
            "alias",
            json!("https://www.w3.org/ns/activitystreams#neverSeenTerm"),
        ),
        // Definitions of fresh independent IRIs that reach beyond inert data.
        (
            "demoGraph",
            json!({"@id": "indep:demoGraph", "@container": "@graph"}),
        ),
        (
            "demoScoped",
            json!({"@id": "indep:demoScoped", "@container": "@list", "@prefix": true}),
        ),
        (
            "demoLang",
            json!({"@id": "https://independent.example/vocab#demoLang", "@container": "@set", "@language": "en"}),
        ),
        (
            "demoTyped",
            json!({"@id": "indep:demoTyped", "@type": "http://www.w3.org/2001/XMLSchema#string"}),
        ),
        (
            "demoReverse",
            json!({"@id": "indep:demoReverse", "@reverse": "indep:demoTag"}),
        ),
        // Known keys stay pinned to their original forms; the new inert
        // container shapes only apply to keys the vocabulary does not know.
        (
            "featured",
            json!({"@id": "toot:featured", "@type": "@id", "@container": "@list"}),
        ),
        (
            "attributionDomains",
            json!({"@id": "toot:attributionDomains", "@container": "@list"}),
        ),
        (
            "discoverable",
            json!({"@id": "toot:discoverable", "@container": "@set"}),
        ),
    ] {
        let document = json!({
            "@context": [AS, {
                "as": "https://www.w3.org/ns/activitystreams#",
                "indep": EXT,
                "toot": "http://joinmastodon.org/ns#",
                "misskey": "https://misskey-hub.net/ns#",
                "gts": "https://gotosocial.org/ns#",
                "demoTag": "indep:demoTag",
                (key): definition
            }],
            "type": "Note"
        });
        assert!(validate(&document).is_err(), "{key}: accepted {definition}");
    }

    // Near-miss twins of every rejected shape above: safe independent terms
    // and never-seen known-vocabulary terms in otherwise identical documents.
    let distinguished = json!({
        "@context": [AS, {
            "as": "https://www.w3.org/ns/activitystreams#",
            "indep": EXT,
            "toot": "http://joinmastodon.org/ns#",
            "misskey": "https://misskey-hub.net/ns#",
            "gts": "https://gotosocial.org/ns#",
            "demoTag": "indep:demoTag",
            "alias": "indep:brandNewAliasTarget",
            "tootNew": "toot:neverSeenTootTerm",
            "tootNewFull": "http://joinmastodon.org/ns#neverSeenFullTootTerm",
            "fepNewFull": "https://w3id.org/fep/7aa9#neverSeenFeature",
            "attributionDomains": {"@id": "toot:attributionDomains", "@container": "@set"},
            "listDef": {"@id": "indep:listDef", "@container": "@list"},
            "setDef": {"@id": "indep:setDef", "@container": "@set"},
            "idListDef": {"@id": "indep:idListDef", "@type": "@id", "@container": "@list"}
        }],
        "type": "Note"
    });
    if let Err(error) = validate(&distinguished) {
        panic!("refused safe independent terms: {error}");
    }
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
