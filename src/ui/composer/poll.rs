use crate::{
    models::compose::PollDraft,
    ui::{i18n::Message, time},
};
use chrono::{NaiveDateTime, TimeDelta, TimeZone, Timelike, Utc};
use dioxus::prelude::*;
use lucide_dioxus::*;

const DAY: i64 = 24 * 60 * 60;
pub(super) const DEFAULT_POLL_SECONDS: i64 = 7 * DAY;
const POLL_DURATIONS: [(i64, Message); 4] = [
    (60 * 60, Message::PollHour),
    (DAY, Message::PollDay),
    (DEFAULT_POLL_SECONDS, Message::PollWeek),
    (0, Message::PollNoDeadline),
];
const LOCAL_MINUTE: &str = "%Y-%m-%dT%H:%M";

fn absolute_deadline(value: &str, zone: &str) -> Option<String> {
    let local = NaiveDateTime::parse_from_str(value, LOCAL_MINUTE).ok()?;
    let zone = zone.parse::<chrono_tz::Tz>().ok()?;
    Some(
        zone.from_local_datetime(&local)
            .single()?
            .to_utc()
            .to_rfc3339(),
    )
}

fn duration_label(seconds: i64) -> String {
    POLL_DURATIONS
        .iter()
        .find(|(duration, _)| *duration == seconds)
        .map(|(_, label)| label.text())
        .unwrap_or_else(|| {
            format!(
                "{}일 {:02}:{:02}:{:02}",
                seconds / DAY,
                seconds / 3600 % 24,
                seconds / 60 % 60,
                seconds % 60
            )
        })
}

#[cfg(test)]
#[test]
fn poll_deadlines_preserve_the_chosen_instant_and_reject_invalid_local_times() {
    let now = "2026-12-01T00:00:00Z".parse().unwrap();
    let mut poll = PollDraft {
        expires_in_seconds: Some(DEFAULT_POLL_SECONDS),
        ..Default::default()
    };
    assert_eq!(poll.deadline(now).unwrap(), Some(now + TimeDelta::days(7)));
    poll.expires_at = absolute_deadline("2026-12-03T18:15", "Asia/Seoul");
    assert!(poll.deadline(now).is_err());
    poll.expires_in_seconds = None;
    let expected = "2026-12-03T09:15:00Z".parse().unwrap();
    assert_eq!(poll.deadline(now).unwrap(), Some(expected));
    assert!(poll.deadline(expected).is_err());
    assert!(absolute_deadline("2026-03-08T02:15", "America/New_York").is_none());
    assert!(absolute_deadline("2026-11-01T01:30", "America/New_York").is_none());
    poll.expires_at = None;
    assert_eq!(poll.deadline(now).unwrap(), None);
}

#[component]
pub(super) fn DraftPoll(poll: PollDraft) -> Element {
    let zone = time::use_display_timezone();
    let deadline = match &poll.expires_at {
        Some(end) => time::format_in_timezone(end, &zone)
            .unwrap_or_else(|| Message::PollInvalidDeadline.text()),
        None => duration_label(poll.expires_in_seconds.unwrap_or(0)),
    };
    rsx! {
        section { class: "note-poll", aria_label: "투표 미리보기",
            div { class: "poll-heading",
                span { strong { "투표" } if poll.multiple { " · 복수 선택" } }
                span { class: "poll-status", "{deadline}" }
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
    invalidate: Callback<()>,
) -> Element {
    let mut poll = poll;
    let mut error = error;
    let zone = time::use_display_timezone();
    let Some(current) = poll() else {
        return rsx! {};
    };
    let seconds = current.expires_in_seconds.unwrap_or(0);
    let custom = current.expires_at.is_some();
    let local_end = current
        .expires_at
        .as_deref()
        .and_then(|end| time::local_instant(end, &zone))
        .map(|end| end.format(LOCAL_MINUTE).to_string())
        .unwrap_or_default();
    let mut set_end = move |duration, end| {
        if let Some(draft) = poll.write().as_mut() {
            draft.expires_in_seconds = duration;
            draft.expires_at = end;
        }
        error.set(None);
        invalidate.call(());
    };
    rsx! {
        fieldset { class: "poll-editor", disabled,
            legend { "투표" }
            div { class: "poll-editor-fields",
                for (index, choice) in current.choices.iter().enumerate() {
                    label { class: "poll-editor-choice",
                        span { aria_hidden: "true", "{index + 1}" }
                        input { value: choice.as_str(), maxlength: PollDraft::MAX_CHOICE_CHARS as i64, required: true,
                            oninput: move |event| {
                                if let Some(draft) = poll.write().as_mut() {
                                    draft.choices[index] = event.value();
                                }
                                error.set(None);
                                invalidate.call(());
                            },
                        }
                    }
                }

                div { class: "poll-editor-actions",
                    if current.choices.len() < PollDraft::MAX_CHOICES {
                        button { class: "text-button", r#type: "button",
                            onclick: move |_| {
                                if let Some(draft) = poll.write().as_mut() {
                                    draft.choices.push(String::new());
                                }
                                invalidate.call(());
                            },
                            Plus {}
                            "선택지 추가"
                        }
                    }
                    if current.choices.len() > PollDraft::MIN_CHOICES {
                        button { class: "text-button", r#type: "button",
                            onclick: move |_| {
                                if let Some(draft) = poll.write().as_mut() {
                                    draft.choices.pop();
                                }
                                error.set(None);
                                invalidate.call(());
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
                                invalidate.call(());
                            },
                        }
                        "복수 선택"
                    }

                    label { class: "poll-editor-duration",
                        {Message::PollDeadline.text()}
                        select {
                            onchange: move |event| {
                                let value = event.value();
                                if value == "custom" {
                                    let end = Utc::now() + TimeDelta::seconds(DEFAULT_POLL_SECONDS);
                                    set_end(None, Some(end.with_second(0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)));
                                } else if let Ok(value) = value.parse::<i64>() {
                                    set_end((value > 0).then_some(value), None);
                                }
                            },
                            for &(duration, label) in &POLL_DURATIONS {
                                option { key: "{duration}", value: "{duration}",
                                    selected: !custom && seconds == duration, {label.text()}
                                }
                            }
                            if !custom && !POLL_DURATIONS.iter().any(|(duration, _)| seconds == *duration) {
                                option { value: "{seconds}", selected: true, {duration_label(seconds)} }
                            }
                            option { value: "custom", selected: custom, {Message::PollCustom.text()} }
                        }
                    }
                }
                if custom {
                    label { class: "poll-editor-duration",
                        {Message::PollDeadline.text()} " ({zone})"
                        input { r#type: "datetime-local", required: true, value: local_end,
                            oninput: move |event| {
                                let end = absolute_deadline(&event.value(), &zone);
                                set_end(None, Some(end.unwrap_or_default()));
                            }
                        }
                    }
                }
            }
        }
    }
}
