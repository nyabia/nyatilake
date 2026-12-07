mod limits;
mod protection;
mod runtime;

use super::{auth, db, extensions, schema::accounts};
use crate::server::accounts::UserRow;
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use extensions::ComposeDescriptor;
use runtime::{Guest, Role};
use std::{collections::VecDeque, sync::LazyLock};
use tokio::sync::Mutex;

const CACHE_SIZE: usize = 8;
static RUNTIME: LazyLock<Mutex<Runtime>> = LazyLock::new(|| Mutex::new(Runtime::default()));

#[derive(Default)]
struct Runtime {
    modules: VecDeque<(String, wasmtime::Module)>,
    guests: VecDeque<((String, i64, String), Guest)>,
}

impl Runtime {
    fn cached(&self, digest: &str) -> bool {
        self.modules.iter().any(|(key, _)| key == digest)
    }

    fn run(
        &mut self,
        actor: String,
        selected: &ComposeDescriptor,
        bytes: Option<Vec<u8>>,
        source: &str,
    ) -> anyhow::Result<String> {
        let module = match self
            .modules
            .iter()
            .position(|(digest, _)| digest == &selected.digest)
        {
            Some(index) => self.modules.remove(index).expect("known cached module").1,
            None => Guest::compile(&bytes.ok_or_else(|| anyhow::anyhow!("missing module bytes"))?)?,
        };
        self.modules.push_front((selected.digest.clone(), module));
        self.modules.truncate(CACHE_SIZE);
        self.guests.retain(|((id, generation, _), _)| {
            id != &selected.id || *generation == selected.generation
        });
        let key = (selected.id.clone(), selected.generation, actor);

        let mut guest = match self.guests.iter().position(|(cached, _)| *cached == key) {
            Some(index) => self.guests.remove(index).expect("known cached guest").1,
            None => Guest::start(&self.modules[0].1, Role::Compose)?,
        };
        let output = guest.compose(source)?;
        self.guests.push_front((key, guest));
        self.guests.truncate(CACHE_SIZE);
        Ok(output)
    }
}

pub(crate) fn validate(bytes: &[u8], web: bool) -> anyhow::Result<()> {
    let module = Guest::compile(bytes)?;
    Guest::start(&module, if web { Role::Display } else { Role::Compose })?;
    Ok(())
}

pub(super) struct Execution {
    selected: Option<ComposeDescriptor>,
    profile_revision: i64,
}

impl Execution {
    pub(super) fn applied(&self) -> bool {
        self.selected.is_some()
    }
}

pub(super) async fn prepare(
    user: &UserRow,
    source: &mut String,
) -> Result<Option<Execution>, ServerFnError> {
    if source.is_empty() {
        return Ok(None);
    }
    let mut conn = db::connection().await?;
    let selected = selection(&mut conn, &user.extension_properties).await?;
    drop(conn);
    let mut execution = Execution {
        selected,
        profile_revision: user.extension_revision,
    };
    let Some(selected) = execution.selected.take() else {
        return Ok(Some(execution));
    };

    let mut runtime = RUNTIME.lock().await;
    let mut conn = db::connection().await?;
    if selection(&mut conn, &user.extension_properties)
        .await?
        .as_ref()
        != Some(&selected)
    {
        return Err(selection_changed());
    }
    let bytes = if runtime.cached(&selected.digest) {
        None
    } else {
        Some(
            extensions::compose_bytes(&mut conn, &selected)
                .await?
                .ok_or_else(selection_changed)?,
        )
    };
    drop(conn);
    let actor = user.id.clone();
    let current = std::mem::take(source);
    let (selected, output) = tokio::task::spawn_blocking(move || {
        let output = runtime
            .run(actor, &selected, bytes, &current)
            .map_err(db::internal)?;
        drop(runtime);
        if !protection::preserves_structure(&current, &output) {
            return Err(auth::error(
                400,
                "작성 확장은 멘션, 링크, 코드 또는 서식을 변경할 수 없습니다.",
            ));
        }
        Ok::<_, ServerFnError>((selected, output))
    })
    .await
    .map_err(db::internal)??;
    *source = output;
    execution.selected = Some(selected);
    Ok(Some(execution))
}

pub(super) async fn check_publication(
    conn: &mut AsyncPgConnection,
    actor: &str,
    execution: Option<Execution>,
) -> Result<(), ServerFnError> {
    let Some(execution) = execution else {
        return Ok(());
    };
    let (properties, revision) = accounts::table
        .find(actor)
        .for_share()
        .select((accounts::extension_properties, accounts::extension_revision))
        .first::<(serde_json::Value, i64)>(conn)
        .await
        .map_err(db::internal)?;
    if (execution.applied() && revision != execution.profile_revision)
        || selection(conn, &properties).await? != execution.selected
    {
        return Err(selection_changed());
    }
    Ok(())
}

async fn selection(
    conn: &mut AsyncPgConnection,
    properties: &serde_json::Value,
) -> Result<Option<ComposeDescriptor>, ServerFnError> {
    select(
        extensions::active_compose_descriptors(conn).await?,
        properties,
    )
}

fn select(
    entries: Vec<ComposeDescriptor>,
    properties: &serde_json::Value,
) -> Result<Option<ComposeDescriptor>, ServerFnError> {
    let mut matching = entries.into_iter().filter(|entry| {
        entry
            .when
            .as_ref()
            .is_none_or(|when| properties.get(&when.iri) == Some(&when.equals))
    });
    let selected = matching.next();
    if matching.next().is_some() {
        return Err(auth::error(
            409,
            "이 계정에 적용되는 작성 확장이 둘 이상입니다.",
        ));
    }
    Ok(selected)
}

fn selection_changed() -> ServerFnError {
    auth::error(
        409,
        "작성 확장 또는 프로필이 변경되었습니다. 다시 시도해 주세요.",
    )
}

#[cfg(test)]
mod tests {
    use super::select;
    use crate::{extensions::PropertyCondition, server::extensions::ComposeDescriptor};
    use serde_json::json;

    #[test]
    fn selection_matches_typed_values_and_refuses_ambiguous_hooks() {
        let iri = "https://example.org/ns#enabled";
        let first = ComposeDescriptor {
            id: "org.example.first".into(),
            digest: "first".into(),
            generation: 1,
            when: Some(PropertyCondition {
                iri: iri.into(),
                equals: json!(false),
            }),
        };
        assert!(select(vec![first.clone()], &json!({})).unwrap().is_none());
        assert!(select(vec![first.clone()], &json!({ (iri): "false" }))
            .unwrap()
            .is_none());
        assert_eq!(
            select(vec![first.clone()], &json!({ (iri): false }))
                .unwrap()
                .unwrap()
                .generation,
            1
        );
        let second = ComposeDescriptor {
            id: "org.example.second".into(),
            generation: 2,
            when: None,
            ..first.clone()
        };
        assert!(select(
            vec![second.clone(), first.clone()],
            &json!({ (iri): false })
        )
        .is_err());
        assert!(select(vec![first, second], &json!({ (iri): false })).is_err());
    }
}
