use super::{auth, db};
use crate::api::signup_captcha::{CaptchaProof, QuizQuestion};
use chrono::{DateTime, Duration, Utc};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Jsonb, Nullable, Text},
    OptionalExtension,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(crate) const PACKAGE_ID: &str = "io.github.nyabia.signup-quiz";
const CHALLENGE_TTL: Duration = Duration::minutes(15);
const MAX_QUESTIONS: usize = 200;
const MAX_QUESTION_CHARS: usize = 500;
const MAX_CHOICE_CHARS: usize = 200;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct QuizSettings {
    count: usize,
    questions: Vec<QuizQuestionSettings>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct QuizQuestionSettings {
    prompt: String,
    choices: Vec<String>,
    answer: usize,
}

#[derive(QueryableByName)]
struct StoredAdminSettings {
    #[diesel(sql_type = BigInt)]
    revision: i64,
    #[diesel(sql_type = Nullable<Jsonb>)]
    value: Option<Value>,
}

diesel::table! {
    signup_quiz_challenges (id) {
        id -> Text,
        policy_revision -> Text,
        questions -> Jsonb,
        answers -> Jsonb,
        expires_at -> Timestamptz,
        consumed_at -> Nullable<Timestamptz>,
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = signup_quiz_challenges)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct StoredChallenge {
    policy_revision: String,
    answers: Value,
    expires_at: DateTime<Utc>,
    consumed_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug)]
pub(crate) struct IssuedChallenge {
    pub revision: String,
    pub id: String,
    pub questions: Vec<QuizQuestion>,
}

pub(crate) fn validate_settings(value: &Value) -> Result<(), String> {
    let settings: QuizSettings =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    if !(1..=20).contains(&settings.count) {
        return Err("count must be between 1 and 20".into());
    }
    if settings.questions.is_empty() || settings.questions.len() > MAX_QUESTIONS {
        return Err(format!("questions must contain 1 to {MAX_QUESTIONS} items"));
    }
    if settings.count > settings.questions.len() {
        return Err("count cannot exceed the question bank size".into());
    }
    for (index, question) in settings.questions.iter().enumerate() {
        let prompt = question.prompt.trim();
        if prompt.is_empty()
            || prompt.chars().count() > MAX_QUESTION_CHARS
            || prompt.chars().any(char::is_control)
        {
            return Err(format!("question {index} has invalid prompt text"));
        }
        if !(2..=8).contains(&question.choices.len()) {
            return Err(format!("question {index} must have 2 to 8 choices"));
        }
        for choice in &question.choices {
            let choice = choice.trim();
            if choice.is_empty()
                || choice.chars().count() > MAX_CHOICE_CHARS
                || choice.chars().any(char::is_control)
            {
                return Err(format!("question {index} has invalid choice text"));
            }
        }
        if question.answer >= question.choices.len() {
            return Err(format!("question {index} has an invalid answer"));
        }
    }
    Ok(())
}

async fn stored_settings(
    conn: &mut AsyncPgConnection,
) -> Result<Option<(i64, QuizSettings)>, db::TransactionError> {
    let row = diesel::sql_query(
        "SELECT revision, value FROM extension_admin_settings WHERE package_id = $1",
    )
    .bind::<Text, _>(PACKAGE_ID)
    .get_result::<StoredAdminSettings>(conn)
    .await
    .optional()?;
    let Some(row) = row else {
        return Ok(None);
    };
    let Some(value) = row.value else {
        return Ok(None);
    };
    validate_settings(&value).map_err(|error| db::TransactionError(db::internal(error)))?;
    let settings =
        serde_json::from_value(value).map_err(|error| db::TransactionError(db::internal(error)))?;
    Ok(Some((row.revision, settings)))
}

pub(crate) async fn configuration_revision(
    conn: &mut AsyncPgConnection,
) -> Result<Option<i64>, db::TransactionError> {
    Ok(stored_settings(conn).await?.map(|(revision, _)| revision))
}

pub(crate) async fn configured(conn: &mut AsyncPgConnection) -> Result<bool, db::TransactionError> {
    Ok(configuration_revision(conn).await?.is_some())
}

pub(crate) async fn issue(
    conn: &mut AsyncPgConnection,
    revision: &str,
) -> Result<IssuedChallenge, db::TransactionError> {
    let Some((_, settings)) = stored_settings(conn).await? else {
        return Err(db::internal("signup quiz settings are unavailable").into());
    };
    let seed = *Uuid::new_v4().as_bytes();
    let mut order: Vec<([u8; 32], usize)> = settings
        .questions
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let mut hasher = Sha256::new();
            hasher.update(seed);
            hasher.update((index as u64).to_be_bytes());
            (hasher.finalize().into(), index)
        })
        .collect();
    order.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let selected: Vec<usize> = order
        .into_iter()
        .take(settings.count)
        .map(|(_, index)| index)
        .collect();
    let questions = selected
        .iter()
        .map(|&index| QuizQuestion {
            prompt: settings.questions[index].prompt.trim().to_owned(),
            choices: settings.questions[index]
                .choices
                .iter()
                .map(|choice| choice.trim().to_owned())
                .collect(),
        })
        .collect::<Vec<_>>();
    let answers = selected
        .iter()
        .map(|&index| settings.questions[index].answer as u16)
        .collect::<Vec<_>>();
    let id = Uuid::new_v4().simple().to_string();
    diesel::delete(
        signup_quiz_challenges::table.filter(signup_quiz_challenges::expires_at.lt(Utc::now())),
    )
    .execute(conn)
    .await?;
    diesel::insert_into(signup_quiz_challenges::table)
        .values((
            signup_quiz_challenges::id.eq(&id),
            signup_quiz_challenges::policy_revision.eq(revision),
            signup_quiz_challenges::questions
                .eq(serde_json::to_value(&questions).map_err(db::internal)?),
            signup_quiz_challenges::answers
                .eq(serde_json::to_value(answers).map_err(db::internal)?),
            signup_quiz_challenges::expires_at.eq(Utc::now() + CHALLENGE_TTL),
        ))
        .execute(conn)
        .await?;
    Ok(IssuedChallenge {
        revision: revision.to_owned(),
        id,
        questions,
    })
}

