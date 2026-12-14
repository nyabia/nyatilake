// Supported Misskey term mappings adapted from:
// https://github.com/misskey-dev/misskey/blob/5163caea120c901017eb52da17332939d527b8f2/packages/backend/src/core/activitypub/misc/contexts.ts
// SPDX-FileCopyrightText: syuilo and misskey-project
// SPDX-License-Identifier: AGPL-3.0-only
//! A deliberately narrow ActivityStreams profile, not a general JSON-LD processor.
//! Never retrieve remote contexts. The fixed profile validates inert
//! definitions before declared Person properties can consult them.
use anyhow::{bail, ensure};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{cell::LazyCell, collections::HashSet, fmt};

pub(super) mod extensions;

/// Per-document wire cap shared by the shared inbox, reference fetches and
/// actor retrieval. Misskey's signed `GET` sends accept responses up to 10 MiB
/// by default, so an ordinary peer actor or note document fits with room for
/// extension properties.
pub const MAX_DOCUMENT_BYTES: usize = 10 * 1024 * 1024;
const ACTIVITYSTREAMS_CONTEXT: &str = "https://www.w3.org/ns/activitystreams";
const BLURHASH_IRI: &str = "http://joinmastodon.org/ns#blurhash";

pub(super) fn note_context(mut extensions: Value, attachments: &[Value]) -> Value {
    if attachments
        .iter()
        .any(|file| file.get("blurhash").is_some())
    {
        extensions["blurhash"] = Value::from(BLURHASH_IRI);
    }
    serde_json::json!([ACTIVITYSTREAMS_CONTEXT, extensions])
}

/// serde_json refuses documents nested deeper than its own recursion limit
/// (128) before the stack grows. This walk guard is deliberately looser so it
/// never rejects a document the parser accepted, while still bounding our own
/// recursion for programmatically built values.
const MAX_NESTING_DEPTH: usize = 256;

// Let serde_json parse JSON, but reject duplicate names before they disappear
// into Value's map. Every consumer then sees the same unambiguous document.
// There is no node, depth or inline-map quota: only the wire byte cap bounds a
// document, and serde_json's recursion limit keeps the parser stack safe.
struct ValueSeed;
impl<'de> DeserializeSeed<'de> for ValueSeed {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ValueSeed {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an unambiguous JSON value")
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| de::Error::custom("invalid JSON number"))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }
    fn visit_string<E: de::Error>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element_seed(ValueSeed)? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
        let mut values = serde_json::Map::new();
        while let Some(key) = object.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(de::Error::custom("duplicate JSON object key"));
            }
            let value = object.next_value_seed(ValueSeed)?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}

/// Parse once before any actor, context, or activity fields are consumed.
/// Callers verify HTTP body integrity over the original bytes separately.
pub fn parse(body: &[u8]) -> anyhow::Result<Value> {
    ensure!(
        body.len() <= MAX_DOCUMENT_BYTES,
        "federation document too large"
    );
    let mut deserializer = serde_json::Deserializer::from_slice(body);
    let value = ValueSeed.deserialize(&mut deserializer)?;
    deserializer.end()?;
    validate(&value)?;
    Ok(value)
}

// Only the document's own HTTPS origin can spell this fixed vocabulary.
// Compare the literal URL so normalization cannot admit alternate paths.
fn litepub_context<'a>(entries: &'a [Value], root: &Value) -> Option<&'a str> {
    const PATH: &str = "/schemas/litepub-0.1.jsonld";
    let uri = entries
        .iter()
        .filter_map(Value::as_str)
        .find(|uri| uri.ends_with(PATH))?;
    let authority = uri.strip_prefix("https://")?.strip_suffix(PATH)?;
    let id = root.get("id")?.as_str()?;
    let url = url::Url::parse(id).ok()?;
    (url.scheme() == "https"
        && !authority.contains('@')
        && authority == url.authority()
        && id.strip_prefix("https://")?.split(['/', '?', '#']).next()? == authority)
        .then_some(uri)
}

fn check_context(
    context: &Value,
    root: Option<&Value>,
    uses_type: &dyn Fn(&str) -> bool,
    depth: usize,
) -> anyhow::Result<()> {
    ensure!(depth <= MAX_NESTING_DEPTH, "JSON nesting limit exceeded");
    let entries = match context {
        Value::Array(entries) => entries.as_slice(),
        entry => std::slice::from_ref(entry),
    };
    if root.is_some() {
        ensure!(
            entries
                .iter()
                .any(|entry| entry.as_str() == Some(ACTIVITYSTREAMS_CONTEXT)),
            "missing ActivityStreams context"
        );
    }
    let litepub = root.and_then(|root| litepub_context(entries, root));
    for entry in entries {
        extensions::check_entry(entry, litepub, uses_type, depth)?;
    }
    Ok(())
}

