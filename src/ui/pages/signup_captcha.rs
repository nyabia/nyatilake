use super::{
    auth::{AccountCredentials, SignupRulesLink},
    ErrorNotice, Message,
};
use crate::{
    api::signup_captcha,
    contracts::auth::{CaptchaProof, QuizQuestion, SignupCaptcha, SIGNUP_CAPTCHA_ERROR},
    models::account::Account,
};
use dioxus::prelude::*;

pub(super) type CaptchaPass = Signal<Option<CaptchaProof>>;

#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
fn restored_quiz_pass(json: &str, config: &SignupCaptcha, now_ms: u64) -> Option<CaptchaProof> {
    let SignupCaptcha::LocalQuiz {
        revision,
        challenge_id,
        consumed: true,
        ..
    } = config
    else {
        return None;
    };
    let (saved_at, proof): (u64, CaptchaProof) = serde_json::from_str(json).ok()?;
    (now_ms.checked_sub(saved_at)? < 15 * 60 * 1000
        && proof.revision == *revision
        && proof.challenge_id.as_ref() == Some(challenge_id)
        && proof
            .token
            .as_deref()
            .is_some_and(|token| !token.is_empty()))
    .then_some(proof)
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod tab_quiz {
    use super::{restored_quiz_pass, CaptchaProof, SignupCaptcha};
    const KEY: &str = "nyatilake.signup.quiz-pass";

    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.session_storage().ok().flatten()
    }

    fn now_ms() -> u64 {
        web_sys::js_sys::Date::now() as u64
    }

    pub(super) fn save(proof: &CaptchaProof) {
        let Some(storage) = storage() else { return };
        if let Ok(json) = serde_json::to_string(&(now_ms(), proof)) {
            let _ = storage.set_item(KEY, &json);
        }
    }

    pub(super) fn restore(config: &SignupCaptcha) -> Option<CaptchaProof> {
        let storage = storage()?;
        let json = storage.get_item(KEY).ok()??;
        let proof = restored_quiz_pass(&json, config, now_ms());
        if proof.is_none() {
            let _ = storage.remove_item(KEY);
        }
        proof
    }

    pub(super) fn clear() {
        if let Some(storage) = storage() {
            let _ = storage.remove_item(KEY);
        }
    }
}

pub(super) fn forget_quiz_pass() {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    tab_quiz::clear();
}

#[component]
pub(super) fn SignupChallenge(
    token: Option<String>,
    has_rules: bool,
    on_account: EventHandler<Account>,
) -> Element {
    let mut attempt = use_signal(|| 0_u64);
    let error = use_signal(|| None::<String>);
    rsx! {
        for (generation, invitation) in [(attempt(), token)] {
            SignupPolicy {
                key: "{generation}", token: invitation, has_rules, error, on_account,
                on_reload: move |_| attempt += 1,
            }
        }
    }
}