pub(crate) async fn consume(
    proof: &CaptchaProof,
    expected_revision: &str,
) -> Result<(), dioxus::prelude::ServerFnError> {
    if proof.revision != expected_revision {
        return Err(super::signup_captcha::changed());
    }
    let Some(id) = proof
        .challenge_id
        .as_deref()
        .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
    else {
        return Err(auth::error(
            403,
            "가입 확인을 완료한 뒤 다시 시도해 주세요.",
        ));
    };
    let Some(answers) = proof.answers.as_deref() else {
        return Err(auth::error(
            403,
            "가입 확인을 완료한 뒤 다시 시도해 주세요.",
        ));
    };
    if answers.len() > 20 || answers.iter().any(|answer| *answer > 7) {
        return Err(auth::error(
            403,
            "가입 확인을 완료한 뒤 다시 시도해 주세요.",
        ));
    }
    let mut conn = db::connection().await?;
    let result = conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let row = signup_quiz_challenges::table
            .find(id)
            .select(StoredChallenge::as_select())
            .for_update()
            .first::<StoredChallenge>(conn)
            .await
            .optional()?;
        let Some(row) = row else {
            return Err(auth::error(403, "가입 확인을 완료한 뒤 다시 시도해 주세요.").into());
        };
        if row.consumed_at.is_some() || row.expires_at <= Utc::now() {
            return Err(auth::error(403, "가입 확인을 완료한 뒤 다시 시도해 주세요.").into());
        }
        diesel::update(signup_quiz_challenges::table.find(id))
            .set(signup_quiz_challenges::consumed_at.eq(Utc::now()))
            .execute(conn)
            .await?;
        if row.policy_revision != expected_revision {
            return Ok(Err(super::signup_captcha::changed()));
        }
        let expected: Vec<u16> = serde_json::from_value(row.answers).map_err(db::internal)?;
        Ok(if answers == expected.as_slice() { Ok(()) } else {
            Err(auth::error(403, "답이 맞지 않습니다. 새 문제를 받아 다시 시도해 주세요."))
        })
    }).await.map_err(|error| error.0)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_a_bounded_question_bank_and_count() {
        let settings = json!({
            "count": 2,
            "questions": [
                {"prompt": "2 + 2?", "choices": ["3", "4"], "answer": 1},
                {"prompt": "Capital of France?", "choices": ["Paris", "Rome"], "answer": 0}
            ]
        });
        assert!(validate_settings(&settings).is_ok());
    }

    #[test]
    fn rejects_a_count_larger_than_the_bank() {
        let settings = json!({
            "count": 2,
            "questions": [
                {"prompt": "2 + 2?", "choices": ["3", "4"], "answer": 1}
            ]
        });
        assert!(validate_settings(&settings).is_err());
    }

    #[test]
    fn public_question_does_not_serialize_an_answer() {
        let question = QuizQuestion {
            prompt: "2 + 2?".into(),
            choices: vec!["3".into(), "4".into()],
        };
        let value = serde_json::to_value(question).unwrap();
        assert!(value.get("answer").is_none());
    }

    #[test]
    fn sampling_order_has_no_repeated_questions() {
        let mut order = (0..12)
            .map(|index| {
                let mut hasher = Sha256::new();
                hasher.update([7_u8; 16]);
                hasher.update((index as u64).to_be_bytes());
                (hasher.finalize(), index)
            })
            .collect::<Vec<_>>();
        order.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        let selected = order
            .iter()
            .take(7)
            .map(|(_, index)| *index)
            .collect::<Vec<_>>();
        assert_eq!(selected.len(), 7);
        assert_eq!(
            selected
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            7
        );
    }
}
