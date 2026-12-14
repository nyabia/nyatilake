use super::{parse, validate};
use serde_json::{json, Value};

const AS: &str = "https://www.w3.org/ns/activitystreams";
const SECURITY: &str = "https://w3id.org/security/v1";
const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
const EXT: &str = "https://independent.example/vocab#";

const LITEPUB: &str = "https://peer.example:8443/schemas/litepub-0.1.jsonld";

fn litepub_profile() -> Value {
    json!([
        AS,
        LITEPUB,
        "https://purl.archive.org/socialweb/webfinger",
        {
            "@language": "und",
            "htmlMfm": "https://w3id.org/fep/c16b#htmlMfm",
            "nonAnonymous": "sm:nonAnonymous",
            "sm": "http://smithereen.software/ns#",
            "votersCount": "toot:votersCount"
        }
    ])
}

#[test]
fn litepub_public_note_and_service_keep_their_wire_fields() {
    let actor = "https://peer.example:8443/users/example";
    let note = json!({
        "@context": litepub_profile(),
        "id": "https://peer.example:8443/objects/example",
        "type": "Note", "actor": actor, "attributedTo": actor,
        "to": [PUBLIC], "cc": ["https://peer.example:8443/users/example/followers"],
        "content": "<p>Example</p>", "contentMap": {"en": "<p>Example</p>"},
        "source": {"mediaType": "text/plain", "content": "Example"},
        "replies": {"type": "Collection", "totalItems": 0}
    });
    let parsed = parse(&serde_json::to_vec(&note).unwrap()).unwrap();
    assert_eq!(parsed, note);

    let service = json!({
        "@context": litepub_profile(), "type": "Service", "id": actor,
        "preferredUsername": "example", "inbox": "https://peer.example:8443/inbox",
        "endpoints": {"sharedInbox": "https://peer.example:8443/inbox"},
        "publicKey": {"id": format!("{actor}#main-key"), "owner": actor, "publicKeyPem": "example"}
    });
    let parsed = parse(&serde_json::to_vec(&service).unwrap()).unwrap();
    let person = serde_json::from_value::<super::super::actor::Person>(parsed).unwrap();
    super::super::actor::verify_person(&person, &actor.parse().unwrap()).unwrap();
}

#[test]
fn litepub_requires_the_exact_document_origin_and_schema_path() {
    let mut document = json!({
        "@context": [AS, LITEPUB], "type": "Note",
        "id": "https://peer.example:8443/objects/example"
    });
    for uri in [
        "http://peer.example:8443/schemas/litepub-0.1.jsonld",
        "https://peer.example/schemas/litepub-0.1.jsonld",
        "https://peer.example.other:8443/schemas/litepub-0.1.jsonld",
        "https://user@peer.example:8443/schemas/litepub-0.1.jsonld",
        "https://peer.example:8443/prefix/../schemas/litepub-0.1.jsonld",
        "https://peer.example:8443/schemas/litepub-0.1.jsonld?alternate",
        "https://peer.example:8443/schemas/litepub-0.1.jsonld#alternate",
        "https://peer.example:8443/schemas/litepub-0.2.jsonld",
    ] {
        document["@context"][1] = json!(uri);
        assert!(validate(&document).is_err(), "{uri}");
    }

    document["@context"][1] = json!(LITEPUB);
    for id in [
        Value::Null,
        json!("http://peer.example:8443/object"),
        json!("https://peer.example:8443@other.example/object"),
        json!("https://other.example/object"),
    ] {
        document["id"] = id;
        assert!(validate(&document).is_err());
    }
}