fn collect_types<'a>(value: &'a Value, depth: usize, types: &mut HashSet<&'a str>) {
    if depth > MAX_NESTING_DEPTH {
        return;
    }
    match value {
        Value::Object(map) => {
            if let Some(kind) = map.get("type") {
                if let Some(name) = kind.as_str() {
                    types.insert(name);
                } else if let Some(names) = kind.as_array() {
                    types.extend(names.iter().filter_map(Value::as_str));
                }
            }
            for (key, child) in map {
                if extensions::structured_term(key) {
                    collect_types(child, depth + 1, types);
                }
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| collect_types(item, depth + 1, types)),
        _ => {}
    }
}

fn inspect(value: &Value, depth: usize) -> anyhow::Result<()> {
    ensure!(depth <= MAX_NESTING_DEPTH, "JSON nesting limit exceeded");
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                match key.as_str() {
                    "@context" => {
                        // Only a term-scoped definition needs to know whether its
                        // spelling is also used as a type on a consumed node.
                        let types = LazyCell::new(|| {
                            let mut types = HashSet::new();
                            collect_types(value, depth, &mut types);
                            types
                        });
                        check_context(
                            child,
                            (depth == 0).then_some(value),
                            &|key| types.contains(key),
                            depth,
                        )?;
                    }
                    key if key.starts_with('@') => bail!("unsupported JSON-LD directive"),
                    key if extensions::structured_term(key) => inspect(child, depth + 1)?,
                    _ => {}
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                inspect(item, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// Validate without fetching any context. Unknown ordinary fields remain opaque.
pub fn validate(value: &Value) -> anyhow::Result<()> {
    let root = value
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("expected JSON object"))?;
    ensure!(
        root.contains_key("@context"),
        "missing ActivityStreams context"
    );
    inspect(value, 0)
}

#[cfg(test)]
mod extension_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn accepts_long_context_arrays_at_root_and_in_embedded_objects() {
        let context = vec![ACTIVITYSTREAMS_CONTEXT; 9];
        for document in [
            json!({"@context": context}),
            json!({"@context": ACTIVITYSTREAMS_CONTEXT, "object": {"@context": context}}),
        ] {
            validate(&document).unwrap();
        }
    }

    #[test]
    fn accepts_wide_documents_without_a_node_quota() {
        // Far beyond the old 10,000-node quota, still one small document.
        let wide = json!({
            "@context": ACTIVITYSTREAMS_CONTEXT,
            "object": vec![Value::Null; 50_000]
        });
        assert!(parse(&serde_json::to_vec(&wide).unwrap()).is_ok());
        let context = vec![ACTIVITYSTREAMS_CONTEXT; 50_000];
        assert!(parse(&serde_json::to_vec(&json!({"@context": context})).unwrap()).is_ok());
    }

    #[test]
    fn accepts_large_inline_context_maps() {
        let mut definitions = serde_json::Map::new();
        for index in 0..500 {
            definitions.insert(
                format!("term{index}"),
                json!(format!("https://independent.example/vocab#term{index}")),
            );
        }
        let document = json!({
            "@context": [ACTIVITYSTREAMS_CONTEXT, definitions],
            "type": "Note"
        });
        assert!(parse(&serde_json::to_vec(&document).unwrap()).is_ok());
    }

    #[test]
    fn accepts_documents_at_the_wire_cap_and_rejects_one_byte_more() {
        let prefix =
            r#"{"@context":"https://www.w3.org/ns/activitystreams","type":"Note","padding":""#;
        let suffix = r#""}"#;
        let pad = MAX_DOCUMENT_BYTES - prefix.len() - suffix.len();
        let mut body = String::with_capacity(MAX_DOCUMENT_BYTES + 1);
        body.push_str(prefix);
        body.push_str(&"x".repeat(pad));
        body.push_str(suffix);
        assert_eq!(body.len(), MAX_DOCUMENT_BYTES);
        assert!(parse(body.as_bytes()).is_ok());
        body.push(' ');
        assert_eq!(body.len(), MAX_DOCUMENT_BYTES + 1);
        assert_eq!(
            parse(body.as_bytes()).unwrap_err().to_string(),
            "federation document too large"
        );
    }

    #[test]
    fn keeps_the_parser_recursion_limit_as_stack_protection() {
        // 100 nested arrays are accepted by serde_json and by the walk.
        let mut shallow = json!("end");
        for _ in 0..100 {
            shallow = json!([shallow]);
        }
        let accepted = json!({"@context": ACTIVITYSTREAMS_CONTEXT, "object": shallow});
        assert!(parse(&serde_json::to_vec(&accepted).unwrap()).is_ok());

        // Deeper than serde_json's 128 limit fails before recursing further.
        let mut deep = json!("end");
        for _ in 0..200 {
            deep = json!([deep]);
        }
        let refused = json!({"@context": ACTIVITYSTREAMS_CONTEXT, "object": deep});
        assert!(parse(&serde_json::to_vec(&refused).unwrap()).is_err());

        // A programmatically built value deeper than the walk guard is refused
        // without growing the stack further.
        let mut programmatic = json!("end");
        for _ in 0..MAX_NESTING_DEPTH + 1 {
            programmatic = json!([programmatic]);
        }
        assert!(
            validate(&json!({"@context": ACTIVITYSTREAMS_CONTEXT, "object": programmatic}))
                .is_err()
        );
    }

    #[test]
    fn accepts_context_terms_sent_by_mastodon_and_gotosocial() {
        for (vocabulary, definitions) in [
            (
                "https://purl.archive.org/socialweb/webfinger",
                json!({"quote": {"@id": "https://w3id.org/fep/044f#quote", "@type": "@id"}}),
            ),
            (
                "https://gotosocial.org/ns",
                json!({"toot": "http://joinmastodon.org/ns#", "featured": {"@id": "toot:featured", "@type": "@id"}}),
            ),
        ] {
            let document = json!({
                "@context": ["https://www.w3.org/ns/activitystreams", vocabulary, definitions],
                "type": "Person"
            });
            validate(&document).unwrap();
        }
    }

    #[test]
    fn protects_mastodon_blurhash_term_but_ignores_malformed_values() {
        for extensions in [
            json!({"blurhash": BLURHASH_IRI}),
            json!({"toot": "http://joinmastodon.org/ns#", "blurhash": "toot:blurhash"}),
            json!({"blurhash": {"@id": BLURHASH_IRI}}),
        ] {
            let note = json!({
                "@context": [ACTIVITYSTREAMS_CONTEXT, extensions],
                "type": "Note",
                "attachment": [{"type": "Image", "blurhash": {"@value": "wrong shape"}}],
            });
            parse(&serde_json::to_vec(&note).unwrap()).unwrap();
        }

        for scope in [
            json!({"blurhash": "https://unrelated.example/ns#hash"}),
            json!({"blurhash": {"@id": BLURHASH_IRI, "@type": "@id"}}),
            json!({"other": BLURHASH_IRI}),
        ] {
            let note = json!({
                "@context": ACTIVITYSTREAMS_CONTEXT,
                "type": "Note",
                "attachment": [{"type": "Image", "@context": scope, "blurhash": "000000"}],
            });
            assert!(validate(&note).is_err());
        }
    }

    #[test]
    fn refuses_context_redefinition_and_nested_graphs() {
        assert!(validate(&json!({"@context":"https://www.w3.org/ns/activitystreams","type":"Create","object":{"type":"Note"}})).is_ok());
        assert!(validate(&json!({"@context":["https://www.w3.org/ns/activitystreams",{"actor":"https://evil.example/actor"}]})).is_err());
        assert!(validate(
            &json!({"@context":"https://www.w3.org/ns/activitystreams","object":{"@graph":[]}})
        )
        .is_err());
        assert!(validate(&json!({"@context":"https://attacker.example/context"})).is_err());
    }

    #[test]
    fn rejects_duplicate_security_fields_before_value_conversion() {
        for body in [
            r#"{"@context":"https://www.w3.org/ns/activitystreams","actor":"https://alice.example/actor","actor":"https://mallory.example/actor"}"#,
            r#"{"@context":"https://www.w3.org/ns/activitystreams","object":{"id":"https://alice.example/note","\u0069d":"https://mallory.example/note"}}"#,
            r#"{"@context":"https://attacker.example/context","\u0040context":"https://www.w3.org/ns/activitystreams"}"#,
        ] {
            assert!(parse(body.as_bytes()).is_err());
        }
    }

    #[test]
    fn rejects_context_resets_scopes_and_graph_reinterpretation() {
        for context in [
            json!(["https://www.w3.org/ns/activitystreams", null]),
            json!([
                "https://www.w3.org/ns/activitystreams",
                ["https://w3id.org/security/v1"]
            ]),
            json!(["https://www.w3.org/ns/activitystreams", {"actor":{"@id":"https://evil.example/actor","@context":{}}}]),
            json!(["https://www.w3.org/ns/activitystreams", {"hidden":"@graph"}]),
        ] {
            assert!(validate(&json!({"@context":context})).is_err());
        }
        for directive in ["@graph", "@included", "@reverse", "@id", "@type", "@nest"] {
            let mut nested = serde_json::Map::new();
            nested.insert(directive.to_owned(), json!({}));
            assert!(validate(
                &json!({"@context":"https://www.w3.org/ns/activitystreams","object":nested})
            )
            .is_err());
        }
    }

    #[test]
    fn embedded_original_keeps_only_fixed_context_definitions() {
        let follow = json!({"@context":["https://www.w3.org/ns/activitystreams","https://w3id.org/security/v1"],"id":"https://remote.example/follow","type":"Follow","actor":"https://remote.example/actor","object":"https://local.example/actor"});
        for kind in ["Accept", "Undo"] {
            let mut envelope = json!({"@context":"https://www.w3.org/ns/activitystreams","type":kind,"object":follow});
            assert!(parse(&serde_json::to_vec(&envelope).unwrap()).is_ok());
            for bad in [
                Value::Null,
                json!("https://evil.example/context"),
                json!({"actor":"https://evil.example/actor"}),
                json!({"actor":{"@id":"https://evil.example/actor","@context":{}}}),
            ] {
                envelope["object"]["@context"] = bad;
                assert!(parse(&serde_json::to_vec(&envelope).unwrap()).is_err());
            }
        }
    }
}