#[component]
fn SignupPolicy(
    token: Option<String>,
    has_rules: bool,
    mut error: Signal<Option<String>>,
    on_account: EventHandler<Account>,
    on_reload: EventHandler<()>,
) -> Element {
    let settings = use_server_future(signup_captcha::signup_captcha)?;
    let mut replacement = use_signal(|| None::<SignupCaptcha>);
    let mut pass: CaptchaPass = use_signal(|| None);
    let mut frame_attempt = use_signal(|| 0_u64);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_effect(move || {
        let fetched = settings.read();
        let redraw = replacement.read();
        if let Some(config) = redraw.as_ref().or_else(|| fetched.as_ref()?.as_ref().ok()) {
            if let Some(proof) = tab_quiz::restore(config) {
                pass.set(Some(proof));
            }
        }
    });
    let fetched = settings.read();
    let redraw = replacement.read();
    let config = redraw.as_ref().or_else(|| fetched.as_ref()?.as_ref().ok());
    let (quiz_verified, external, widget) = match config {
        Some(SignupCaptcha::Off) => (false, false, rsx! {}),
        Some(SignupCaptcha::Required {
            provider,
            origin,
            revision,
        }) => (
            false,
            true,
            rsx! {
                for generation in [frame_attempt()] {
                    ChallengeFrame {
                        key: "{generation}", pass, origin: origin.clone(), revision: revision.clone(),
                        provider: provider.name(),
                    }
                }
            },
        ),
        Some(SignupCaptcha::LocalQuiz {
            revision,
            challenge_id,
            questions,
            remaining_refreshes,
            consumed,
        }) => {
            if pass.read().is_none() {
                return rsx! {
                    section { class: "login-card",
                        h1 { {Message::Signup.text()} }
                        for id in [challenge_id] {
                            QuizChallenge {
                                key: "{id}", pass, error, revision: revision.clone(),
                                challenge_id: id.clone(), questions: questions.clone(),
                                remaining_refreshes: *remaining_refreshes, consumed: *consumed,
                                on_redraw: move |next| replacement.set(Some(next)), on_reload,
                            }
                        }
                        if has_rules { SignupRulesLink {} }
                    }
                };
            }
            (true, false, rsx! {})
        }
        _ => {
            return rsx! {
                section { class: "login-card",
                    h1 { {Message::Signup.text()} }
                    if fetched.is_none() {
                        p { class: "section-description", role: "status", {Message::SignupCaptchaLoading.text()} }
                    } else {
                        ErrorNotice { message: error().unwrap_or_else(|| Message::SignupCaptchaUnavailable.text()) }
                        button { r#type: "button", class: "button button-secondary", onclick: move |_| {
                            error.set(None);
                            on_reload.call(());
                        }, {Message::SignupCaptchaRetry.text()} }
                    }
                    if has_rules { SignupRulesLink {} }
                }
            };
        }
    };
    rsx! {
        AccountCredentials {
            action: Message::Signup, token, has_rules, error, on_account, quiz_verified,
            captcha_pass: (quiz_verified || external).then_some(pass),
            on_failure: move |err: ServerFnError| {
                if matches!(&err, ServerFnError::ServerError { details: Some(details), .. }
                    if details.get(SIGNUP_CAPTCHA_ERROR).and_then(serde_json::Value::as_bool) == Some(true))
                {
                    if matches!(&err, ServerFnError::ServerError { code: 403 | 409, .. }) {
                        forget_quiz_pass();
                    }
                    pass.set(None);
                    on_reload.call(());
                } else if external {
                    pass.set(None);
                    frame_attempt += 1;
                }
            },
            {widget}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuizRequest {
    Verify,
    Redraw,
}

#[component]
fn QuizChallenge(
    mut pass: CaptchaPass,
    mut error: Signal<Option<String>>,
    revision: String,
    challenge_id: String,
    questions: Vec<QuizQuestion>,
    remaining_refreshes: u16,
    consumed: bool,
    on_redraw: EventHandler<SignupCaptcha>,
    on_reload: EventHandler<()>,
) -> Element {
    let mut pending = use_signal(|| None::<QuizRequest>);
    let request = pending();
    let inactive = consumed || request.is_some();
    let count = questions.len();
    let verify_id = challenge_id.clone();
    let verify = move |event: FormEvent| {
        event.prevent_default();
        if consumed || count == 0 || pending.peek().is_some() {
            return;
        }
        let mut answers = vec![String::new(); count];
        for (name, value) in event.values() {
            if let Some(slot) = name
                .strip_prefix("quiz-answer-")
                .and_then(|name| name.parse::<usize>().ok())
                .and_then(|index| answers.get_mut(index))
            {
                if let dioxus::html::FormValue::Text(answer) = value {
                    *slot = answer;
                }
            }
        }
        if answers.iter().any(|answer| answer.trim().is_empty()) {
            error.set(Some(Message::SignupQuizIncomplete.text()));
            return;
        }
        pending.set(Some(QuizRequest::Verify));
        error.set(None);
        let revision = revision.clone();
        let id = verify_id.clone();
        spawn(async move {
            match signup_captcha::verify_signup_quiz(revision, id, answers).await {
                Ok(proof) => {
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    tab_quiz::save(&proof);
                    pass.set(Some(proof));
                }
                Err(err) => quiz_failed(
                    err,
                    Message::SignupQuizVerifyFailed,
                    pending,
                    error,
                    on_reload,
                ),
            }
        });
    };
    let redraw = move |_| {
        if remaining_refreshes == 0 || pending.peek().is_some() {
            return;
        }
        pending.set(Some(QuizRequest::Redraw));
        error.set(None);
        let id = challenge_id.clone();
        spawn(async move {
            match signup_captcha::redraw_signup_quiz(id).await {
                Ok(next @ SignupCaptcha::LocalQuiz { .. }) => on_redraw.call(next),
                Ok(_) => on_reload.call(()),
                Err(err) => quiz_failed(
                    err,
                    Message::SignupQuizRedrawFailed,
                    pending,
                    error,
                    on_reload,
                ),
            }
        });
    };
    let status = match request {
        Some(QuizRequest::Redraw) => Message::SignupQuizRedrawing,
        Some(QuizRequest::Verify) => Message::SignupQuizVerifying,
        None if consumed && remaining_refreshes == 0 => Message::SignupQuizExhausted,
        None if consumed => Message::SignupQuizConsumed,
        None => Message::SignupQuizPrompt,
    };
    rsx! {
        form { class: "signup-quiz", method: "post", onsubmit: verify, aria_busy: request.is_some(),
            h2 { class: "signup-step", {Message::SignupQuizStep.text()} }
            div { class: "signup-quiz-meta",
                p { class: "section-description", role: "status", {status.text()} }
                p { class: "signup-quiz-remaining", {crate::ui::i18n::signup_quiz_remaining(remaining_refreshes)} }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            for (index, question) in questions.iter().enumerate() {
                fieldset { class: "signup-quiz-question", disabled: inactive,
                    legend { "{index + 1}. {question.prompt}" }
                    if question.choices.is_empty() {
                        div { class: "login-field",
                            label { r#for: "quiz-answer-{index}", {Message::SignupQuizAnswerLabel.text()} }
                            input {
                                id: "quiz-answer-{index}", name: "quiz-answer-{index}", r#type: "text",
                                required: true, maxlength: 200, autocomplete: "off", spellcheck: false,
                                placeholder: Message::SignupQuizAnswerPlaceholder.text(),
                                onmounted: move |event| focus_first(event, index == 0 && !consumed),
                            }
                        }
                    } else {
                        p { class: "section-description", {Message::SignupQuizChoicesHint.text()} }
                        div { class: "signup-quiz-choices",
                            for (choice_index, choice) in question.choices.iter().enumerate() {
                                label { class: "signup-quiz-choice",
                                    input {
                                        r#type: "radio", name: "quiz-answer-{index}",
                                        value: "{choice_index}", required: true,
                                        onmounted: move |event| focus_first(event, index == 0 && choice_index == 0 && !consumed),
                                    }
                                    span { "{choice}" }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "signup-quiz-actions",
                if !consumed {
                    button { r#type: "submit", class: "button button-primary", disabled: inactive || count == 0,
                        {Message::SignupQuizContinue.text()} lucide_dioxus::ArrowRight {}
                    }
                }
                if remaining_refreshes > 0 {
                    button { r#type: "button", class: "button button-secondary", disabled: request.is_some(),
                        onclick: redraw, onmounted: move |event| focus_first(event, consumed),
                        lucide_dioxus::RefreshCw {} {Message::SignupQuizRedraw.text()}
                    }
                } else if consumed {
                    button { r#type: "button", class: "button button-secondary", onclick: move |_| {
                        error.set(None);
                        on_reload.call(());
                    }, onmounted: move |event| focus_first(event, true), {Message::SignupCaptchaRetry.text()} }
                }
            }
        }
    }
}

fn focus_first(event: MountedEvent, first: bool) {
    if first {
        spawn(async move {
            let _ = event.set_focus(true).await;
        });
    }
}

fn quiz_failed(
    err: ServerFnError,
    fallback: Message,
    mut pending: Signal<Option<QuizRequest>>,
    mut error: Signal<Option<String>>,
    on_reload: EventHandler<()>,
) {
    let throttled = matches!(&err, ServerFnError::ServerError { code: 429, .. });
    error.set(Some(match err {
        ServerFnError::ServerError { message, .. } => message,
        _ => fallback.text(),
    }));
    if throttled {
        pending.set(None);
    } else {
        // A lost response may already have consumed or replaced this challenge.
        on_reload.call(());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameState {
    Closed,
    Loading,
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    Ready,
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    Solved,
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    Expired,
    Error,
}

#[component]
fn ChallengeFrame(
    pass: CaptchaPass,
    origin: String,
    revision: String,
    provider: &'static str,
) -> Element {
    let mut frame = use_signal(|| FrameState::Closed);
    let mut channel = use_signal(String::new);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_frame_messages(pass, frame, channel, origin.clone(), revision.clone());
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = pass;

    let channel_id = channel();
    let status = frame();
    let show_frame = match status {
        FrameState::Loading => true,
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        FrameState::Ready => true,
        _ => false,
    };
    let message = match status {
        FrameState::Closed => Message::SignupCaptchaPrivacy,
        FrameState::Loading => Message::SignupCaptchaLoading,
        FrameState::Error => Message::SignupCaptchaUnavailable,
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        FrameState::Ready => Message::SignupCaptchaPrompt,
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        FrameState::Solved => Message::SignupCaptchaSolved,
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        FrameState::Expired => Message::SignupCaptchaExpired,
    };
    let retry = match status {
        FrameState::Closed | FrameState::Error => true,
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        FrameState::Expired => true,
        _ => false,
    };
    rsx! {
        div { class: "login-captcha",
            strong { "{provider}" }
            p { class: "section-description", role: "status", {message.text()} }
            if retry {
                button { r#type: "button", class: "button button-secondary", onclick: move |_| {
                    let next = uuid::Uuid::new_v4().to_string();
                    channel.set(next.clone());
                    frame.set(FrameState::Loading);
                    #[cfg(all(feature = "web", target_arch = "wasm32"))]
                    spawn(async move {
                        gloo_timers::future::TimeoutFuture::new(12_000).await;
                        if channel.peek().as_str() == next && *frame.peek() == FrameState::Loading {
                            frame.set(FrameState::Error);
                            channel.set(String::new());
                        }
                    });
                }, {if status == FrameState::Closed { Message::SignupCaptchaLoad } else { Message::SignupCaptchaRetry }.text()} }
            }
            if !channel_id.is_empty() {
                iframe {
                    key: "{channel_id}", id: "signup-captcha-{channel_id}", class: "signup-captcha-frame",
                    src: "{origin}/extensions/signup-captcha/{revision}/{channel_id}", title: "{provider}",
                    hidden: !show_frame, "sandbox": "allow-scripts allow-same-origin", referrerpolicy: "no-referrer",
                }
            }
        }
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn use_frame_messages(
    mut pass: CaptchaPass,
    mut state: Signal<FrameState>,
    mut channel: Signal<String>,
    origin: String,
    revision: String,
) {
    use std::{cell::RefCell, rc::Rc};
    use web_sys::{
        wasm_bindgen::{closure::Closure, JsCast, JsValue},
        HtmlIFrameElement, MessageEvent,
    };

    let listener = use_hook(|| Rc::new(RefCell::new(None::<Closure<dyn FnMut(MessageEvent)>>)));
    let cleanup = listener.clone();
    use_drop(move || {
        if let (Some(window), Some(handler)) = (web_sys::window(), cleanup.borrow_mut().take()) {
            let _ = window
                .remove_event_listener_with_callback("message", handler.as_ref().unchecked_ref());
        }
    });
    use_effect(move || {
        if listener.borrow().is_some() {
            return;
        }
        let Some(window) = web_sys::window() else {
            return;
        };
        let Some(document) = window.document() else {
            return;
        };
        let origin = origin.clone();
        let revision = revision.clone();
        let handler = Closure::wrap(Box::new(move |event: MessageEvent| {
            let id = channel.peek();
            if id.is_empty() || event.origin() != origin {
                return;
            }
            let Some(source) = event.source() else {
                return;
            };
            let Some(iframe) = document
                .get_element_by_id(&format!("signup-captcha-{id}"))
                .and_then(|element| element.dyn_into::<HtmlIFrameElement>().ok())
            else {
                return;
            };
            let Some(window) = iframe.content_window() else {
                return;
            };
            let posted_by: &JsValue = source.as_ref();
            let frame_window: &JsValue = window.as_ref();
            if posted_by != frame_window {
                return;
            }
            let Some(message) = event.data().as_string() else {
                return;
            };
            let mut fields = message.splitn(3, '\n');
            if fields.next() != Some(id.as_str()) {
                return;
            }
            drop(id);
            match (fields.next(), fields.next()) {
                (Some("ready"), Some("")) if *state.peek() == FrameState::Loading => {
                    state.set(FrameState::Ready)
                }
                (Some("solved"), Some(token))
                    if !token.is_empty()
                        && token.len() <= crate::contracts::auth::MAX_TOKEN_BYTES
                        && token.bytes().all(|byte| byte.is_ascii_graphic()) =>
                {
                    pass.set(Some(CaptchaProof::external(
                        revision.clone(),
                        token.to_owned(),
                    )));
                    state.set(FrameState::Solved);
                }
                (Some("expired"), Some("")) => {
                    pass.set(None);
                    state.set(FrameState::Expired);
                    channel.set(String::new());
                }
                (Some("error"), Some("")) => {
                    pass.set(None);
                    state.set(FrameState::Error);
                    channel.set(String::new());
                }
                _ => {}
            }
        }) as Box<dyn FnMut(MessageEvent)>);
        if window
            .add_event_listener_with_callback("message", handler.as_ref().unchecked_ref())
            .is_ok()
        {
            *listener.borrow_mut() = Some(handler);
        }
    });
}

#[cfg(test)]
#[test]
fn reload_restores_only_a_recent_proof_for_the_same_consumed_round() {
    let round = |revision: &str, id: &str, consumed| SignupCaptcha::LocalQuiz {
        revision: revision.into(),
        challenge_id: id.into(),
        questions: vec![],
        remaining_refreshes: 0,
        consumed,
    };
    let proof = CaptchaProof {
        revision: "policy-a".into(),
        challenge_id: Some("round-a".into()),
        token: Some("server-continuation".into()),
    };
    let saved = serde_json::to_string(&(100, &proof)).unwrap();
    let solved = round("policy-a", "round-a", true);
    assert_eq!(restored_quiz_pass(&saved, &solved, 101), Some(proof));
    assert!(restored_quiz_pass("", &solved, 101).is_none());
    assert!(restored_quiz_pass(&saved, &solved, 900_100).is_none());
    assert!(restored_quiz_pass(&saved, &round("policy-a", "round-a", false), 101).is_none());
    assert!(restored_quiz_pass(&saved, &round("policy-b", "round-a", true), 101).is_none());
    assert!(restored_quiz_pass(&saved, &round("policy-a", "round-b", true), 101).is_none());
}
