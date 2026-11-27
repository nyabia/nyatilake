//! Validate inert inline definitions without applying or fetching JSON-LD.
//! ActivityStreams and security stay protected as whole namespaces; every
//! other bundled vocabulary protects only its exact term IRIs, so unseen
//! terms under a known extension prefix remain opaque data.
use anyhow::{anyhow, bail, ensure};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

const TRUSTED_CONTEXTS: [&str; 4] = [
    "https://www.w3.org/ns/activitystreams",
    "https://w3id.org/security/v1",
    "https://gotosocial.org/ns",
    "https://purl.archive.org/socialweb/webfinger",
];
// Whole namespaces whose every IRI is core semantics, independent of the
// bundled per-term protection below.
const CORE_NAMESPACES: [&str; 3] = [
    "https://www.w3.org/ns/activitystreams#",
    "https://w3id.org/security#",
    "https://w3id.org/security/v1#",
];
const REJECTED: &str = "unsupported or redefined context term";

pub(super) fn check_entry(context: &Value) -> anyhow::Result<()> {
    match context {
        Value::String(uri) if TRUSTED_CONTEXTS.contains(&uri.as_str()) => Ok(()),
        Value::Object(map) if map.len() <= 64 => {
            for (key, value) in map {
                ensure!(plain_name(key), "{REJECTED}");
                match TABLE.terms.get(key) {
                    Some(definitions) if definitions.contains(value) => {}
                    Some(definitions) => {
                        ensure!(matches_compact(definitions, value, map), "{REJECTED}")
                    }
                    None => {
                        ensure!(!TABLE.reserved.contains(key.as_str()), "{REJECTED}");
                        check_extension(value, map)?;
                    }
                }
            }
            Ok(())
        }
        _ => bail!("unsupported JSON-LD context"),
    }
}

fn matches_compact(definitions: &[Value], value: &Value, map: &Map<String, Value>) -> bool {
    let Some((prefix, suffix)) = value.as_str().and_then(simple_compact) else {
        return false;
    };
    let Some(namespace) = declared_namespace(map, prefix) else {
        return false;
    };
    TABLE
        .terms
        .get(prefix)
        .is_some_and(|forms| forms.iter().any(|form| form.as_str() == Some(namespace)))
        && definitions
            .iter()
            .filter_map(Value::as_str)
            .any(|iri| iri.strip_prefix(namespace) == Some(suffix))
}

fn check_extension(value: &Value, map: &Map<String, Value>) -> anyhow::Result<()> {
    let target = inert_target(value).ok_or_else(|| anyhow!(REJECTED))?;
    if absolute_http(target) {
        ensure!(
            !core_protected(target, "") && !TABLE.protects_iri(target),
            "{REJECTED}"
        );
        return Ok(());
    }
    // A generic compact form is judged by its actual expansion target,
    // resolved against the namespace declared for that prefix in this map.
    // A declared namespace ends in a separator, so it is the protected-IRI
    // key directly; a compact suffix is a plain name containing none.
    let Some((prefix, suffix)) = simple_compact(target) else {
        bail!("{REJECTED}")
    };
    let Some(namespace) = declared_namespace(map, prefix) else {
        bail!("{REJECTED}")
    };
    ensure!(
        !core_protected(namespace, suffix) && !TABLE.protects(namespace, suffix),
        "{REJECTED}"
    );
    Ok(())
}

// Accepts a plain IRI string or an inert `@id` definition whose only extra
// keys are `"@type": "@id"` and `"@container": "@list"` or `"@set"`.
fn inert_target(value: &Value) -> Option<&str> {
    match value {
        Value::String(target) => Some(target),
        Value::Object(entry) => {
            let target = entry.get("@id").and_then(Value::as_str)?;
            entry
                .iter()
                .all(|(key, value)| match key.as_str() {
                    "@id" => true,
                    "@type" => value.as_str() == Some("@id"),
                    "@container" => matches!(value.as_str().unwrap_or(""), "@list" | "@set"),
                    _ => false,
                })
                .then_some(target)
        }
        _ => None,
    }
}

