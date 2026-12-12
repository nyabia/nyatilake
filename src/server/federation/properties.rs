//! The fixed ActivityPub profile interprets only declared scalar Person properties.
use super::context::extensions::{
    absolute_http, declared_namespace, independent_property_iri, independent_property_term,
};
use crate::models::account::{follow_welcome, FOLLOW_WELCOME};
use crate::{
    extensions::PropertyKind,
    server::{db, extensions::active_manifests},
};
use diesel_async::AsyncPgConnection;
use dioxus::prelude::ServerFnError;
use serde_json::{json, Map, Value};
use std::{
    borrow::Cow,
    collections::{btree_map::Entry, BTreeMap, HashMap},
};

pub(crate) const CAT_IRI: &str = "https://misskey-hub.net/ns#isCat";

pub(super) type Declarations = BTreeMap<String, (PropertyKind, Option<String>)>;

pub(super) async fn active(conn: &mut AsyncPgConnection) -> Result<Declarations, ServerFnError> {
    let mut declared =
        Declarations::from([(FOLLOW_WELCOME.to_owned(), (PropertyKind::String, None))]);
    for property in active_manifests(conn)
        .await?
        .into_iter()
        .flat_map(|manifest| manifest.federation.properties)
    {
        if !public_iri(&property.iri)
            || (property.iri == CAT_IRI && property.kind != PropertyKind::Boolean)
        {
            return Err(db::internal("invalid active Person property declaration"));
        }
        match declared.entry(property.iri) {
            Entry::Vacant(entry) => {
                entry.insert((property.kind, property.term));
            }
            Entry::Occupied(mut entry) => {
                let (kind, term) = entry.get_mut();
                if *kind != property.kind {
                    return Err(db::internal(
                        "conflicting active Person property declarations",
                    ));
                }
                // Compatible declarations share values. If they disagree on
                // spelling, the absolute IRI has no installation-order tie.
                if *term != property.term {
                    *term = None;
                }
            }
        }
    }
    Ok(declared)
}

fn public_iri(iri: &str) -> bool {
    iri.len() <= 1024 && (iri == CAT_IRI || independent_property_iri(iri))
}

pub(crate) fn valid_value(kind: PropertyKind, value: &Value) -> bool {
    match (kind, value) {
        (PropertyKind::Boolean, Value::Bool(_)) => true,
        (PropertyKind::String, Value::String(text)) => text.len() <= 1024 && !text.contains('\0'),
        _ => false,
    }
}

/// This column is shared public storage, not raw actor JSON. The projection
/// never sends nested payloads or core structural fields to the browser.
pub(crate) fn public_projection(stored: &Value) -> BTreeMap<String, Value> {
    let mut projected: BTreeMap<String, Value> = stored
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(iri, value)| {
            if iri.as_str() == FOLLOW_WELCOME {
                return follow_welcome(value).is_some();
            }
            public_iri(iri)
                && (valid_value(PropertyKind::Boolean, value)
                    || (iri.as_str() != CAT_IRI && valid_value(PropertyKind::String, value)))
        })
        .map(|(iri, value)| (iri.clone(), value.clone()))
        .collect();
    if let Some(path) = crate::server::extensions::avatar_decorations::project_local(stored) {
        projected.insert(
            crate::extensions::avatar_decorations::PRESENTATION_KEY.to_owned(),
            Value::String(path),
        );
    }
    projected
}

fn context_entries(context: &Value) -> &[Value] {
    context
        .as_array()
        .map_or_else(|| std::slice::from_ref(context), Vec::as_slice)
}

