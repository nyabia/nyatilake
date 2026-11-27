use crate::models::PollDraft;
use dioxus::prelude::*;
use lucide_dioxus::*;

pub(super) const POLL_DURATIONS: [(i64, &str); 4] = [
    (0, "마감 없음"),
    (3600, "1시간"),
    (86400, "하루"),
    (604800, "일주일"),
];

#[component]
pub(super) fn DraftPoll(poll: PollDraft) -> Element {
    let duration = POLL_DURATIONS
        .iter()
        .find(|(seconds, _)| *seconds > 0 && Some(*seconds) == poll.expires_in_seconds)
        .map(|(_, label)| *label);
    rsx! {
        section { class: "note-poll", aria_label: "투표 미리보기",
            div { class: "poll-heading",
                span { strong { "투표" } if poll.multiple { " · 복수 선택" } }
                span { class: "poll-status",
                    if let Some(label) = duration { "투표 기간 {label}" } else { "마감 없음" }
                }
            }
            ul { class: "draft-poll-choices",
                for (i, choice) in poll.choices.iter().enumerate() {
                    li { key: "{i}", if choice.trim().is_empty() { "선택지 {i + 1}" } else { "{choice}" } }
                }
            }
        }
    }
}

#[component]
pub(super) fn PollEditor(
    poll: Signal<Option<PollDraft>>,
    disabled: bool,
    error: Signal<Option<String>>,
    request_id: Signal<Option<String>>,
) -> Element {
    let mut poll = poll;
    let mut error = error;
    let mut request_id = request_id;
    let Some(current) = poll() else {
        return rsx! {};
    };
    rsx! {
        fieldset { class: "poll-editor", disabled,
            legend { "투표" }
            div { class: "poll-editor-fields",
                for (index, choice) in current.choices.iter().enumerate() {
                    label { class: "poll-editor-choice",
                        span { aria_hidden: "true", "{index + 1}" }
                        input { value: choice.as_str(), maxlength: 50, required: true,
                            aria_label: "선택지 {index + 1}", placeholder: "선택지 {index + 1}",
                            oninput: move |event| {
                                if let Some(draft) = poll.write().as_mut() {
                                    draft.choices[index] = event.value();
                                }
                                error.set(None);
                                request_id.set(None);
                            },
                        }
                    }
                }

                div { class: "poll-editor-actions",
                    if current.choices.len() < 10 {
                        button { class: "text-button", r#type: "button",
                            onclick: move |_| {
                                if let Some(draft) = poll.write().as_mut() {
                                    draft.choices.push(String::new());
                                }
                                request_id.set(None);
                            },
                            Plus {}
                            "선택지 추가"
                        }
                    }
                    if current.choices.len() > 2 {
                        button { class: "text-button", r#type: "button",
                            onclick: move |_| {
                                if let Some(draft) = poll.write().as_mut() {
                                    draft.choices.pop();
                                }
                                error.set(None);
                                request_id.set(None);
                            },
                            "마지막 선택지 삭제"
                        }
                    }
                }

                div { class: "poll-editor-options",
                    label { class: "composer-checkbox",
                        input { r#type: "checkbox", checked: current.multiple,
                            onchange: move |event| {
                                if let Some(draft) = poll.write().as_mut() {
                                    draft.multiple = event.checked();
                                }
                                request_id.set(None);
                            },
                        }
                        "복수 선택"
                    }

                    label { class: "poll-editor-duration",
                        select { aria_label: "투표 기간",
                            onchange: move |event| {
                                if let Some(draft) = poll.write().as_mut() {
                                    draft.expires_in_seconds = event.value().parse::<i64>().ok().filter(|seconds| *seconds > 0);
                                }
                                request_id.set(None);
                            },
                            for &(seconds, label) in &POLL_DURATIONS {
                                option {
                                    key: "{seconds}",
                                    value: "{seconds}",
                                    selected: current.expires_in_seconds.unwrap_or(0) == seconds,
                                    "{label}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