// Checks the expansion `namespace + suffix` (a full absolute IRI passes
// itself with an empty suffix) against whole core namespaces and the exact
// trusted context URLs, without materializing the join.
fn core_protected(namespace: &str, suffix: &str) -> bool {
    CORE_NAMESPACES
        .iter()
        .any(|core| match core.strip_prefix(namespace) {
            Some(rest) => suffix.starts_with(rest),
            None => namespace.starts_with(core),
        })
        || TRUSTED_CONTEXTS
            .iter()
            .any(|url| url.strip_prefix(namespace) == Some(suffix))
}

pub(in crate::server::federation) fn independent_property_iri(iri: &str) -> bool {
    absolute_http(iri) && !core_protected(iri, "") && !TABLE.protects_iri(iri)
}

pub(in crate::server::federation) fn independent_property_term(term: &str) -> bool {
    plain_name(term) && !TABLE.reserved.contains(term) && !TABLE.terms.contains_key(term)
}

pub(in crate::server::federation) fn declared_namespace<'a>(
    map: &'a Map<String, Value>,
    prefix: &str,
) -> Option<&'a str> {
    let value = map.get(prefix)?.as_str()?;
    (value.ends_with(['#', '/']) && absolute_http(value)).then_some(value)
}

pub(in crate::server::federation) fn absolute_http(value: &str) -> bool {
    let Some(rest) = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
    else {
        return false;
    };
    !rest.is_empty()
        && !rest.starts_with(['/', '?', '#'])
        && !rest.bytes().any(|b| b <= b' ' || b == b'\\' || b == 0x7f)
}

fn plain_name(name: &str) -> bool {
    let mut characters = name.chars();
    matches!(characters.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && characters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn simple_compact(target: &str) -> Option<(&str, &str)> {
    let (prefix, suffix) = target.split_once(':')?;
    (plain_name(prefix) && plain_name(suffix)).then_some((prefix, suffix))
}

struct Table {
    terms: HashMap<String, Vec<Value>>,
    reserved: HashSet<String>,
    // Exact protected term IRIs, keyed by the namespace through the final
    // '#' or '/'. Compact suffixes are plain names containing neither, so
    // full-IRI lookups split at the same separator and match identically.
    protected: HashMap<String, HashSet<String>>,
}

impl Table {
    fn protects(&self, namespace: &str, suffix: &str) -> bool {
        self.protected
            .get(namespace)
            .is_some_and(|suffixes| suffixes.contains(suffix))
    }

    fn protects_iri(&self, iri: &str) -> bool {
        // absolute_http guarantees a separator inside the scheme, so an
        // IRI reaching this point always splits.
        match iri.rfind(['#', '/']) {
            Some(separator) => self.protects(&iri[..=separator], &iri[separator + 1..]),
            None => false,
        }
    }
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    #[derive(serde::Deserialize)]
    struct File {
        terms: HashMap<String, Vec<Value>>,
        reserved: Vec<String>,
    }
    let file: File =
        serde_json::from_str(include_str!("../context_terms.json")).expect("bundled terms");
    // Prefix names whose definitions are exactly absolute namespace
    // declarations, used only to resolve bundled compact definitions.
    let pinned: HashMap<&str, &str> = file
        .terms
        .iter()
        .filter(|(_, definitions)| {
            !definitions.is_empty()
                && definitions.iter().all(|definition| {
                    definition
                        .as_str()
                        .is_some_and(|target| absolute_http(target) && target.ends_with(['#', '/']))
                })
        })
        .map(|(name, definitions)| (name.as_str(), definitions[0].as_str().unwrap()))
        .collect();
    let mut protected: HashMap<String, HashSet<String>> = HashMap::new();
    for definitions in file.terms.values() {
        for definition in definitions {
            let Some(target) = definition
                .as_str()
                .or_else(|| definition.get("@id").and_then(Value::as_str))
            else {
                continue;
            };
            let expanded = if absolute_http(target) {
                target.to_owned()
            } else if let Some((prefix, suffix)) = simple_compact(target) {
                match pinned.get(prefix) {
                    Some(namespace) => format!("{namespace}{suffix}"),
                    None => continue,
                }
            } else {
                continue;
            };
            if let Some(separator) = expanded.rfind(['#', '/']) {
                protected
                    .entry(expanded[..=separator].to_owned())
                    .or_default()
                    .insert(expanded[separator + 1..].to_owned());
            }
        }
    }
    Table {
        terms: file.terms,
        reserved: file.reserved.into_iter().collect(),
        protected,
    }
});
