use super::{auth, db, federation, outbox, schema::accounts};
use crate::models::profile_fields::{
    ProfileField, ProfileFieldInput, ProfileFieldPart, ProfileFieldsEditor, PROFILE_FIELD_LENGTH,
    PROFILE_FIELD_LIMIT,
};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::Value;

pub(super) async fn editor(
    conn: &mut AsyncPgConnection,
    account_id: &str,
) -> Result<ProfileFieldsEditor, ServerFnError> {
    let (revision, value) = accounts::table
        .find(account_id)
        .select((accounts::profile_fields_revision, accounts::profile_fields))
        .first::<(i64, Value)>(conn)
        .await
        .map_err(db::internal)?;
    let fields = serde_json::from_value(value).map_err(db::internal)?;
    Ok(ProfileFieldsEditor { revision, fields })
}

pub(crate) async fn save(
    account_id: String,
    revision: i64,
    input: Vec<ProfileFieldInput>,
) -> Result<ProfileFieldsEditor, ServerFnError> {
    let user = auth::mutation_user().await?;
    auth::ensure_local_actor(&user)?;
    if user.id != account_id {
        return Err(auth::error(409, "로그인 계정이 바뀌었습니다."));
    }
    let fields = validate(input)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            store(conn, &user.id, revision, fields)
                .await
                .map_err(Into::into)
        })
        .await
        .map_err(|e| e.0)
}

async fn store(
    conn: &mut AsyncPgConnection,
    account_id: &str,
    revision: i64,
    fields: Vec<ProfileFieldInput>,
) -> Result<ProfileFieldsEditor, ServerFnError> {
    let (current_revision, current) = accounts::table
        .find(account_id)
        .select((accounts::profile_fields_revision, accounts::profile_fields))
        .for_update()
        .first::<(i64, Value)>(conn)
        .await
        .map_err(db::internal)?;
    if revision != current_revision {
        return Err(auth::error(
            409,
            "프로필 추가 정보가 변경되었습니다. 다시 불러온 뒤 저장해 주세요.",
        ));
    }
    let next = serde_json::to_value(&fields).map_err(db::internal)?;
    if current == next {
        return Ok(ProfileFieldsEditor { revision, fields });
    }

    outbox::ensure_outbox_budget(conn).await?;
    let revision = diesel::update(accounts::table.find(account_id))
        .set((
            accounts::profile_fields.eq(next),
            accounts::profile_fields_revision.eq(revision + 1),
        ))
        .returning(accounts::profile_fields_revision)
        .get_result::<i64>(conn)
        .await
        .map_err(db::internal)?;
    federation::outgoing::enqueue_actor_updated(conn, account_id).await?;
    outbox::emit_event(
        conn,
        "settings.updated",
        account_id,
        1,
        serde_json::json!({"account_id": account_id}),
    )
    .await?;

    Ok(ProfileFieldsEditor { revision, fields })
}

fn validate(mut input: Vec<ProfileFieldInput>) -> Result<Vec<ProfileFieldInput>, ServerFnError> {
    if input.len() > PROFILE_FIELD_LIMIT {
        return Err(auth::error(
            400,
            "프로필 추가 정보는 4개까지 작성할 수 있습니다.",
        ));
    }
    for field in &mut input {
        clean(&mut field.name)?;
        clean(&mut field.value)?;
    }
    Ok(input)
}

fn clean(text: &mut String) -> Result<(), ServerFnError> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.chars().nth(PROFILE_FIELD_LENGTH).is_some()
        || trimmed.chars().any(char::is_control)
    {
        return Err(auth::error(
            400,
            "항목 이름과 값은 각각 1~255자여야 합니다.",
        ));
    }
    let start = text.len() - text.trim_start().len();
    let end = start + trimmed.len();
    text.truncate(end);
    if start > 0 {
        drop(text.drain(..start));
    }
    Ok(())
}

pub(super) async fn for_profile(
    conn: &mut AsyncPgConnection,
    account_id: &str,
    local: bool,
) -> Result<Vec<ProfileField>, ServerFnError> {
    let value = accounts::table
        .find(account_id)
        .select(accounts::profile_fields)
        .first::<Value>(conn)
        .await
        .map_err(db::internal)?;
    if local {
        let fields: Vec<ProfileFieldInput> = serde_json::from_value(value).map_err(db::internal)?;
        Ok(fields
            .into_iter()
            .map(|field| ProfileField {
                name: field.name,
                value: plain_parts(&field.value),
            })
            .collect())
    } else {
        serde_json::from_value(value).map_err(db::internal)
    }
}

