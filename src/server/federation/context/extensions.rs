//! Validate inert inline definitions without applying or fetching JSON-LD.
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
    let target = match value {
        Value::String(target) => Some(target.as_str()),
        Value::Object(entry)
            if entry.len() == 1
                || (entry.len() == 2
                    && entry.get("@type").and_then(Value::as_str) == Some("@id")) =>
        {
            entry.get("@id").and_then(Value::as_str)
        }
        _ => None,
    }
    .ok_or_else(|| anyhow!(REJECTED))?;
    if absolute_http(target) {
        ensure!(!TABLE.protected(target), "{REJECTED}");
    } else {
        let (prefix, _) = simple_compact(target).ok_or_else(|| anyhow!(REJECTED))?;
        let namespace = declared_namespace(map, prefix).ok_or_else(|| anyhow!(REJECTED))?;
        ensure!(!TABLE.protected(namespace), "{REJECTED}");
    }
    Ok(())
}

fn declared_namespace<'a>(map: &'a Map<String, Value>, prefix: &str) -> Option<&'a str> {
    let value = map.get(prefix)?.as_str()?;
    (value.ends_with(['#', '/']) && absolute_http(value)).then_some(value)
}

fn absolute_http(value: &str) -> bool {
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
    protected_iris: HashSet<String>,
}

impl Table {
    fn protected(&self, iri: &str) -> bool {
        TRUSTED_CONTEXTS.contains(&iri)
            || self
                .protected_iris
                .iter()
                .any(|target| iri.starts_with(target))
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
    let protected_iris = file
        .terms
        .values()
        .flatten()
        .filter_map(|definition| {
            let target = definition
                .as_str()
                .or_else(|| definition.get("@id")?.as_str())?;
            absolute_http(target).then(|| {
                target
                    .rsplit_once('#')
                    .map_or(target, |(namespace, _)| &target[..=namespace.len()])
                    .to_owned()
            })
        })
        .collect();
    Table {
        terms: file.terms,
        reserved: file.reserved.into_iter().collect(),
        protected_iris,
    }
});
