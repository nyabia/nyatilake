mod avatar_decorations;
mod fields;

use super::{AppState, ErrorNotice, Loading, Message, ProfileImageField, SaveSettings};
use crate::{
    api::profile_extensions,
    contracts::profile_extensions::{Change, Editor, Field},
    extensions::PropertyKind,
    models::account::{ProfileImage, MAX_BIO_CHARS},
};
use crate::{models::preferences::Notice, ui::notices::AccountNotice};
use dioxus::prelude::*;
use serde_json::Value;
use std::collections::BTreeMap;

#[component]
pub(super) fn ProfileSettings() -> Element {
    let mut data = use_server_future(profile_extensions::editor)?;
    let mut generation = use_signal(|| 0_u64);
    match data() {
        Some(Ok(editor)) => {
            rsx! { Form { key: "{generation}-{editor.account.id}-{editor.account.extension_revision}", initial: editor, reload: move |_| {
                generation += 1;
                data.restart();
            } } }
        }
        Some(Err(err)) => {
            rsx! { ErrorNotice { message: err.to_string() } button { onclick: move |_| data.restart(), {Message::ProfileReload.text()} } }
        }
        None => rsx! { Loading {} },
    }
}

#[component]
fn Form(initial: Editor, reload: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let mut name = use_signal(|| initial.account.display_name.clone());
    let mut bio = use_signal(|| initial.account.bio.clone());
    let mut base = use_signal(|| initial.account.clone());
    let mut edits = use_signal(BTreeMap::<String, Option<Value>>::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut saved = use_signal(|| false);
    rsx! {
        form { class: "settings-card", onsubmit: move |event| {
            event.prevent_default();
            if busy() { return; }
            busy.set(true);
            error.set(None);
            saved.set(false);
            let revision = base.peek().extension_revision;
            let changes = edits().into_iter().map(|(iri, value)| Change { iri, value }).collect();
            let (name, bio) = (name(), bio());
            spawn(async move {
                match profile_extensions::save(name, bio, revision, changes).await {
                    Ok(updated) => {
                        if state.account.peek().as_ref().is_some_and(|a| a.id == updated.id) {
                            state.set_account(Some(updated.clone()));
                            let mut changed = state.changed_notes;
                            changed.write().clear();
                        }
                        base.set(updated);
                        edits.write().clear();
                        saved.set(true);
                    }
                    Err(err) => error.set(Some(err.to_string())),
                }
                busy.set(false);
            });
        },
            section { class: "settings-form-section", aria_labelledby: "profile-basics-title",
                h3 { id: "profile-basics-title", {Message::ProfileBasics.text()} }
                div { class: "settings-field",
                    label { r#for: "display-name", "표시 이름" }
                    input { id: "display-name", value: "{name}", maxlength: "50", required: true, readonly: busy(),
                        oninput: move |event| { name.set(event.value()); saved.set(false); }
                    }
                }
                div { class: "settings-field",
                    label { r#for: "bio", "소개" }
                    textarea { id: "bio", rows: "3", value: "{bio}", maxlength: "{MAX_BIO_CHARS}", readonly: busy(),
                        oninput: move |event| { bio.set(event.value()); saved.set(false); }
                    }
                }
                div { class: "settings-field",
                    label { r#for: "follow-welcome", {Message::FollowWelcomeTitle.text()} }
                    textarea { id: "follow-welcome", rows: "2", maxlength: "256", readonly: busy(),
                        aria_describedby: state.shows_notice(Notice::Welcome).then_some("follow-welcome-hint"),
                        value: edits.read().get(crate::models::account::FOLLOW_WELCOME).cloned()
                            .unwrap_or_else(|| base.read().extension_properties.get(crate::models::account::FOLLOW_WELCOME).cloned())
                            .and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default(),
                        oninput: move |event| {
                            let text = event.value();
                            let next = (!text.trim().is_empty()).then_some(Value::String(text));
                            edits.write().insert(crate::models::account::FOLLOW_WELCOME.into(), next);
                            saved.set(false);
                        }
                    }
                    AccountNotice { notice: Notice::Welcome, class: "section-description", id: "follow-welcome-hint",
                        {Message::FollowWelcomeHint.text()}
                    }
                }
            }
            if !initial.fields.is_empty() {
                section { class: "settings-form-section", aria_labelledby: "profile-public-properties-title",
                    h3 { id: "profile-public-properties-title", {Message::PublicProfileFields.text()} }
                    AccountNotice { notice: Notice::ProfileFields, class: "section-description", id: "profile-public-properties-hint",
                        {Message::PublicProfileFieldsHint.text()}
                    }
                    fieldset { class: "settings-form-fields", disabled: busy(),
                        aria_labelledby: "profile-public-properties-title",
                        aria_describedby: state.shows_notice(Notice::ProfileFields).then_some("profile-public-properties-hint"),
                        for field in initial.fields {
                            PropertyInput { key: "{field.iri}",
                                value: edits.read().get(&field.iri).cloned().unwrap_or_else(|| base.read().extension_properties.get(&field.iri).cloned()),
                                field: field.clone(),
                                onchange: move |value| { edits.write().insert(field.iri.clone(), value); saved.set(false); }
                            }
                        }
                    }
                }
            }
            if let Some(message) = error() {
                ErrorNotice { message }
                button { r#type: "button", onclick: move |_| reload.call(()), {Message::ProfileReload.text()} }
            }
            SaveSettings { busy: busy(), saved: saved() }
        }
        avatar_decorations::DecorationSettings { account_id: initial.account.id.clone(), updated: move |updated: crate::models::account::Account| {
            if state.account.peek().as_ref().is_some_and(|a| a.id == updated.id) {
                state.set_account(Some(updated.clone()));
                let mut changed = state.changed_notes;
                changed.write().clear();
            }
            base.set(updated);
        } }
        fields::ProfileFieldsEditorCard { account_id: initial.account.id, initial: initial.profile_fields, reload }
        section { class: "settings-card",
            h3 { "프로필 이미지" }
            div { class: "profile-image-fields",
                ProfileImageField { slot: ProfileImage::Avatar }
                ProfileImageField { slot: ProfileImage::Banner }
            }
        }
    }
}

#[component]
fn PropertyInput(
    field: Field,
    value: Option<Value>,
    onchange: EventHandler<Option<Value>>,
) -> Element {
    match field.kind {
        PropertyKind::Boolean => rsx! {
            label { class: "profile-field-check",
                input { r#type: "checkbox", checked: value.as_ref().and_then(Value::as_bool).unwrap_or(false),
                    onchange: move |event| onchange.call(Some(Value::Bool(event.checked())))
                }
                span { "{field.label}" }
            }
        },
        PropertyKind::String => rsx! {
            div { class: "settings-field",
                label {
                    "{field.label}"
                    input { value: value.as_ref().and_then(Value::as_str).unwrap_or_default(),
                        oninput: move |event| onchange.call(Some(Value::String(event.value())))
                    }
                }
                if value.is_some() {
                    button { r#type: "button", onclick: move |_| onchange.call(None), {Message::ProfileUnsetField.text()} }
                }
            }
        },
    }
}
