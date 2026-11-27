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
use std::fmt;

pub(super) mod extensions;

pub const MAX_DOCUMENT_BYTES: usize = 200 * 1024;
const ACTIVITYSTREAMS_CONTEXT: &str = "https://www.w3.org/ns/activitystreams";
const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 10_000;

// Let serde_json parse JSON, but reject duplicate names before they disappear
// into Value's map. Every consumer then sees the same unambiguous document.
struct ValueSeed<'a> {
    depth: usize,
    nodes: &'a mut usize,
}
impl<'de> DeserializeSeed<'de> for ValueSeed<'_> {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        if self.depth > MAX_DEPTH || *self.nodes >= MAX_NODES {
            return Err(de::Error::custom("JSON structure limit exceeded"));
        }
        *self.nodes += 1;
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for ValueSeed<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an unambiguous, bounded JSON value")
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
        while let Some(value) = sequence.next_element_seed(ValueSeed {
            depth: self.depth + 1,
            nodes: &mut *self.nodes,
        })? {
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
            let value = object.next_value_seed(ValueSeed {
                depth: self.depth + 1,
                nodes: &mut *self.nodes,
            })?;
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
    let mut nodes = 0;
    let value = ValueSeed {
        depth: 0,
        nodes: &mut nodes,
    }
    .deserialize(&mut deserializer)?;
    deserializer.end()?;
    validate(&value)?;
    Ok(value)
}

fn check_context(context: &Value, require_activitystreams: bool) -> anyhow::Result<()> {
    let entries = match context {
        Value::Array(entries) => entries.as_slice(),
        entry => std::slice::from_ref(entry),
    };
    if require_activitystreams {
        ensure!(
            entries
                .iter()
                .any(|entry| entry.as_str() == Some(ACTIVITYSTREAMS_CONTEXT)),
            "missing ActivityStreams context"
        );
    }
    for entry in entries {
        extensions::check_entry(entry)?;
    }
    Ok(())
}
fn inspect(value: &Value, depth: usize, nodes: &mut usize, in_context: bool) -> anyhow::Result<()> {
    ensure!(depth <= MAX_DEPTH, "JSON nesting limit exceeded");
    *nodes += 1;
    ensure!(*nodes <= MAX_NODES, "JSON node limit exceeded");
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                match key.as_str() {
                    // Embedded originals in Accept/Undo commonly repeat their
                    // trusted context. Fixed definitions and inert
                    // extension definitions are permitted at every depth;
                    // resets and arbitrary scopes remain invalid.
                    "@context" if !in_context => {
                        inspect(value, depth + 1, nodes, true)?;
                        check_context(value, depth == 0)?;
                    }
                    // A keyword ignored here could change an embedded raw
                    // object's meaning when a peer interprets JSON-LD.
                    key if !in_context && key.starts_with('@') => {
                        bail!("unsupported JSON-LD directive")
                    }
                    _ => inspect(value, depth + 1, nodes, in_context)?,
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                inspect(item, depth + 1, nodes, in_context)?;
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
    let mut count = 0;
    inspect(value, 0, &mut count, false)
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
    fn counts_context_entries_against_the_document_node_budget() {
        let context = vec![ACTIVITYSTREAMS_CONTEXT; MAX_NODES - 2];
        validate(&json!({"@context": context})).unwrap();
        let document = json!({"@context": context, "type": "Note"});
        assert_eq!(
            validate(&document).unwrap_err().to_string(),
            "JSON node limit exceeded"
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

    #[test]
    fn limits_structure_before_consuming_activity_fields() {
        let mut value = json!("end");
        for _ in 0..MAX_DEPTH {
            value = json!([value]);
        }
        let nested = json!({"@context":"https://www.w3.org/ns/activitystreams","object":value});
        assert!(parse(&serde_json::to_vec(&nested).unwrap()).is_err());
        let wide = json!({"@context":"https://www.w3.org/ns/activitystreams","object":vec![Value::Null; MAX_NODES]});
        assert!(parse(&serde_json::to_vec(&wide).unwrap()).is_err());
        let ordinary = json!({"@context":"https://www.w3.org/ns/activitystreams","object":{"content":"한글","extension":[null,true,-1,1.5]}});
        assert_eq!(
            parse(&serde_json::to_vec(&ordinary).unwrap()).unwrap(),
            ordinary
        );
    }
}
