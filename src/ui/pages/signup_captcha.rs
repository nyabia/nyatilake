use super::Message;
use crate::api::signup_captcha::{self, CaptchaProof, SignupCaptcha};
use dioxus::prelude::*;

pub(super) type CaptchaPass = Signal<Option<Option<CaptchaProof>>>;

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
        })) => rsx! {
            QuizChallenge { key: "{challenge_id}", pass, revision, challenge_id, questions }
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
    questions: Vec<signup_captcha::QuizQuestion>,
) -> Element {
    let mut answers = use_signal(|| vec![None::<u16>; questions.len()]);
    let challenge_id_for_effect = challenge_id.clone();
    use_effect(move || {
        let current = answers();
        if current.iter().all(Option::is_some) {
            pass.set(Some(Some(CaptchaProof::quiz(
                revision.clone(),
                challenge_id_for_effect.clone(),
                current.into_iter().map(Option::unwrap).collect(),
            ))));
        } else {
            pass.set(None);
        }
    });
    rsx! {
        div { class: "login-captcha signup-quiz",
            p { class: "section-description", role: "status", {Message::SignupQuizPrompt.text()} }
            for (question_index, question) in questions.iter().enumerate() {
                fieldset { class: "signup-quiz-question",
                    legend { "{question_index + 1}. {question.prompt}" }
                    for (choice_index, choice) in question.choices.iter().enumerate() {
                        label { class: "signup-quiz-choice",
                            input {
                                r#type: "radio",
                                name: "quiz-{challenge_id}-{question_index}",
                                value: "{choice_index}",
                                checked: answers().get(question_index).and_then(|answer| *answer) == Some(choice_index as u16),
                                onchange: move |_| answers.write()[question_index] = Some(choice_index as u16),
                            }
                            "{choice}"
                        }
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
                        && token.len() <= signup_captcha::MAX_TOKEN_BYTES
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
