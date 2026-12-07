use super::{AppState, Message, PendingSource, Phase, PublicationOrigin};
use crate::{
    models::account::Account,
    ui::{
        composer::{FilePreview, PendingFile},
        shared::{visibility_label, Avatar, ContentWarning, DisplayName, VisibilityIcon},
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{File, ListChecks};
use std::rc::Rc;
use uuid::Uuid;

#[component]
pub(in crate::ui) fn TransferStatus(
    origin: PublicationOrigin,
    #[props(default)] public_only: bool,
) -> Element {
    let state = use_context::<AppState>();
    let account = state.account.read();
    let Some(account) = account.as_ref() else {
        return rsx! {};
    };
    let jobs = state.publications.read();
    let uncertain = super::owner_uncertain(&jobs);
    let mut visible = jobs
        .iter()
        .rev()
        .filter(|job| {
            job.origin == origin
                && job.snapshot.expected_account_id == account.id
                && (!public_only
                    || job.snapshot.input.visibility == crate::models::note::Visibility::Public)
        })
        .peekable();
    if visible.peek().is_none() {
        return rsx! {};
    }
    rsx! {
        div { class: "timeline-transfer-status", aria_label: Message::PublishStatus.text(),
            for job in visible {
                if job.phase.failed() {
                    div { key: "{job.key}", class: "publish-failure", "data-publication-id": "{job.key}",
                        p { role: "status", {job.phase.text()} }
                        {recovery_actions(state, job, uncertain, None)}
                    }
                } else {
                    PendingNote { key: "{job.key}", id: job.key, account: account.clone() }
                }
            }
        }
    }
}

type QueueOpener = (&'static str, Signal<Option<Rc<MountedData>>>);

fn recovery_actions(
    state: AppState,
    job: &super::Publication,
    uncertain: bool,
    queue: Option<QueueOpener>,
) -> Element {
    let id = job.key;
    let restorable = !uncertain && state.can_restore(job);
    rsx! {
        if job.phase.retryable() {
            button { class: "text-button", r#type: "button", onclick: move |_| state.retry_publish(id), {Message::PublishRetry.text()} }
        }
        if !uncertain {
            button { class: "text-button", r#type: "button", disabled: !restorable,
                "popovertarget": queue.map(|(menu, _)| menu), "popovertargetaction": queue.map(|_| "hide"),
                onclick: move |_| state.restore_publish(id, queue.and_then(|(_, opener)| opener.peek().clone())),
                {Message::PublishRestore.text()}
            }
            if !restorable { small { {Message::PublishRestoreBusy.text()} } }
        }
    }
}

#[component]
fn PendingNote(id: Uuid, account: Account) -> Element {
    let state = use_context::<AppState>();
    let revealed = use_signal(|| false);
    let jobs = state.publications.read();
    let Some(job) = jobs.iter().find(|job| job.key == id) else {
        return rsx! {};
    };
    let draft = &job.snapshot.input;
    rsx! {
        article { class: "note-card publish-pending", "data-publication-id": "{id}",
            header { class: "publish-heading",
                Avatar { account: account.clone() }
                strong { DisplayName { account: account.clone() } }
                small { "@{account.username}" }
                span { class: "visibility-indicator", VisibilityIcon { value: draft.visibility } {visibility_label(draft.visibility)} }
            }
            small { class: "publish-phase", role: "status", {job.phase.text()} }
            if draft.reply_to.is_some() { small { class: "publish-context", {Message::PublishReply.text()} } }
            if let Some(cw) = &draft.cw { ContentWarning { title: cw.clone(), revealed } }
            if draft.cw.is_none() || revealed() {
                if !draft.text.is_empty() { p { class: "publish-body", "{draft.text}" } }
                if draft.quote_id.is_some() { small { class: "publish-context", {Message::PublishQuote.text()} } }
                if let Some(poll) = &draft.poll {
                    ul { class: "publish-poll", for choice in &poll.choices { li { "{choice}" } } }
                }
                if !job.snapshot.files.is_empty() {
                    div { class: "publish-media",
                        for (index, file) in job.snapshot.files.iter().enumerate() {
                            PendingAttachment { key: "{file.key}", file: file.clone(), percent: fill(file, index + 1, job.phase) }
                        }
                    }
                }
            }
        }
    }
}

fn fill(file: &PendingFile, ordinal: usize, phase: Phase) -> u8 {
    match (&file.source, phase) {
        (
            PendingSource::Stored(_)
            | PendingSource::Local {
                uploaded: Some(_), ..
            },
            _,
        ) => 100,
        (
            _,
            Phase::Uploading {
                ordinal: active,
                percent,
                ..
            },
        ) if active == ordinal => percent,
        _ => 0,
    }
}

#[component]
fn PendingAttachment(file: PendingFile, percent: u8) -> Element {
    let name = if file.sensitive {
        Message::PublishSensitive.text()
    } else if file.alt.is_empty() {
        file.name()
    } else {
        file.alt.clone()
    };
    rsx! {
        div { class: "publish-attachment", style: "--publish-fill:{percent}%", "data-upload-percent": "{percent}",
            if file.sensitive {
                span { class: "publish-media-label", "{name}" }
            } else if let Some(preview) = &file.preview {
                FilePreview { kind: file.kind, url: preview.0.clone(), name: name.clone(), compact: true }
            } else {
                span { class: "publish-media-label", File {} "{name}" }
            }
            span { class: "publish-percent", role: "progressbar", aria_label: name, aria_valuemin: "0", aria_valuemax: "100", aria_valuenow: "{percent}", "{percent}%" }
        }
    }
}

#[component]
pub(in crate::ui) fn PublicationQueue(
    menu_trigger: Option<Signal<Option<Rc<MountedData>>>>,
) -> Element {
    let state = use_context::<AppState>();
    let mut open = use_signal(|| false);
    let mut opener = use_signal(|| None::<Rc<MountedData>>);
    let account = state.account.read();
    let Some(account) = account.as_ref() else {
        return rsx! {};
    };
    let jobs = state.publications.read();
    let uncertain = super::owner_uncertain(&jobs);
    let visible = jobs
        .iter()
        .filter(|job| job.snapshot.expected_account_id == account.id);
    let count = visible.clone().count();
    let menu = if menu_trigger.is_some() {
        "drawer-publish-queue"
    } else {
        "sidebar-publish-queue"
    };
    let label = Message::PublishQueue.text();
    rsx! {
        button { class: "nav-item publish-queue-trigger", r#type: "button", aria_label: "{label} ({count})", title: &label,
            "popovertarget": menu, aria_controls: menu, aria_expanded: open(), onmounted: move |evt| opener.set(Some(evt.data())),
            ListChecks {} span { "{label} ({count})" }
        }
        div { class: "sidebar-menu publish-queue", id: menu, popover: "auto", role: "group", aria_label: &label,
            ontoggle: move |event| open.set(crate::ui::shared::popover_open(event)),
            strong { "{label}" }
            if count == 0 { p { {Message::PublishEmpty.text()} } }
            for job in visible.rev().take(if open() { count } else { 0 }) {
                {
                    let id = job.key;
                    let input = &job.snapshot.input;
                    let name = input.cw.as_deref().unwrap_or(&input.text);
                    rsx! {
                        div { key: "{id}", class: "publish-queue-item",
                            if !uncertain && !name.is_empty() { strong { class: "publish-queue-excerpt", "{name}" } }
                            span { role: "status", {job.phase.text()} }
                            if job.phase.failed() {
                                {recovery_actions(state, job, uncertain, Some((menu, menu_trigger.unwrap_or(opener))))}
                            }
                        }
                    }
                }
            }
        }
    }
}
