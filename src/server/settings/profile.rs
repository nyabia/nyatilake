use super::{auth, db, update_fields};
use crate::{
    contracts::profile_extensions::{Change, Editor, Field},
    extensions::{Manifest, PROFILE},
    models::account::Account,
    server::{
        extensions::active_manifests,
        federation::properties::{valid_value, CAT_IRI},
    },
};
use diesel_async::AsyncPgConnection;
use dioxus::prelude::ServerFnError;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) enum Edit<'a> {
    LegacyCat(bool),
    Declared {
        revision: i64,
        changes: &'a [Change],
    },
}

fn editable_fields(manifests: Vec<Manifest>) -> BTreeMap<String, Field> {
    let mut fields = BTreeMap::new();
    let editable = manifests.into_iter().filter(|m| m.grants(PROFILE));
    for property in editable.flat_map(|m| m.federation.properties) {
        if let Some(label) = property.label {
            fields.entry(property.iri.clone()).or_insert(Field {
                iri: property.iri,
                kind: property.kind,
                label,
            });
        }
    }
    fields
}

pub(crate) async fn editor() -> Result<Editor, ServerFnError> {
    let user = auth::require_user().await?;
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    let fields = editable_fields(active_manifests(&mut conn).await?);
    let profile_fields = crate::server::profile_fields::editor(&mut conn, &user.id).await?;
    Ok(Editor {
        account: user.account(false),
        fields: fields.into_values().collect(),
        profile_fields,
    })
}

pub(crate) async fn save(
    name: String,
    bio: String,
    revision: i64,
    changes: Vec<Change>,
) -> Result<Account, ServerFnError> {
    let user = auth::mutation_user().await?;
    let edit = Edit::Declared {
        revision,
        changes: &changes,
    };
    Ok(update_fields(user, Some((&name, &bio)), None, Some(edit))
        .await?
        .account(false))
}

pub(super) async fn patch(
    conn: &mut AsyncPgConnection,
    current: &Value,
    current_revision: i64,
    edit: Edit<'_>,
) -> Result<Option<Value>, ServerFnError> {
    let legacy;
    let changes = match edit {
        Edit::Declared { revision, .. } if revision != current_revision => {
            return Err(auth::error(
                409,
                "프로필이 변경되었습니다. 다시 불러온 뒤 저장해 주세요.",
            ));
        }
        Edit::Declared { changes, .. } => changes,
        Edit::LegacyCat(cat) => {
            legacy = [Change {
                iri: CAT_IRI.into(),
                value: Some(Value::Bool(cat)),
            }];
            &legacy
        }
    };
    if changes.is_empty() {
        return Ok(None);
    }

    let mut fields = editable_fields(active_manifests(conn).await?);
    let iri = crate::models::account::FOLLOW_WELCOME.to_owned();
    fields.insert(
        iri.clone(),
        Field {
            iri,
            kind: crate::extensions::PropertyKind::String,
            label: String::new(),
        },
    );
    merge(&fields, current, changes).map(Some)
}

fn merge(
    fields: &BTreeMap<String, Field>,
    current: &Value,
    changes: &[Change],
) -> Result<Value, ServerFnError> {
    if changes.len() > 128 {
        return Err(auth::error(
            400,
            "한 번에 변경할 수 있는 프로필 속성 수를 넘었습니다.",
        ));
    }
    let mut proposals = BTreeMap::new();
    for change in changes {
        let field = fields
            .get(&change.iri)
            .ok_or_else(|| auth::error(400, "활성 프로필 설정이 아닙니다."))?;
        if change.iri == crate::models::account::FOLLOW_WELCOME
            && change
                .value
                .as_ref()
                .is_some_and(|v| crate::models::account::follow_welcome(v).is_none())
        {
            return Err(auth::error(
                400,
                "팔로우 환영 문구는 1~256자로 입력해 주세요.",
            ));
        }
        if change
            .value
            .as_ref()
            .is_some_and(|value| !valid_value(field.kind, value))
        {
            return Err(auth::error(
                400,
                "프로필 속성의 형식 또는 길이가 올바르지 않습니다.",
            ));
        }
        if proposals
            .insert(&change.iri, &change.value)
            .is_some_and(|previous| previous != &change.value)
        {
            return Err(auth::error(
                409,
                "같은 프로필 속성에 서로 다른 변경이 제안되었습니다.",
            ));
        }
    }
    let mut next = current
        .as_object()
        .ok_or_else(|| db::internal("invalid stored profile properties"))?
        .clone();
    for (iri, value) in proposals {
        match value {
            Some(value) => {
                next.insert(iri.clone(), value.clone());
            }
            None => {
                next.remove(iri);
            }
        }
    }
    Ok(Value::Object(next))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::PropertyKind;
    use serde_json::json;

    #[test]
    fn shared_property_proposals_preserve_other_iris_and_do_not_pick_a_winner() {
        let iri = "https://test.invalid/ns#label".to_string();
        let field = Field {
            iri: iri.clone(),
            label: "표식".into(),
            kind: PropertyKind::String,
        };
        let fields = BTreeMap::from([(iri.clone(), field)]);
        let original = json!({"https://other.invalid/ns#label": false});
        let set = Change {
            iri: iri.clone(),
            value: Some(json!("cat")),
        };
        let remove = Change {
            iri: iri.clone(),
            value: None,
        };
        let merged = merge(&fields, &original, &[set.clone(), set.clone()]).unwrap();
        assert_eq!(merged[&iri], "cat");
        assert_eq!(merged["https://other.invalid/ns#label"], false);
        for pair in [[set.clone(), remove.clone()], [remove.clone(), set]] {
            assert!(matches!(
                merge(&fields, &original, &pair),
                Err(ServerFnError::ServerError { code: 409, .. })
            ));
        }
        assert_eq!(merge(&fields, &merged, &[remove]).unwrap(), original);
    }
}
