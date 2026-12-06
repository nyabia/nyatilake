use crate::{
    api::profile_fields,
    models::profile_fields::{
        PROFILE_FIELD_LENGTH, PROFILE_FIELD_LIMIT, ProfileFieldInput, ProfileFieldsEditor,
    },
    ui::i18n::{Message, profile_field_row},
};
use dioxus::prelude::*;
use super::super::{ErrorNotice, SaveSettings};

#[component]
pub(super) fn ProfileFieldsEditorCard(
    account_id: String,
    initial: ProfileFieldsEditor,
    reload: EventHandler<()>,
) -> Element {
    let mut rows = use_signal(|| initial.fields.into_iter().enumerate().collect::<Vec<_>>());
    let mut next_key = use_signal(|| rows.peek().len());
    let mut revision = use_signal(|| initial.revision);
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<ServerFnError>);
    let row_count = rows.read().len();

    rsx! {
        form { class: "settings-card profile-fields-editor", aria_labelledby: "profile-fields-title",
            onsubmit: move |event| {
                event.prevent_default();
                if busy() { return; }
                busy.set(true);
                saved.set(false);
                error.set(None);
                let fields = rows.peek().iter().map(|(_, field)| field.clone()).collect();
                let account_id = account_id.clone();
                spawn(async move {
                    match profile_fields::save(account_id, revision(), fields).await {
                        Ok(updated) => {
                            revision.set(updated.revision);
                            for ((_, row), field) in rows.write().iter_mut().zip(updated.fields) {
                                *row = field;
                            }
                            saved.set(true);
                        }
                        Err(err) => error.set(Some(err)),
                    }
                    busy.set(false);
                });
            },
            h2 { id: "profile-fields-title", {Message::ProfileFieldTitle.text()} }
            p { id: "profile-fields-help", class: "section-description", {Message::ProfileFieldHint.text()} }
            ol { class: "profile-field-rows", role: "list",
                for (index, (key, field)) in rows.read().iter().enumerate() {
                    li { key: "{key}",
                        ProfileFieldRow {
                            index, row_count, field: field.clone(), busy: busy(),
                            on_name: move |value| { rows.write()[index].1.name = value; saved.set(false); },
                            on_value: move |value| { rows.write()[index].1.value = value; saved.set(false); },
                            on_move: move |next| { rows.write().swap(index, next); saved.set(false); },
                            on_remove: move |_| { rows.write().remove(index); saved.set(false); },
                        }
                    }
                }
            }
            button { class: "button", r#type: "button", disabled: busy() || row_count >= PROFILE_FIELD_LIMIT,
                onclick: move |_| {
                    let key = next_key();
                    next_key += 1;
                    rows.write().push((key, ProfileFieldInput::default()));
                    saved.set(false);
                },
                {Message::ProfileFieldAdd.text()}
            }
            if let Some(err) = error() {
                ErrorNotice { message: err.to_string() }
                if matches!(err, ServerFnError::ServerError { code: 409, .. }) {
                    button { class: "button", r#type: "button", onclick: move |_| reload.call(()), {Message::ProfileReload.text()} }
                }
            }
            SaveSettings { busy: busy(), saved: saved() }
        }
    }
}

#[component]
fn ProfileFieldRow(
    index: usize,
    row_count: usize,
    field: ProfileFieldInput,
    busy: bool,
    on_name: EventHandler<String>,
    on_value: EventHandler<String>,
    on_move: EventHandler<usize>,
    on_remove: EventHandler<()>,
) -> Element {
    let pattern = format!(r"[\s\S]{{1,{PROFILE_FIELD_LENGTH}}}");
    let maxlength = PROFILE_FIELD_LENGTH * 2;
    rsx! {
        fieldset { class: "profile-field-row", disabled: busy,
            legend { {profile_field_row(index + 1)} }
            div { class: "settings-field",
                label { r#for: "profile-field-name-{index}", {Message::ProfileFieldName.text()} }
                input { id: "profile-field-name-{index}", value: field.name, required: true,
                    maxlength: maxlength, pattern: pattern.clone(), aria_describedby: "profile-fields-help",
                    oninput: move |event| on_name.call(event.value()),
                }
            }
            div { class: "settings-field",
                label { r#for: "profile-field-value-{index}", {Message::ProfileFieldValue.text()} }
                input { id: "profile-field-value-{index}", value: field.value, required: true,
                    maxlength: maxlength, pattern, aria_describedby: "profile-fields-help",
                    oninput: move |event| on_value.call(event.value()),
                }
            }
            div { class: "profile-field-controls",
                button { class: "button", r#type: "button", aria_disabled: index == 0,
                    onclick: move |_| if index > 0 { on_move.call(index - 1); },
                    {Message::ProfileFieldMoveUp.text()}
                }
                button { class: "button", r#type: "button", aria_disabled: index + 1 == row_count,
                    onclick: move |_| if index + 1 < row_count { on_move.call(index + 1); },
                    {Message::ProfileFieldMoveDown.text()}
                }
                button { class: "button", r#type: "button", onclick: move |_| on_remove.call(()),
                    {Message::ProfileFieldRemove.text()}
                }
            }
        }
    }
}
