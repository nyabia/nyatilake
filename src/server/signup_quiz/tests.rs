use super::*;
use diesel::sql_types::{Jsonb, Text};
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
fn accepts_text_aliases_and_zero_redraws_but_not_zero_questions() {
    let settings = json!({
        "count": 1,
        "max_refreshes": 0,
        "questions": [{
            "prompt": "  e\u{301} ",
            "accepted_answers": [" cafe\u{301} ", " café "]
        }]
    });
    let normalized = normalize_settings(&settings).unwrap();
    assert_eq!(normalized.count, 1);
    let mut empty = settings.clone();
    empty["count"] = json!(0);
    assert!(validate_settings(&empty).is_err());
    assert_eq!(normalized.max_refreshes, 0);
    assert_eq!(normalized.questions[0].prompt, "é");
    assert_eq!(normalized.questions[0].accepted_answers, ["café"]);
    assert!(normalized.questions[0].choices.is_empty());
}

#[test]
fn legacy_choice_settings_become_decimal_answer_strings() {
    let settings = json!({
        "count": 1,
        "questions": [{
            "prompt": "  2 + 2? ",
            "choices": [" 3 ", " 4 "],
            "answer": 1
        }]
    });
    let normalized = normalize_settings(&settings).unwrap();
    assert_eq!(normalized.max_refreshes, 2);
    assert_eq!(normalized.questions[0].prompt, "2 + 2?");
    assert_eq!(normalized.questions[0].choices, ["3", "4"]);
    assert_eq!(normalized.questions[0].accepted_answers, ["1"]);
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

#[test]
fn rate_budget_allows_a_bounded_burst() {
    let key = format!("unit-rate-{}", Uuid::new_v4());
    for _ in 0..8 {
        assert!(take_rate_budget(&key).is_ok());
    }
    assert!(take_rate_budget(&key).is_err());
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn postgres_challenges_resume_replace_burn_and_expire_atomically() {
    use diesel_async::AsyncConnection;
    use dioxus::prelude::ServerFnError;

    let url = isolated_url();
    db::migrate(url.clone(), None).await.unwrap();
    let package_digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let settings = json!({
        "count": 1,
        "max_refreshes": 2,
        "questions": [{
            "prompt": "What is the normalized answer?",
            "accepted_answers": ["cafe\u{301}", " café "]
        }]
    });
    let session = format!("quiz-test-session-{}", Uuid::new_v4());
    let other_session = format!("quiz-test-other-{}", Uuid::new_v4());
    let policy_revision = "quiz-test-revision";

    let mut setup = AsyncPgConnection::establish(&url).await.unwrap();
    diesel::sql_query(
        "INSERT INTO extension_packages (id, digest, manifest, approved, enabled, generation) \
         VALUES ($1, $2, '{}'::jsonb, ARRAY['signup-captcha']::text[], false, 0) \
         ON CONFLICT (id) DO UPDATE SET digest = EXCLUDED.digest",
    )
    .bind::<Text, _>(PACKAGE_ID)
    .bind::<Text, _>(package_digest)
    .execute(&mut setup)
    .await
    .unwrap();
    diesel::sql_query(
        "INSERT INTO extension_admin_settings (package_id, schema_version, revision, value) \
         VALUES ($1, 1, 1, $2) \
         ON CONFLICT (package_id) DO UPDATE SET revision = EXCLUDED.revision, value = EXCLUDED.value",
    )
    .bind::<Text, _>(PACKAGE_ID)
    .bind::<Jsonb, _>(settings)
    .execute(&mut setup)
    .await
    .unwrap();
    let initial = insert_challenge(&mut setup, policy_revision, &session, 2)
        .await
        .unwrap();
    drop(setup);

    let mut resumed_conn = AsyncPgConnection::establish(&url).await.unwrap();
    let resumed = current_for_test(&mut resumed_conn, policy_revision, &session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.id, initial.id);
    assert_eq!(resumed.remaining_refreshes, 2);
    drop(resumed_conn);

    let left_url = url.clone();
    let right_url = url.clone();
    let left_old_id = initial.id.clone();
    let right_old_id = initial.id.clone();
    let left_session = session.clone();
    let right_session = session.clone();
    let left = async move {
        let mut conn = AsyncPgConnection::establish(&left_url).await.unwrap();
        conn.transaction::<_, db::TransactionError, _>(async |conn| {
            redraw_on(
                conn,
                policy_revision,
                &left_old_id,
                &left_session,
                "quiz-rate-left",
            )
            .await
        })
        .await
    };
    let right = async move {
        let mut conn = AsyncPgConnection::establish(&right_url).await.unwrap();
        conn.transaction::<_, db::TransactionError, _>(async |conn| {
            redraw_on(
                conn,
                policy_revision,
                &right_old_id,
                &right_session,
                "quiz-rate-right",
            )
            .await
        })
        .await
    };
    let (left, right) = tokio::join!(left, right);
    assert_eq!(left.is_ok() as u8 + right.is_ok() as u8, 1);
    let current = left.ok().or_else(|| right.ok()).unwrap();
    assert_eq!(current.remaining_refreshes, 1);

    let mut check = AsyncPgConnection::establish(&url).await.unwrap();
    assert!(
        verify_for_test(&mut check, policy_revision, &initial.id, "café", &session)
            .await
            .is_err()
    );
    assert!(verify_for_test(
        &mut check,
        policy_revision,
        &current.id,
        "café",
        &other_session,
    )
    .await
    .is_err());

    let wrong = verify_for_test(&mut check, policy_revision, &current.id, "wrong", &session)
        .await
        .unwrap();
    assert!(wrong.is_none());
    assert!(
        verify_for_test(&mut check, policy_revision, &current.id, "café", &session)
            .await
            .is_err()
    );

    let replacement = redraw_on(
        &mut check,
        policy_revision,
        &current.id,
        &session,
        "quiz-rate-replacement",
    )
    .await
    .unwrap();
    assert_eq!(replacement.remaining_refreshes, 0);
    let limit = redraw_on(
        &mut check,
        policy_revision,
        &replacement.id,
        &session,
        "quiz-rate-limit",
    )
    .await
    .unwrap_err();
    match limit.0 {
        ServerFnError::ServerError { code, .. } => assert_eq!(code, 429),
        other => panic!("expected 429, got {other:?}"),
    }

    let proof = verify_for_test(
        &mut check,
        policy_revision,
        &replacement.id,
        " cafe\u{301} ",
        &session,
    )
    .await
    .unwrap()
    .unwrap();
    assert!(verify_for_test(
        &mut check,
        policy_revision,
        &replacement.id,
        "café",
        &session
    )
    .await
    .is_err());

    let continuation = continuation_for_test(&proof, &session);
    assert!(continuation
        .check(&mut check, policy_revision, false)
        .await
        .is_ok());
    assert!(continuation
        .check(&mut check, "new-revision", false)
        .await
        .is_err());
    assert!(continuation_for_test(&proof, &other_session)
        .check(&mut check, policy_revision, false)
        .await
        .is_err());
    let mut wrong_challenge = continuation_for_test(&proof, &session);
    wrong_challenge.challenge_id = current.id;
    assert!(wrong_challenge
        .check(&mut check, policy_revision, false)
        .await
        .is_err());

    let mut competing = AsyncPgConnection::establish(&url).await.unwrap();
    let (left, right) = tokio::join!(
        confirm_for_test(&mut check, policy_revision, continuation),
        confirm_for_test(
            &mut competing,
            policy_revision,
            continuation_for_test(&proof, &session)
        ),
    );
    assert_ne!(left.is_ok(), right.is_ok());
    assert!(continuation_for_test(&proof, &session)
        .check(&mut check, policy_revision, false)
        .await
        .is_err());

    let redrawable = insert_challenge(&mut check, policy_revision, &session, 1)
        .await
        .unwrap();
    let proof = verify_for_test(
        &mut check,
        policy_revision,
        &redrawable.id,
        "café",
        &session,
    )
    .await
    .unwrap()
    .unwrap();
    let continuation = continuation_for_test(&proof, &session);
    check
        .transaction::<_, db::TransactionError, _>(async |conn| {
            redraw_on(
                conn,
                policy_revision,
                &redrawable.id,
                &session,
                "quiz-rate-proved",
            )
            .await
        })
        .await
        .unwrap();
    assert!(confirm_for_test(&mut check, policy_revision, continuation)
        .await
        .is_err());

    let expired = insert_challenge(&mut check, policy_revision, &session, 0)
        .await
        .unwrap();
    let proof = verify_for_test(&mut check, policy_revision, &expired.id, "café", &session)
        .await
        .unwrap()
        .unwrap();
    let continuation = continuation_for_test(&proof, &session);
    continuation
        .check(&mut check, policy_revision, false)
        .await
        .unwrap();
    diesel::update(signup_quiz_challenges::table.find(&expired.id))
        .set(signup_quiz_challenges::expires_at.eq(Utc::now() - Duration::seconds(1)))
        .execute(&mut check)
        .await
        .unwrap();
    assert!(confirm_for_test(&mut check, policy_revision, continuation)
        .await
        .is_err());

    diesel::delete(
        signup_quiz_challenges::table.filter(signup_quiz_challenges::session_hash.eq(&session)),
    )
    .execute(&mut check)
    .await
    .unwrap();
}

async fn verify_for_test(
    conn: &mut AsyncPgConnection,
    revision: &str,
    id: &str,
    answer: &str,
    session: &str,
) -> Result<Option<CaptchaProof>, db::TransactionError> {
    let answers = [answer.to_owned()];
    conn.transaction(async |conn| verify_on(conn, revision, id, &answers, session).await)
        .await
}

fn continuation_for_test(proof: &CaptchaProof, session: &str) -> Continuation {
    Continuation {
        challenge_id: proof.challenge_id.clone().unwrap(),
        session_hash: session.to_owned(),
        token_hash: continuation_hash(proof.token.as_deref().unwrap()),
    }
}

async fn confirm_for_test(
    conn: &mut AsyncPgConnection,
    revision: &str,
    continuation: Continuation,
) -> Result<(), db::TransactionError> {
    conn.transaction(async |conn| Ok(continuation.confirm(conn, revision).await?))
        .await
}

async fn current_for_test(
    conn: &mut AsyncPgConnection,
    revision: &str,
    session: &str,
) -> Result<Option<IssuedChallenge>, db::TransactionError> {
    current_challenge(conn, revision, session)
        .await?
        .map(|(id, row)| challenge_result(&id, row))
        .transpose()
}

#[tokio::test]
#[ignore = "requires a fresh, isolated NYATILAKE_TEST_DATABASE_URL ending in _test"]
async fn http_quiz_first_step_and_one_use_signup_continuation() {
    use crate::server::{config::Config, private_responses, CONFIG};
    use clap::Parser;
    use dioxus::server::{
        axum::{middleware, Router},
        DioxusRouterExt, ServeConfig,
    };
    use reqwest::{Client, StatusCode};
    let url = isolated_url();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    CONFIG.get_or_init(|| Config::parse_from(["test", "--public-url", &base]));
    db::migrate(url.clone(), None).await.unwrap();
    db::init_pool(&url, 4).await.unwrap();
    let mut conn = db::connection().await.unwrap();
    let digest = "abcdef0123456789".repeat(4);
    let manifest: Value =
        serde_json::from_str(include_str!("../../../plugins/signup-quiz/manifest.json")).unwrap();
    let bank = json!({"count":1,"max_refreshes":1,"questions":[{"prompt":"Fixture prompt?","accepted_answers":["fixture-answer"]}]});
    // Refuse to overwrite existing installations. Run this test by itself against a new DB.
    diesel::sql_query("INSERT INTO extension_packages (id,digest,manifest,approved,enabled,generation) VALUES ($1,$2,$3,ARRAY['signup-captcha'],true,1)")
        .bind::<Text,_>(PACKAGE_ID).bind::<Text,_>(&digest).bind::<Jsonb,_>(&manifest).execute(&mut conn).await.unwrap();
    diesel::sql_query("INSERT INTO extension_admin_settings (package_id,schema_version,revision,value) VALUES ($1,1,1,$2)").bind::<Text,_>(PACKAGE_ID).bind::<Jsonb,_>(bank).execute(&mut conn).await.unwrap();
    diesel::sql_query("UPDATE signup_captcha_settings SET package_id=$1,package_digest=$2,site_key='' WHERE singleton").bind::<Text,_>(PACKAGE_ID).bind::<Text,_>(&digest).execute(&mut conn).await.unwrap();
    diesel::sql_query(
        "UPDATE site_settings SET initial_setup=false,registration_open=true WHERE id",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    diesel::sql_query(
        "INSERT INTO accounts (id, username, display_name, password_hash, is_admin) VALUES \
         ('quiz-existing', 'quiz_existing', 'quiz_existing', 'unused', false)",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    drop(conn);
    let app = Router::new()
        .serve_api_application(ServeConfig::new(), crate::ui::App)
        .layer(middleware::map_response(private_responses));
    let server = tokio::spawn(async move {
        dioxus::server::axum::serve(listener, app).await.unwrap();
    });
    let http = Client::new();
    let endpoint = format!("{base}/api/signup/captcha");
    let first = http.get(&endpoint).send().await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(first.headers()["cache-control"], "private, no-store");
    let cookie = first.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
    let cookie = cookie.split(';').next().unwrap();
    let first: Value = first.json().await.unwrap();
    let quiz = &first["LocalQuiz"];
    assert_eq!(quiz["remaining_refreshes"], 1);
    assert!(!first.to_string().contains("fixture-answer"));
    let get = || http.get(&endpoint).header("cookie", cookie);
    assert_eq!(
        get().send().await.unwrap().json::<Value>().await.unwrap(),
        first
    );
    let answers = |q: &Value, answer: &str| json!({"revision":q["revision"],"challenge_id":q["challenge_id"],"answers":[answer]});
    let verify = |cookie: &str, q: &Value, answer: &str| {
        http.post(format!("{endpoint}/verify"))
            .header("cookie", cookie)
            .json(&answers(q, answer))
    };
    let submit = |cookie: &str, username: &str, proof: &Value| {
        http.post(format!("{base}/api/signup"))
            .header("origin", &base)
            .header("cookie", cookie)
            .json(&json!({"username":username,"password":"local-fixture","captcha":proof}))
    };
    let legacy = answers(quiz, "fixture-answer");
    assert_eq!(
        submit(cookie, "quiz_fixture", &legacy)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        verify(cookie, quiz, "fixture-answer")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        verify(cookie, quiz, "wrong")
            .header("origin", &base)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        verify(cookie, quiz, "fixture-answer")
            .header("origin", &base)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let resumed = get().send().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(resumed["LocalQuiz"]["consumed"], true);
    assert_eq!(resumed["LocalQuiz"]["remaining_refreshes"], 1);
    let redraw = |q: &Value| {
        http.post(format!("{endpoint}/redraw"))
            .header("cookie", cookie)
            .json(&json!({"challenge_id":q["challenge_id"]}))
    };
    assert_eq!(
        redraw(quiz).send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let next = redraw(quiz).header("origin", &base).send().await.unwrap();
    assert_eq!(next.status(), StatusCode::OK);
    let next = next.json::<Value>().await.unwrap();
    let next = &next["LocalQuiz"];
    assert_ne!(next["challenge_id"], quiz["challenge_id"]);
    assert_eq!(next["remaining_refreshes"], 0);
    assert_eq!(
        redraw(next)
            .header("origin", &base)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    let accepted = verify(cookie, next, "fixture-answer")
        .header("origin", &base)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);
    assert_eq!(accepted.headers()["cache-control"], "private, no-store");
    let proof = accepted.json::<Value>().await.unwrap();
    assert!(proof.get("answers").is_none());

    let stolen_cookie = format!("{SESSION_COOKIE}={}", Uuid::new_v4().simple());
    let stolen = submit(&stolen_cookie, "quiz_fixture", &proof)
        .send()
        .await
        .unwrap();
    assert_eq!(stolen.status(), StatusCode::FORBIDDEN);
    assert!(has_captcha_error(stolen).await);

    let mut forged = proof.clone();
    forged["token"] = json!("00000000000000000000000000000000");
    let rejected = submit(cookie, "quiz_forged", &forged).send().await.unwrap();
    assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
    assert!(has_captcha_error(rejected).await);

    let duplicate = submit(cookie, "quiz_existing", &proof)
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    assert!(!has_captcha_error(duplicate).await);
    assert_eq!(
        submit(cookie, "quiz_fixture", &proof)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        submit(cookie, "quiz_replayed", &proof)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let fresh = http.get(&endpoint).send().await.unwrap();
    let fresh_cookie = fresh.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let fresh = fresh.json::<Value>().await.unwrap();
    let fresh_proof = verify(&fresh_cookie, &fresh["LocalQuiz"], "fixture-answer")
        .header("origin", &base)
        .send()
        .await
        .unwrap();
    assert_eq!(fresh_proof.status(), StatusCode::OK);
    let fresh_proof = fresh_proof.json::<Value>().await.unwrap();
    let mut conn = db::connection().await.unwrap();
    diesel::sql_query(
        "UPDATE extension_admin_settings SET revision=revision+1 WHERE package_id=$1",
    )
    .bind::<Text, _>(PACKAGE_ID)
    .execute(&mut conn)
    .await
    .unwrap();
    drop(conn);
    let changed = submit(&fresh_cookie, "quiz_changed", &fresh_proof)
        .send()
        .await
        .unwrap();
    assert_eq!(changed.status(), StatusCode::CONFLICT);
    assert!(has_captcha_error(changed).await);
    server.abort();
}

async fn has_captcha_error(response: reqwest::Response) -> bool {
    use crate::contracts::auth::SIGNUP_CAPTCHA_ERROR;

    response.json::<Value>().await.unwrap()["data"]["ServerError"]["details"][SIGNUP_CAPTCHA_ERROR]
        .as_bool()
        .unwrap_or(false)
}

fn isolated_url() -> String {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    let target = url::Url::parse(&url).unwrap();
    assert!(
        target.path().ends_with("_test"),
        "disposable test DB required"
    );
    url
}