#[test]
fn litepub_cannot_rewrite_terms_or_enable_other_directives() {
    assert!(validate(&json!({"@context": [AS, {"@language": "und"}]})).is_err());
    assert!(validate(&json!({
        "@context": [AS, LITEPUB, "https://other.example/schemas/litepub-0.1.jsonld"],
        "id": "https://peer.example:8443/n"
    }))
    .is_err());
    for definition in [
        json!({"@language": "en"}),
        json!({"@language": null}),
        json!({"@vocab": EXT}),
        json!({"@import": EXT}),
        json!({"actor": EXT}),
        json!({"publicKey": EXT}),
        json!({"toot": EXT}),
        json!({"alias": "https://www.w3.org/ns/activitystreams#attributedTo"}),
    ] {
        let mut profile = litepub_profile();
        profile.as_array_mut().unwrap().push(definition);
        let document = json!({"@context": profile, "id": "https://peer.example:8443/n"});
        assert!(validate(&document).is_err());
    }
    for scope in [
        litepub_profile(),
        json!({"@language": "und"}),
        json!({"owner": EXT}),
    ] {
        let document = json!({
            "@context": litepub_profile(), "id": "https://peer.example:8443/a",
            "publicKey": {"@context": scope, "id": "https://peer.example:8443/key"}
        });
        assert!(validate(&document).is_err());
    }
}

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
fn iceshrimp_actor_accepts_only_registered_move_definitions() {
    let moved_to = "https://www.w3.org/ns/activitystreams#movedTo";
    let actor = json!({
        "@context": [AS, SECURITY, {
            "movedTo": {"@id": moved_to, "@type": "@id"},
            "movedToUri": "as:movedTo"
        }],
        "id": "https://peer.example/users/1",
        "type": "Person",
        "preferredUsername": "someone",
        "inbox": "https://peer.example/users/1/inbox",
        "movedToUri": "https://elsewhere.example/users/2"
    });
    assert_eq!(parse(&serde_json::to_vec(&actor).unwrap()).unwrap(), actor);
    assert!(!super::extensions::independent_property_term("movedToUri"));
    assert!(!super::extensions::independent_property_iri(moved_to));

    for (key, definition) in [
        ("renamedMove", json!(moved_to)),
        ("movedToUri", json!("as:actor")),
        ("movedToUri", json!("@id")),
        ("movedToUri", json!({"@id": "as:movedTo", "@type": "@id"})),
        ("as", json!(EXT)),
        (
            "movedTo",
            json!({"@id": "https://w3id.org/security#owner", "@type": "@id"}),
        ),
        ("movedTo", json!({"@id": moved_to, "@type": "@vocab"})),
        (
            "movedTo",
            json!({"@id": moved_to, "@type": "@id", "@container": "@set"}),
        ),
    ] {
        let mut changed = actor.clone();
        changed["@context"][2][key] = definition;
        assert!(
            validate(&changed).is_err(),
            "accepted {}",
            changed["@context"][2]
        );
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

// `@container: "@list"` / `"@set"` / `"@graph"`, each optionally combined
// with `"@type": "@id"`, is a definition shape peers emit for ordered or
// boxed extension values and must not alter acceptance of the document.
#[test]
fn inert_container_definitions_are_accepted() {
    let document = json!({
        "@context": [AS, {
            "indep": EXT,
            "orderedTags": {"@id": "indep:orderedTags", "@container": "@list"},
            "tagSet": {"@id": "https://independent.example/vocab#tagSet", "@container": "@set"},
            "graphBox": {"@id": "indep:graphBox", "@container": "@graph"},
            "referenceList": {"@id": "indep:referenceList", "@type": "@id", "@container": "@list"},
            "referenceSet": {"@id": "indep:referenceSet", "@type": "@id", "@container": "@set"}
        }],
        "id": "https://independent.example/notes/1",
        "type": "Note",
        "orderedTags": ["one", "two", "three"],
        "tagSet": {"opaque": [1, null, true]},
        "graphBox": {"@graph": [{"@id": "https://independent.example/a"}]},
        "referenceList": ["https://independent.example/a", "https://independent.example/b"],
        "referenceSet": "https://independent.example/c"
    });
    assert_eq!(
        parse(&serde_json::to_vec(&document).unwrap()).unwrap(),
        document,
        "inert @list/@set/@graph definitions must preserve raw values"
    );
}

// Independent terms may carry the remaining ordinary JSON-LD definition keys:
// a language, a typed literal, a reverse property, or a property-scoped
// context. None reaches core semantics, so an otherwise ordinary Person stays
// readable and its raw values are untouched.
#[test]
fn benign_independent_definition_shapes_are_accepted() {
    let document = json!({
        "@context": [AS, SECURITY, {
            "indep": EXT,
            "demoTag": "indep:demoTag",
            "demoLang": {"@id": "indep:demoLang", "@language": "en"},
            "oldExtension": null,
            "localLanguageMap": {"@container": "@language"},
            "demoTyped": {"@id": "indep:demoTyped", "@type": "http://www.w3.org/2001/XMLSchema#string"},
            "demoReverse": {"@reverse": "indep:demoTag"},
            "demoScoped": {"@id": "indep:demoScoped", "@context": {"@vocab": EXT}}
        }],
        "id": "https://independent.example/users/1",
        "type": "Person",
        "preferredUsername": "someone",
        "inbox": "https://independent.example/users/1/inbox",
        "publicKey": {"id": "https://independent.example/users/1#main-key", "owner": "https://independent.example/users/1", "publicKeyPem": "-----BEGIN PUBLIC KEY-----\npeer\n-----END PUBLIC KEY-----\n"},
        "demoLang": "bonjour",
        "demoTyped": "value",
        "demoReverse": ["https://independent.example/tagged"],
        "demoScoped": {"demoTag": "opaque"}
    });
    assert_eq!(
        parse(&serde_json::to_vec(&document).unwrap()).unwrap(),
        document,
        "benign definition shapes must preserve raw values"
    );
}

// A value the core does not consume is never recursively interpreted. Nested
// JSON-LD keywords, including a remote context, stay as opaque data.
#[test]
fn opaque_nested_json_ld_oddities_do_not_block_person() {
    let document = json!({
        "@context": [AS, {
            "indep": EXT,
            "demoTag": "indep:demoTag"
        }],
        "id": "https://independent.example/users/1",
        "type": "Person",
        "preferredUsername": "someone",
        "inbox": "https://independent.example/users/1/inbox",
        "demoTag": {
            "@context": "https://remote.example/context",
            "@id": "https://independent.example/thing",
            "@type": "indep:Thing",
            "@graph": [{"@id": "https://independent.example/a", "@value": "x", "@language": "en"}],
            "@list": [1, null],
            "@reverse": {"demoTag": "https://independent.example/b"}
        },
        "undeclaredExtension": {"@graph": [], "@value": "still opaque"}
    });
    assert_eq!(
        parse(&serde_json::to_vec(&document).unwrap()).unwrap(),
        document,
        "opaque nested keywords must not be rejected or rewritten"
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
        // Known keys stay pinned to their original forms; container shapes
        // the bundled vocabulary does not declare for them stay refused.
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
            "attributionDomains": {"@id": "http://joinmastodon.org/ns#attributionDomains", "@container": "@set"},
            "listDef": {"@id": "indep:listDef", "@container": "@list"},
            "setDef": {"@id": "indep:setDef", "@container": "@set"},
            "graphDef": {"@id": "indep:graphDef", "@container": "@graph"},
            "idListDef": {"@id": "indep:idListDef", "@type": "@id", "@container": "@list"},
            "langDef": {"@id": "indep:langDef", "@language": "ko"},
            "typedDef": {"@id": "indep:typedDef", "@type": "http://www.w3.org/2001/XMLSchema#string"},
            "reverseDef": {"@reverse": "indep:demoTag"},
            "scopedDef": {"@id": "indep:scopedDef", "@context": {"inner": "https://independent.example/vocab#inner"}}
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
        ("alias", json!({"@reverse": "as:actor"})),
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

// A type-scoped context is active for the document's own type. It may declare
// independent terms, but must not rewrite core semantics the core consumes.
#[test]
fn type_scoped_contexts_keep_core_semantics() {
    let person = json!({
        "@context": [AS, {
            "as": "https://www.w3.org/ns/activitystreams#",
            "indep": EXT,
            "Person": {"@id": "as:Person", "@context": {"indepNote": "https://independent.example/vocab#indepNote"}}
        }],
        "id": "https://independent.example/users/1",
        "type": "Person",
        "preferredUsername": "someone",
        "inbox": "https://independent.example/users/1/inbox",
        "indepNote": "opaque"
    });
    assert_eq!(
        parse(&serde_json::to_vec(&person).unwrap()).unwrap(),
        person,
        "independent type-scoped declaration must stay readable"
    );

    for scoped in [
        json!({"inbox": "indep:inbox"}),
        json!({"preferredUsername": "indep:preferredUsername"}),
        json!({"@vocab": EXT}),
    ] {
        let document = json!({
            "@context": [AS, {
                "as": "https://www.w3.org/ns/activitystreams#",
                "indep": EXT,
                "Person": {"@id": "as:Person", "@context": scoped}
            }],
            "type": "Person",
            "inbox": "https://independent.example/users/1/inbox"
        });
        assert!(
            validate(&document).is_err(),
            "Person-scoped context rewrote core semantics: {scoped}"
        );
    }

    let retyped = json!({
        "@context": [AS, {"indep": EXT, "Person": "indep:Person"}],
        "type": "Person"
    });
    assert!(validate(&retyped).is_err());
}

// The consumed objects a Person profile relies on stay under the same
// protection: global directives and context hijacks inside them are refused,
// while an independent opaque value beside them is untouched.
#[test]
fn consumed_objects_refuse_directives_and_context_hijacks() {
    for (field, value) in [
        (
            "endpoints",
            json!({"sharedInbox": "https://independent.example/inbox", "@graph": []}),
        ),
        (
            "publicKey",
            json!({"id": "https://independent.example/users/1#main-key", "owner": "https://independent.example/users/1", "publicKeyPem": "-----BEGIN PUBLIC KEY-----\npeer\n-----END PUBLIC KEY-----\n", "@graph": []}),
        ),
        (
            "endpoints",
            json!({"sharedInbox": "https://independent.example/inbox", "@context": {"sharedInbox": "https://independent.example/vocab#sharedInbox"}}),
        ),
        (
            "publicKey",
            json!({"id": "https://independent.example/users/1#main-key", "owner": "https://independent.example/users/1", "publicKeyPem": "-----BEGIN PUBLIC KEY-----\npeer\n-----END PUBLIC KEY-----\n", "@context": {"publicKeyPem": "https://independent.example/vocab#publicKeyPem"}}),
        ),
    ] {
        let mut document = json!({
            "@context": [AS, {"indep": EXT, "demoTag": "indep:demoTag"}],
            "type": "Person",
            "preferredUsername": "someone",
            "inbox": "https://independent.example/users/1/inbox",
            "demoTag": {"@graph": [], "@value": "opaque"}
        });
        document[field] = value;
        assert!(validate(&document).is_err(), "{field}: {}", document[field]);
    }

    let embedded = json!({
        "@context": AS,
        "type": "Create",
        "object": {"type": "Note", "@graph": []}
    });
    assert!(validate(&embedded).is_err());

    let inherited_type_scope = json!({
        "@context": [AS, {"peerType": {"@id": "https://peer.example/types#peerType",
            "@context": {"attributedTo": "https://peer.example/vocab#unrelated"}}}],
        "type": "Create", "object": {"type": "peerType", "attributedTo": "https://peer.example/user"}
    });
    assert!(validate(&inherited_type_scope).is_err());
}

// Shape observed on 2026-12-01 at https://hollo.woojinkim.org/@me, served as
// application/activity+json: a GoToSocial actor that declares the W3C
// data-integrity, DID and multikey vocabularies beside security/v1 and an
// inline profile map. The RSA publicKey and the DID assertionMethod both stay
// in the document; only the vocabulary URLs differ from the older peers.
#[test]
fn actor_declaring_did_and_data_integrity_contexts_is_accepted() {
    let actor = json!({
        "@context": [
            AS,
            SECURITY,
            "https://w3id.org/security/data-integrity/v1",
            "https://www.w3.org/ns/did/v1",
            "https://w3id.org/security/multikey/v1",
            "https://gotosocial.org/ns",
            {
                "alsoKnownAs": {"@id": "as:alsoKnownAs", "@type": "@id"},
                "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
                "movedTo": {"@id": "as:movedTo", "@type": "@id"},
                "toot": "http://joinmastodon.org/ns#",
                "Emoji": "toot:Emoji",
                "featured": {"@id": "toot:featured", "@type": "@id"},
                "featuredTags": {"@id": "toot:featuredTags", "@type": "@id"},
                "discoverable": "toot:discoverable",
                "suspended": "toot:suspended",
                "memorial": "toot:memorial",
                "indexable": "toot:indexable",
                "schema": "http://schema.org#",
                "PropertyValue": "schema:PropertyValue",
                "value": "schema:value",
                "misskey": "https://misskey-hub.net/ns#",
                "_misskey_followedMessage": "misskey:_misskey_followedMessage",
                "isCat": "misskey:isCat"
            }
        ],
        "id": "https://hollo.example/@me",
        "type": "Person",
        "preferredUsername": "me",
        "inbox": "https://hollo.example/@me/inbox",
        "outbox": "https://hollo.example/@me/outbox",
        "followers": "https://hollo.example/@me/followers",
        "following": "https://hollo.example/@me/following",
        "liked": "https://hollo.example/@me/liked",
        "endpoints": {"sharedInbox": "https://hollo.example/inbox"},
        "url": "https://hollo.example/@me",
        "name": "Woojin Kim",
        "summary": "<p>혼자 있고 싶습니다.</p>\n",
        "published": "2025-01-24T15:30:14.689Z",
        "manuallyApprovesFollowers": false,
        "discoverable": true,
        "indexable": false,
        "featured": "https://hollo.example/@me/pinned",
        "featuredTags": "https://hollo.example/@me/tags",
        "alsoKnownAs": ["https://elsewhere.example/users/me"],
        "icon": {"type": "Image", "url": "https://hollo.example/assets/avatars/a.png"},
        "image": {"type": "Image", "url": "https://hollo.example/assets/covers/a.jpeg"},
        "publicKey": {
            "id": "https://hollo.example/@me#main-key",
            "type": "CryptographicKey",
            "owner": "https://hollo.example/@me",
            "publicKeyPem": "-----BEGIN PUBLIC KEY-----\npeer\n-----END PUBLIC KEY-----\n"
        },
        "assertionMethod": [{
            "id": "https://hollo.example/@me#multikey-1",
            "type": "Multikey",
            "controller": "https://hollo.example/@me",
            "publicKeyMultibase": "z6Mkpeer"
        }]
    });
    let parsed = parse(&serde_json::to_vec(&actor).unwrap())
        .unwrap_or_else(|error| panic!("refused: {error}"));
    assert_eq!(parsed, actor, "extension values must survive verbatim");
}
