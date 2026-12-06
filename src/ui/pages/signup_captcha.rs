use super::Message;
use crate::{
    api::signup_captcha,
    contracts::auth::{CaptchaProof, SignupCaptcha},
};
use dioxus::prelude::*;

pub(super) type CaptchaPass = Signal<Option<Option<CaptchaProof>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct QuizChallengeState {
    revision: String,
    challenge_id: String,
    questions: Vec<crate::contracts::auth::QuizQuestion>,
    remaining_refreshes: u16,
    consumed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuizPhase {
    Active,
    Consumed,
    Invalidated,
    Redrawing,
    Failed,
}

#[component]
pub(super) fn SignupChallenge(mut pass: CaptchaPass) -> Element {
    let mut settings = use_server_future(signup_captcha::signup_captcha)?;
    use_effect(move || {
        let allowed = matches!(&*settings.read(), Some(Ok(SignupCaptcha::Off)));
        pass.set(allowed.then_some(None));
    });

    match settings() {
        Some(Ok(SignupCaptcha::Off)) => rsx! {},
        Some(Ok(SignupCaptcha::Required {
            provider,
            origin,
            revision,
        })) => rsx! {
            ChallengeFrame { key: "{revision}", pass, origin, revision, provider: provider.name() }
        },
        Some(Ok(SignupCaptcha::LocalQuiz {
            revision,
            challenge_id,
            questions,
            remaining_refreshes,
            consumed,
        })) => rsx! {
            QuizChallenge {
                key: "{challenge_id}", pass, revision, challenge_id, questions,
                on_stale: move |_| settings.restart(),
                remaining_refreshes, consumed,
            }
        },
        Some(_) => rsx! {
            div { class: "login-captcha",
                p { class: "section-description", role: "alert", {Message::SignupCaptchaUnavailable.text()} }
                button { r#type: "button", class: "button button-secondary", onclick: move |_| settings.restart(),
                    {Message::SignupCaptchaRetry.text()}
                }
            }
        },
        None => {
            rsx! { p { class: "section-description", role: "status", {Message::SignupCaptchaLoading.text()} } }
        }
    }
}

#[component]
fn QuizChallenge(
    mut pass: CaptchaPass,
    revision: String,
    challenge_id: String,
    questions: Vec<crate::contracts::auth::QuizQuestion>,
    remaining_refreshes: u16,
    consumed: bool,
    on_stale: EventHandler<()>,
) -> Element {
    let initial_state = QuizChallengeState {
        revision,
        challenge_id,
        questions,
        remaining_refreshes,
        consumed,
    };
    let mut challenge = use_signal(|| initial_state);
    let mut answers = use_signal(|| vec![String::new(); challenge.peek().questions.len()]);
    let mut phase = use_signal(|| {
        if consumed {
            QuizPhase::Consumed
        } else {
            QuizPhase::Active
        }
    });
    let mut error = use_signal(|| None::<String>);
    let redraw = move |_| {
        if *phase.peek() == QuizPhase::Redrawing || challenge.peek().remaining_refreshes == 0 {
            return;
        }
        pass.set(None);
        error.set(None);
        let current = challenge.peek().clone();
        phase.set(QuizPhase::Redrawing);
        let challenge_id = current.challenge_id;
        spawn(async move {
            match signup_captcha::redraw_signup_quiz(challenge_id).await {
                Ok(SignupCaptcha::LocalQuiz {
                    revision,
                    challenge_id,
                    questions,
                    remaining_refreshes,
                    consumed,
                }) => {
                    let count = questions.len();
                    challenge.set(QuizChallengeState {
                        revision,
                        challenge_id,
                        questions,
                        remaining_refreshes,
                        consumed,
                    });
                    answers.set(vec![String::new(); count]);
                    phase.set(if consumed {
                        QuizPhase::Consumed
                    } else {
                        QuizPhase::Active
                    });
                }
                Ok(_) => {
                    error.set(Some(Message::SignupQuizRedrawFailed.text()));
                    phase.set(QuizPhase::Invalidated);
                    on_stale.call(());
                }
                Err(ServerFnError::ServerError {
                    code: 403 | 409, ..
                }) => {
                    on_stale.call(());
                }
                Err(_) => {
                    error.set(Some(Message::SignupQuizRedrawFailed.text()));
                    phase.set(QuizPhase::Failed);
                }
            }
        });
    };

    use_effect(move || {
        let current = challenge();
        let values = answers();
        if phase() == QuizPhase::Active
            && values.len() == current.questions.len()
            && values.iter().all(|answer| !answer.trim().is_empty())
        {
            pass.set(Some(Some(CaptchaProof::quiz(
                current.revision,
                current.challenge_id,
                values,
            ))));
        } else {
            pass.set(None);
        }
    });

    let current = challenge();
    let current_phase = phase();
    let can_redraw = current.remaining_refreshes > 0 && current_phase != QuizPhase::Redrawing;
    let status_message = match current_phase {
        QuizPhase::Active => Message::SignupQuizPrompt.text(),
        QuizPhase::Consumed => Message::SignupQuizConsumed.text(),
        QuizPhase::Invalidated => Message::SignupQuizInvalidated.text(),
        QuizPhase::Redrawing => Message::SignupQuizRedrawing.text(),
        QuizPhase::Failed => error().unwrap_or_else(|| Message::SignupQuizRedrawFailed.text()),
    };
    rsx! {
        div { class: "login-captcha signup-quiz space-y-4 rounded-2xl border border-slate-200 bg-white p-4 shadow-sm sm:p-5 dark:border-slate-800 dark:bg-slate-900",
            div { class: "flex flex-wrap items-center justify-between gap-3",
                p { class: "text-sm leading-6 text-slate-700 dark:text-slate-200", role: "status", aria_live: "polite", "{status_message}" }
                p { class: "text-sm font-medium text-slate-600 dark:text-slate-300", aria_label: if current.remaining_refreshes == 0 { Message::SignupQuizRemainingNone.text() } else { crate::ui::i18n::signup_quiz_remaining(current.remaining_refreshes) },
                    if current.remaining_refreshes == 0 {
                        {Message::SignupQuizRemainingNone.text()}
                    } else {
                        {crate::ui::i18n::signup_quiz_remaining(current.remaining_refreshes)}
                    }
                }
            }
            if let Some(message) = error() {
                p { class: "rounded-lg bg-rose-50 px-3 py-2 text-sm text-rose-800 dark:bg-rose-950 dark:text-rose-200", role: "alert", "{message}" }
            }
            for (question_index, question) in current.questions.iter().enumerate() {
                fieldset { key: "{current.challenge_id}-{question_index}", class: "space-y-3 rounded-xl border border-slate-200 p-4 dark:border-slate-700", disabled: current_phase != QuizPhase::Active,
                    legend { class: "max-w-full px-1 text-base font-semibold leading-6", "{question_index + 1}. {question.prompt}" }
                    if question.choices.is_empty() {
                        label { class: "block text-sm font-medium", r#for: "quiz-answer-{current.challenge_id}-{question_index}",
                            {Message::SignupQuizAnswerLabel.text()}
                            input {
                                id: "quiz-answer-{current.challenge_id}-{question_index}",
                                class: "mt-2 min-h-11 w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-base shadow-sm outline-none focus:border-teal-600 focus:ring-2 focus:ring-teal-200 dark:border-slate-700 dark:bg-slate-950",
                                r#type: "text", required: true, maxlength: 200, autocomplete: "off", spellcheck: false,
                                placeholder: Message::SignupQuizAnswerPlaceholder.text(),
                                value: "{answers.read().get(question_index).cloned().unwrap_or_default()}",
                                oninput: move |event| answers.write()[question_index] = event.value(),
                            }
                        }
                        p { class: "text-xs text-slate-500 dark:text-slate-400", {Message::SignupQuizTextHint.text()} }
                    } else {
                        p { class: "text-sm text-slate-600 dark:text-slate-300", {Message::SignupQuizChoicesHint.text()} }
                        div { class: "grid gap-2", role: "radiogroup", aria_label: "문제 {question_index + 1} 선택지",
                            for (choice_index, choice) in question.choices.iter().enumerate() {
                                label { class: "flex min-h-11 cursor-pointer items-center gap-3 rounded-lg border border-slate-200 px-3 py-2 text-sm hover:bg-slate-50 has-[:checked]:border-teal-600 has-[:checked]:bg-teal-50 dark:border-slate-700 dark:hover:bg-slate-800 dark:has-[:checked]:border-teal-400 dark:has-[:checked]:bg-teal-950",
                                    input {
                                        r#type: "radio", name: "quiz-{current.challenge_id}-{question_index}",
                                        value: "{choice_index}", required: true,
                                        checked: answers.read().get(question_index).is_some_and(|answer| answer == &choice_index.to_string()),
                                        onchange: move |_| answers.write()[question_index] = choice_index.to_string(),
                                    }
                                    span { "{choice}" }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between",
                if can_redraw {
                    button { r#type: "button", class: "inline-flex min-h-11 items-center justify-center rounded-lg border border-slate-300 px-4 py-2 text-sm font-medium hover:bg-slate-50 dark:border-slate-700 dark:hover:bg-slate-800",
                        onclick: redraw,
                        span { class: "mr-2", aria_hidden: "true", lucide_dioxus::RefreshCw {} }
                        {Message::SignupQuizRedraw.text()}
                    }
                }

            }
        }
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
                    pass.set(Some(Some(CaptchaProof::external(
                        revision.clone(),
                        token.to_owned(),
                    ))));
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
