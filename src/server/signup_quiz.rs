use super::{
    auth, db,
    signup_captcha::{captcha_error, changed, required},
};
use crate::contracts::auth::{CaptchaProof, QuizQuestion};
use chrono::{DateTime, Duration, Utc};
use cookie::{Cookie, SameSite};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Jsonb, Nullable, Text},
    OptionalExtension,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::{
    fullstack::{
        http::{header, HeaderValue},
        FullstackContext,
    },
    prelude::ServerFnError,
    server::axum::extract::ConnectInfo,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{LazyLock, Mutex},
    time::{Duration as StdDuration, Instant},
};
use subtle::ConstantTimeEq;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

pub(crate) const PACKAGE_ID: &str = "io.github.nyabia.signup-quiz";
const CHALLENGE_TTL: Duration = Duration::minutes(15);
const SESSION_TTL_SECONDS: i64 = 24 * 60 * 60;
const SESSION_COOKIE: &str = "nyatilake_signup_session";
const MAX_QUESTIONS: usize = 200;
const MAX_QUESTION_CHARS: usize = 500;
const MAX_ANSWER_CHARS: usize = 200;
const MAX_ANSWERS: usize = 16;

const RATE_BURST: StdDuration = StdDuration::from_secs(8);
const RATE_REQUEST_COST: StdDuration = StdDuration::from_secs(1);
const MAX_RATE_KEYS: usize = 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct QuizSettingsInput {
    count: usize,
    #[serde(default = "default_max_refreshes")]
    max_refreshes: u16,
    questions: Vec<QuizQuestionInput>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
enum QuizQuestionInput {
    Text(TextQuestionInput),
    Legacy(LegacyQuestionInput),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TextQuestionInput {
    prompt: String,
    accepted_answers: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LegacyQuestionInput {
    prompt: String,
    choices: Vec<String>,
    answer: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QuizSettings {
    count: usize,
    max_refreshes: u16,
    questions: Vec<QuizQuestionSettings>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QuizQuestionSettings {
    prompt: String,
    choices: Vec<String>,
    accepted_answers: Vec<String>,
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
        session_hash -> Text,
        questions -> Jsonb,
        answers -> Jsonb,
        issued_at -> Timestamptz,
        expires_at -> Timestamptz,
        consumed_at -> Nullable<Timestamptz>,
        replaced_at -> Nullable<Timestamptz>,
        remaining_refreshes -> Integer,
        continuation_hash -> Nullable<Bytea>,
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = signup_quiz_challenges)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct StoredChallenge {
    policy_revision: String,
    session_hash: String,
    questions: Value,
    answers: Value,
    expires_at: DateTime<Utc>,
    consumed_at: Option<DateTime<Utc>>,
    replaced_at: Option<DateTime<Utc>>,
    remaining_refreshes: i32,
}

#[derive(Clone, Debug)]
pub(crate) struct IssuedChallenge {
    pub revision: String,
    pub id: String,
    pub questions: Vec<QuizQuestion>,
    pub remaining_refreshes: u16,
    pub consumed: bool,
}

#[derive(Clone, Copy, Debug)]
struct Budget {
    credit: StdDuration,
    updated: Instant,
}

impl Budget {
    fn new(now: Instant) -> Self {
        Self {
            credit: RATE_BURST,
            updated: now,
        }
    }

    fn take(&mut self, now: Instant) -> bool {
        self.credit = (self.credit + now.saturating_duration_since(self.updated)).min(RATE_BURST);
        self.updated = now;
        if self.credit < RATE_REQUEST_COST {
            return false;
        }
        self.credit -= RATE_REQUEST_COST;
        true
    }
}

static RATE_LIMITS: LazyLock<Mutex<HashMap<String, Budget>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn default_max_refreshes() -> u16 {
    2
}

fn normalize_text(value: &str, max_chars: usize) -> Option<String> {
    let value = value.trim().nfc().collect::<String>();
    (!value.is_empty()
        && value.chars().count() <= max_chars
        && value.chars().all(|character| !character.is_control()))
    .then_some(value)
}

fn normalize_settings(value: &Value) -> Result<QuizSettings, String> {
    let input: QuizSettingsInput =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    if !(1..=20).contains(&input.count) {
        return Err("count must be between 1 and 20".into());
    }

    if input.questions.is_empty() || input.questions.len() > MAX_QUESTIONS {
        return Err(format!("questions must contain 1 to {MAX_QUESTIONS} items"));
    }
    if input.count > input.questions.len() {
        return Err("count cannot exceed the question bank size".into());
    }
    let questions = input
        .questions
        .into_iter()
        .enumerate()
        .map(|(index, question)| {
            let (prompt, choices, accepted_answers) = match question {
                QuizQuestionInput::Text(question) => {
                    let prompt = normalize_text(&question.prompt, MAX_QUESTION_CHARS)
                        .ok_or_else(|| format!("question {index} has invalid prompt text"))?;
                    if question.accepted_answers.is_empty()
                        || question.accepted_answers.len() > MAX_ANSWERS
                    {
                        return Err(format!(
                            "question {index} must have 1 to {MAX_ANSWERS} accepted answers"
                        ));
                    }
                    let mut accepted_answers = Vec::with_capacity(question.accepted_answers.len());
                    for answer in question.accepted_answers {
                        let answer =
                            normalize_text(&answer, MAX_ANSWER_CHARS).ok_or_else(|| {
                                format!("question {index} has invalid accepted answer text")
                            })?;
                        if !accepted_answers.contains(&answer) {
                            accepted_answers.push(answer);
                        }
                    }
                    if accepted_answers.is_empty() {
                        return Err(format!("question {index} has no usable accepted answers"));
                    }
                    (prompt, Vec::new(), accepted_answers)
                }
                QuizQuestionInput::Legacy(question) => {
                    let prompt = normalize_text(&question.prompt, MAX_QUESTION_CHARS)
                        .ok_or_else(|| format!("question {index} has invalid prompt text"))?;
                    if !(2..=8).contains(&question.choices.len()) {
                        return Err(format!("question {index} must have 2 to 8 choices"));
                    }
                    let choices = question
                        .choices
                        .into_iter()
                        .map(|choice| {
                            normalize_text(&choice, MAX_ANSWER_CHARS)
                                .ok_or_else(|| format!("question {index} has invalid choice text"))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    if question.answer >= choices.len() {
                        return Err(format!("question {index} has an invalid answer"));
                    }
                    (prompt, choices, vec![question.answer.to_string()])
                }
            };
            Ok(QuizQuestionSettings {
                prompt,
                choices,
                accepted_answers,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(QuizSettings {
        count: input.count,
        max_refreshes: input.max_refreshes,
        questions,
    })
}

pub(crate) fn validate_settings(value: &Value) -> Result<(), String> {
    normalize_settings(value).map(|_| ())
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
    let settings =
        normalize_settings(&value).map_err(|error| db::TransactionError(db::internal(error)))?;
    Ok(Some((row.revision, settings)))
}

pub(crate) async fn configuration_revision(
    conn: &mut AsyncPgConnection,
) -> Result<Option<i64>, db::TransactionError> {
    Ok(stored_settings(conn)
        .await?
        .and_then(|(revision, settings)| (settings.count > 0).then_some(revision)))
}

pub(crate) async fn configured(conn: &mut AsyncPgConnection) -> Result<bool, db::TransactionError> {
    Ok(configuration_revision(conn).await?.is_some())
}

fn rate_key() -> String {
    FullstackContext::current()
        .and_then(|context| context.extension::<ConnectInfo<SocketAddr>>())
        .map(|info| format!("ip:{}", info.0.ip()))
        // Missing transport metadata is one shared budget, never one fresh budget per cookie.
        .unwrap_or_else(|| "unknown-peer".to_owned())
}

fn take_rate_budget(key: &str) -> Result<(), ServerFnError> {
    let now = Instant::now();
    let mut budgets = RATE_LIMITS.lock().map_err(|_| {
        captcha_error(
            503,
            "가입 확인을 이용할 수 없습니다. 잠시 후 다시 시도해 주세요.",
        )
    })?;
    if !budgets.contains_key(key) && budgets.len() >= MAX_RATE_KEYS {
        if let Some(evicted) = budgets.keys().next().cloned() {
            budgets.remove(&evicted);
        }
    }
    if budgets
        .entry(key.to_owned())
        .or_insert_with(|| Budget::new(now))
        .take(now)
    {
        Ok(())
    } else {
        Err(captcha_error(
            429,
            "가입 확인 요청이 많습니다. 잠시 후 다시 시도해 주세요.",
        ))
    }
}

fn session_hash_from_request(set_if_missing: bool) -> Result<Option<String>, ServerFnError> {
    let context = FullstackContext::current()
        .ok_or_else(|| auth::error(500, "요청 문맥을 확인할 수 없습니다."))?;
    let headers = context.parts_mut().headers.clone();
    let token = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(Cookie::split_parse)
        .filter_map(Result::ok)
        .find_map(|cookie| {
            let value = cookie.value();
            (cookie.name() == SESSION_COOKIE
                && value.len() == 32
                && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| value.to_owned())
        });
    let Some(token) = token else {
        if !set_if_missing {
            return Ok(None);
        }
        let token = Uuid::new_v4().simple().to_string();
        let cookie = Cookie::build((SESSION_COOKIE, token.as_str()))
            .path("/")
            .http_only(true)
            .same_site(SameSite::Lax)
            .secure(super::config().public_url.starts_with("https://"))
            .max_age(cookie::time::Duration::seconds(SESSION_TTL_SECONDS))
            .build();
        context.add_response_header(
            header::SET_COOKIE,
            HeaderValue::from_str(&cookie.to_string()).map_err(db::internal)?,
        );
        context.add_response_header(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        return Ok(Some(session_hash(&token)));
    };
    Ok(Some(session_hash(&token)))
}

fn session_hash(token: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(token.as_bytes()))
}

fn public_question(question: &QuizQuestionSettings) -> QuizQuestion {
    QuizQuestion {
        prompt: question.prompt.clone(),
        choices: question.choices.clone(),
    }
}

fn select_questions(settings: &QuizSettings) -> (Vec<QuizQuestion>, Vec<Vec<String>>) {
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
    let selected = order
        .into_iter()
        .take(settings.count)
        .map(|(_, index)| index);
    let mut questions = Vec::new();
    let mut answers = Vec::new();
    for index in selected {
        questions.push(public_question(&settings.questions[index]));
        answers.push(settings.questions[index].accepted_answers.clone());
    }
    (questions, answers)
}

fn remaining_refreshes(value: i32) -> Result<u16, db::TransactionError> {
    u16::try_from(value)
        .map_err(|_| db::TransactionError(db::internal("invalid signup quiz refresh count")))
}

fn challenge_result(
    id: &str,
    row: StoredChallenge,
) -> Result<IssuedChallenge, db::TransactionError> {
    Ok(IssuedChallenge {
        revision: row.policy_revision,
        id: id.to_owned(),
        questions: serde_json::from_value(row.questions).map_err(db::internal)?,
        remaining_refreshes: remaining_refreshes(row.remaining_refreshes)?,
        consumed: row.consumed_at.is_some() || row.replaced_at.is_some(),
    })
}

async fn current_challenge(
    conn: &mut AsyncPgConnection,
    revision: &str,
    session: &str,
) -> Result<Option<(String, StoredChallenge)>, db::TransactionError> {
    let row = signup_quiz_challenges::table
        .filter(signup_quiz_challenges::policy_revision.eq(revision))
        .filter(signup_quiz_challenges::session_hash.eq(session))
        .filter(signup_quiz_challenges::replaced_at.is_null())
        .filter(signup_quiz_challenges::expires_at.gt(Utc::now()))
        .order(signup_quiz_challenges::issued_at.desc())
        .select((signup_quiz_challenges::id, StoredChallenge::as_select()))
        .first::<(String, StoredChallenge)>(conn)
        .await
        .optional()?;
    Ok(row)
}

async fn insert_challenge(
    conn: &mut AsyncPgConnection,
    revision: &str,
    session: &str,
    remaining: u16,
) -> Result<IssuedChallenge, db::TransactionError> {
    let Some((_, settings)) = stored_settings(conn).await? else {
        return Err(db::internal("signup quiz settings are unavailable").into());
    };
    let (questions, answers) = select_questions(&settings);
    let id = Uuid::new_v4().simple().to_string();
    let issued_at = Utc::now();
    diesel::delete(
        signup_quiz_challenges::table.filter(signup_quiz_challenges::expires_at.lt(issued_at)),
    )
    .execute(conn)
    .await?;
    diesel::insert_into(signup_quiz_challenges::table)
        .values((
            signup_quiz_challenges::id.eq(&id),
            signup_quiz_challenges::policy_revision.eq(revision),
            signup_quiz_challenges::session_hash.eq(session),
            signup_quiz_challenges::questions
                .eq(serde_json::to_value(&questions).map_err(db::internal)?),
            signup_quiz_challenges::answers
                .eq(serde_json::to_value(&answers).map_err(db::internal)?),
            signup_quiz_challenges::issued_at.eq(issued_at),
            signup_quiz_challenges::expires_at.eq(issued_at + CHALLENGE_TTL),
            signup_quiz_challenges::remaining_refreshes.eq(i32::from(remaining)),
        ))
        .execute(conn)
        .await?;
    Ok(IssuedChallenge {
        revision: revision.to_owned(),
        id,
        questions,
        remaining_refreshes: remaining,
        consumed: false,
    })
}

pub(crate) async fn resume_or_issue(revision: &str) -> Result<IssuedChallenge, ServerFnError> {
    let session = session_hash_from_request(true)?
        .ok_or_else(|| auth::error(500, "가입 확인 세션을 만들 수 없습니다."))?;
    let key = rate_key();
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        diesel::sql_query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind::<Text, _>(&session)
            .execute(conn)
            .await?;
        if let Some((id, row)) = current_challenge(conn, revision, &session).await? {
            return challenge_result(&id, row);
        }
        take_rate_budget(&key).map_err(db::TransactionError)?;
        let settings = stored_settings(conn).await?.ok_or_else(|| {
            db::TransactionError(db::internal("signup quiz settings are unavailable"))
        })?;
        insert_challenge(conn, revision, &session, settings.1.max_refreshes).await
    })
    .await
    .map_err(|error| error.0)
}

async fn redraw_on(
    conn: &mut AsyncPgConnection,
    revision: &str,
    challenge_id: &str,
    session: &str,
    rate_key: &str,
) -> Result<IssuedChallenge, db::TransactionError> {
    diesel::sql_query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind::<Text, _>(session)
        .execute(conn)
        .await?;
    let row = signup_quiz_challenges::table
        .find(challenge_id)
        .select(StoredChallenge::as_select())
        .for_update()
        .first::<StoredChallenge>(conn)
        .await
        .optional()?;
    let Some(row) = row else {
        return Err(required().into());
    };
    if row.session_hash != session
        || row.policy_revision != revision
        || row.expires_at <= Utc::now()
        || row.replaced_at.is_some()
    {
        return Err(required().into());
    }
    let remaining = remaining_refreshes(row.remaining_refreshes)?;
    if remaining == 0 {
        return Err(captcha_error(429, "새 가입 확인 문제를 더 받을 수 없습니다.").into());
    }
    take_rate_budget(rate_key).map_err(db::TransactionError)?;
    diesel::update(signup_quiz_challenges::table.find(challenge_id))
        .set((
            signup_quiz_challenges::replaced_at.eq(Utc::now()),
            signup_quiz_challenges::continuation_hash.eq(None::<Vec<u8>>),
        ))
        .execute(conn)
        .await?;
    insert_challenge(conn, revision, session, remaining - 1).await
}

pub(crate) async fn redraw(
    challenge_id: &str,
    revision: &str,
) -> Result<IssuedChallenge, ServerFnError> {
    let session = challenge_session(challenge_id)?;
    let key = rate_key();
    let mut conn = db::connection().await?;
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        redraw_on(conn, revision, challenge_id, &session, &key).await
    })
    .await
    .map_err(|error| error.0)
}

fn answers_match(
    submitted: &[String],
    expected: &[Vec<String>],
    questions: &[QuizQuestion],
) -> bool {
    submitted.len() == expected.len()
        && submitted
            .iter()
            .zip(expected)
            .zip(questions)
            .all(|((answer, accepted), question)| {
                let Some(answer) = normalize_text(answer, MAX_ANSWER_CHARS) else {
                    return false;
                };
                if question.choices.is_empty() {
                    accepted.iter().any(|candidate| candidate == &answer)
                } else {
                    accepted
                        .as_slice()
                        .first()
                        .is_some_and(|candidate| candidate == &answer)
                }
            })
}

fn quiz_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn challenge_session(challenge_id: &str) -> Result<String, ServerFnError> {
    if !quiz_id(challenge_id) {
        return Err(required());
    }
    session_hash_from_request(false)?.ok_or_else(required)
}

pub(super) fn verification_session(challenge_id: &str) -> Result<String, ServerFnError> {
    let session = challenge_session(challenge_id)?;
    take_rate_budget(&rate_key())?;
    Ok(session)
}

fn continuation_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

pub(super) async fn verify_on(
    conn: &mut AsyncPgConnection,
    revision: &str,
    id: &str,
    answers: &[String],
    session: &str,
) -> Result<Option<CaptchaProof>, db::TransactionError> {
    let row = signup_quiz_challenges::table
        .find(id)
        .filter(signup_quiz_challenges::session_hash.eq(session))
        .select(StoredChallenge::as_select())
        .for_update()
        .first::<StoredChallenge>(conn)
        .await
        .optional()?
        .ok_or_else(required)?;
    let now = Utc::now();
    if row.consumed_at.is_some() || row.replaced_at.is_some() || row.expires_at <= now {
        return Err(required().into());
    }
    if row.policy_revision != revision {
        return Err(changed().into());
    }

    let expected: Vec<Vec<String>> = serde_json::from_value(row.answers).map_err(db::internal)?;
    let questions: Vec<QuizQuestion> =
        serde_json::from_value(row.questions).map_err(db::internal)?;
    // A failed answer still spends this challenge; only a match gets a continuation.
    let token =
        answers_match(answers, &expected, &questions).then(|| Uuid::new_v4().simple().to_string());
    let hash = token.as_deref().map(continuation_hash);
    diesel::update(signup_quiz_challenges::table.find(id))
        .set((
            signup_quiz_challenges::consumed_at.eq(now),
            signup_quiz_challenges::continuation_hash.eq(hash.as_ref().map(|hash| hash.as_slice())),
        ))
        .execute(conn)
        .await?;
    Ok(token.map(|token| CaptchaProof {
        revision: revision.to_owned(),
        token: Some(token),
        challenge_id: Some(id.to_owned()),
    }))
}

pub(super) struct Continuation {
    challenge_id: String,
    session_hash: String,
    token_hash: [u8; 32],
}

impl Continuation {
    pub(super) async fn prepare(
        conn: &mut AsyncPgConnection,
        proof: CaptchaProof,
    ) -> Result<Self, ServerFnError> {
        let id = proof.challenge_id.ok_or_else(required)?;
        let session = challenge_session(&id)?;
        let token = proof
            .token
            .as_deref()
            .filter(|token| quiz_id(token))
            .ok_or_else(required)?;
        let continuation = Self {
            challenge_id: id,
            session_hash: session,
            token_hash: continuation_hash(token),
        };
        continuation.check(conn, &proof.revision, false).await?;
        Ok(continuation)
    }

    async fn check(
        &self,
        conn: &mut AsyncPgConnection,
        revision: &str,
        lock: bool,
    ) -> Result<(), ServerFnError> {
        use signup_quiz_challenges as challenges;
        let query = challenges::table
            .find(&self.challenge_id)
            .filter(challenges::policy_revision.eq(revision))
            .filter(challenges::session_hash.eq(&self.session_hash))
            .filter(challenges::replaced_at.is_null())
            .select((challenges::continuation_hash, challenges::expires_at));
        let row = if lock {
            query
                .for_update()
                .first::<(Option<Vec<u8>>, DateTime<Utc>)>(conn)
                .await
        } else {
            query.first::<(Option<Vec<u8>>, DateTime<Utc>)>(conn).await
        };
        match row.optional().map_err(db::internal)? {
            Some((Some(hash), expires_at))
                if expires_at > Utc::now()
                    && bool::from(self.token_hash.as_slice().ct_eq(hash.as_slice())) =>
            {
                Ok(())
            }
            _ => Err(required()),
        }
    }

    pub(super) async fn confirm(
        self,
        conn: &mut AsyncPgConnection,
        revision: &str,
    ) -> Result<(), ServerFnError> {
        self.check(conn, revision, true).await?;
        diesel::update(signup_quiz_challenges::table.find(self.challenge_id))
            .set(signup_quiz_challenges::continuation_hash.eq(None::<Vec<u8>>))
            .execute(conn)
            .await
            .map_err(db::internal)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