/// Only invoked after the profile's context and the canonical actor have been
/// verified. Definitions are taken from the inline context, never the network.
fn extract(raw: &Value, declared: &Declarations) -> Map<String, Value> {
    let Some(object) = raw.as_object() else {
        return Map::new();
    };
    if declared.is_empty() || raw["type"] != "Person" {
        return Map::new();
    }
    let entries = context_entries(&raw["@context"]);
    let person_scope = entries
        .iter()
        .rev()
        .find_map(|entry| entry.get("Person"))
        .and_then(|definition| definition.get("@context"));
    let maps = entries
        .iter()
        .chain(person_scope.into_iter().flat_map(context_entries));
    let mut definitions = HashMap::new();
    for map in maps.filter_map(Value::as_object) {
        for (term, value) in map {
            definitions.insert(term.as_str(), (value, map));
        }
    }

    let mut seen = BTreeMap::<&str, Option<&Value>>::new();
    for (key, value) in object {
        let key = key.as_str();
        let iri = if absolute_http(key) {
            Some(Cow::Borrowed(key))
        } else if key == "isCat" {
            // The fixed context validator already rejects redefinition of
            // this term. Older Misskey peers also use it without a definition.
            Some(Cow::Borrowed(CAT_IRI))
        } else if key == "_misskey_followedMessage" {
            Some(Cow::Borrowed(FOLLOW_WELCOME))
        } else if let Some((definition, local)) = definitions.get(key) {
            scalar_target(definition)
                .and_then(|target| expand(target, |prefix| declared_namespace(local, prefix)))
        } else {
            expand(key, |prefix| {
                let (_, local) = definitions.get(prefix)?;
                declared_namespace(local, prefix)
            })
        };
        let Some((iri, (kind, _))) = iri.as_deref().and_then(|iri| declared.get_key_value(iri))
        else {
            continue;
        };
        let valid = if iri == FOLLOW_WELCOME {
            follow_welcome(value).is_some()
        } else {
            valid_value(*kind, value)
        };
        let candidate = valid.then_some(value);
        match seen.entry(iri) {
            Entry::Vacant(entry) => {
                entry.insert(candidate);
            }
            Entry::Occupied(mut entry) if *entry.get() != candidate => {
                entry.insert(None);
            }
            Entry::Occupied(_) => {}
        }
    }
    seen.into_iter()
        .filter_map(|(iri, value)| Some((iri.to_owned(), value?.clone())))
        .collect()
}

// An IRI-coercing or container term does not denote a scalar literal, even
// when the JSON token itself happens to be a string.
fn scalar_target(definition: &Value) -> Option<&str> {
    match definition {
        Value::String(target) => Some(target),
        Value::Object(map) if map.len() == 1 => map.get("@id")?.as_str(),
        _ => None,
    }
}

fn expand<'a>(
    key: &'a str,
    namespace: impl FnOnce(&str) -> Option<&'a str>,
) -> Option<Cow<'a, str>> {
    if absolute_http(key) {
        return Some(Cow::Borrowed(key));
    }
    let (prefix, suffix) = key.split_once(':')?;
    Some(Cow::Owned(format!("{}{suffix}", namespace(prefix)?)))
}

/// A full refresh replaces all currently declared values, including removal
/// when the owner omits a property. Dormant declarations do not delete data.
pub(super) fn refresh(stored: Value, raw: &Value, declared: &Declarations) -> Value {
    let Value::Object(mut next) = stored else {
        unreachable!("account bridge requires an object");
    };
    next.retain(|iri, _| !declared.contains_key(iri));
    next.extend(extract(raw, declared));
    Value::Object(next)
}

pub(super) fn emit(person: &mut Value, stored: &Value, declared: &Declarations) {
    let Some(stored) = stored.as_object() else {
        return;
    };
    let mut definitions = Map::new();
    for (iri, value) in stored {
        let Some((kind, term)) = declared.get(iri) else {
            continue;
        };
        if !valid_value(*kind, value) {
            continue;
        }
        if iri == FOLLOW_WELCOME {
            if follow_welcome(value).is_some() {
                person["_misskey_followedMessage"] = value.clone();
                definitions.insert(
                    "_misskey_followedMessage".into(),
                    Value::String(FOLLOW_WELCOME.into()),
                );
            }
            continue;
        }
        if iri == CAT_IRI {
            person["isCat"] = value.clone();
            person["@context"].as_array_mut().unwrap().push(json!({
                "misskey": "https://misskey-hub.net/ns#", "isCat": "misskey:isCat"
            }));
        } else if let Some(term) = term
            .as_deref()
            .filter(|term| independent_property_term(term) && person.get(*term).is_none())
        {
            person[term] = value.clone();
            definitions.insert(term.into(), Value::String(iri.clone()));
            if definitions.len() == 64 {
                person["@context"]
                    .as_array_mut()
                    .unwrap()
                    .push(Value::Object(std::mem::take(&mut definitions)));
            }
        } else {
            // An absolute IRI needs no alias or additional context.
            person[iri.as_str()] = value.clone();
        }
    }
    if !definitions.is_empty() {
        person["@context"]
            .as_array_mut()
            .unwrap()
            .push(Value::Object(definitions));
    }
}

#[cfg(test)]
mod tests;