pub(super) fn safe_href(raw: &str) -> Option<&str> {
    let (scheme, _) = raw.split_once("://")?;
    (raw.len() <= 2_048
        && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && nyatilake_mfm::is_safe_url(raw))
    .then_some(raw)
}

pub(super) fn plain_parts(text: &str) -> Vec<ProfileFieldPart> {
    let mut output = Vec::new();
    visit_plain_parts(text, |text, href| {
        push_part(&mut output, text, href);
        true
    });
    output
}

pub(super) fn visit_plain_parts(text: &str, mut visit: impl FnMut(&str, Option<&str>) -> bool) {
    if let Some(href) = safe_href(text) {
        visit(text, Some(href));
        return;
    }

    let delim = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`');
    for token in text.split_inclusive(delim) {
        let word = token.trim_end_matches(delim);
        let candidate = word.trim_start_matches(['(', '[', '{']);
        let open = word.len() - candidate.len();
        let candidate = candidate.trim_end_matches(['.', ',', '。', '、']);
        let candidate = word[..open].chars().rev().fold(candidate, |candidate, ch| {
            let close = match ch {
                '(' => ')',
                '[' => ']',
                _ => '}',
            };
            candidate.strip_suffix(close).unwrap_or(candidate)
        });
        let more = if let Some(href) = safe_href(candidate) {
            visit(&token[..open], None)
                && visit(candidate, Some(href))
                && visit(&token[open + candidate.len()..], None)
        } else {
            visit(token, None)
        };
        if !more {
            break;
        }
    }
}

pub(super) fn push_part(out: &mut Vec<ProfileFieldPart>, text: &str, href: Option<&str>) {
    if text.is_empty() {
        return;
    }
    if let Some(part) = out.last_mut().filter(|part| part.href.as_deref() == href) {
        part.text.push_str(text);
    } else {
        out.push(ProfileFieldPart {
            text: text.to_owned(),
            href: href.map(str::to_owned),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_fields_validate_unicode_rows_and_clear() {
        let field = ProfileFieldInput {
            name: " 링크 ".into(),
            value: "🦁".repeat(255),
        };
        let saved = validate(vec![field.clone()]).unwrap();
        assert_eq!(saved[0].name, "링크");
        assert_eq!(saved[0].value, field.value);
        assert!(validate(vec![field.clone(); 5]).is_err());
        assert!(validate(vec![ProfileFieldInput {
            value: "🦁".repeat(256),
            ..field.clone()
        }])
        .is_err());
        assert!(validate(vec![ProfileFieldInput {
            name: " ".into(),
            ..field
        }])
        .is_err());
        assert!(validate(vec![]).unwrap().is_empty());
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn profile_fields_save_preserves_order_rejects_stale_writes_and_clears() {
        use clap::Parser;
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let owner = "profile_fields_owner";
        let other = "profile_fields_other";
        for id in [owner, other] {
            diesel::insert_into(accounts::table)
                .values((
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq("Separate name"),
                    accounts::bio.eq("Separate bio"),
                    accounts::password_hash.eq("!"),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }

        let field = |name: &str, value: &str| ProfileFieldInput {
            name: name.into(),
            value: value.into(),
        };
        let mut draft = vec![field("웹", "https://example.org"), field("이름", "🦁")];
        let first = store(&mut conn, owner, 0, draft.clone()).await.unwrap();
        draft.swap(0, 1);
        let reordered = store(&mut conn, owner, first.revision, draft.clone())
            .await
            .unwrap();
        let stale = store(&mut conn, owner, first.revision, vec![])
            .await
            .unwrap_err();
        assert!(matches!(
            stale,
            ServerFnError::ServerError { code: 409, .. }
        ));
        assert_eq!(editor(&mut conn, owner).await.unwrap().fields, draft);
        assert!(editor(&mut conn, other).await.unwrap().fields.is_empty());

        let profile = for_profile(&mut conn, owner, true).await.unwrap();
        assert_eq!(profile[0].name, "이름");
        assert_eq!(
            profile[1].value[0].href.as_deref(),
            Some("https://example.org")
        );
        let old_revision = reordered.revision;
        assert_eq!(
            store(&mut conn, owner, old_revision, draft)
                .await
                .unwrap()
                .revision,
            old_revision
        );
        store(&mut conn, owner, old_revision, vec![]).await.unwrap();
        assert!(for_profile(&mut conn, owner, true)
            .await
            .unwrap()
            .is_empty());

        let labels = accounts::table
            .find(owner)
            .select((accounts::display_name, accounts::bio))
            .first::<(String, String)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(
            labels,
            ("Separate name".to_owned(), "Separate bio".to_owned())
        );
    }
}
