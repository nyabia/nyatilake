use crate::{
    models::site::{ServerRule, SiteSettings, SERVER_RULE_LIMIT},
    ui::i18n::{admin_rules_guide, server_rule_number, Message},
};
use dioxus::prelude::*;

#[component]
pub(super) fn RulesEditor(
    draft: Signal<SiteSettings>,
    busy: bool,
    on_change: EventHandler<()>,
) -> Element {
    let settings = draft.read();
    let entries = settings.rule_entries.as_deref().unwrap_or_default();
    let count = entries.len();

    rsx! {
        section { class: "settings-form-section rule-editor", aria_labelledby: "rule-editor-heading",
            h3 { id: "rule-editor-heading", {Message::ServerRules.text()} }
            p { class: "section-description", id: "rule-editor-guide", {admin_rules_guide()} }
            if !entries.is_empty() {
                ol { class: "rule-editor-rows", role: "list",
                    for (index, entry) in entries.iter().enumerate() {
                        li { key: "{entry.id}",
                            fieldset { class: "rule-editor-row", disabled: busy,
                                legend { {server_rule_number(index + 1)} }
                                div { class: "settings-field",
                                    label { r#for: "rule-text-{entry.id}", {Message::AdminRuleText.text()} }
                                    textarea { id: "rule-text-{entry.id}", rows: "2", required: true,
                                        value: "{entry.text}", aria_describedby: "rule-editor-guide",
                                        oninput: move |event| edit_rules(draft, |entries| entries[index].text = event.value()),
                                    }
                                }
                                div { class: "settings-field",
                                    label { r#for: "rule-hint-{entry.id}", {Message::AdminRuleHint.text()} }
                                    textarea { id: "rule-hint-{entry.id}", rows: "3",
                                        value: "{entry.hint}", aria_describedby: "rule-editor-guide",
                                        oninput: move |event| edit_rules(draft, |entries| entries[index].hint = event.value()),
                                    }
                                }
                                div { class: "rule-editor-actions",
                                    button { class: "button", r#type: "button", aria_disabled: index == 0,
                                        onclick: move |_| if index > 0 {
                                            edit_rules(draft, |entries| entries.swap(index, index - 1));
                                            on_change.call(());
                                        },
                                        {Message::AdminRuleUp.text()}
                                    }
                                    button { class: "button", r#type: "button", aria_disabled: index + 1 == count,
                                        onclick: move |_| if index + 1 < count {
                                            edit_rules(draft, |entries| entries.swap(index, index + 1));
                                            on_change.call(());
                                        },
                                        {Message::AdminRuleDown.text()}
                                    }
                                    button { class: "button", r#type: "button",
                                        onclick: move |_| {
                                            edit_rules(draft, |entries| { entries.remove(index); });
                                            on_change.call(());
                                        },
                                        {Message::AdminRuleRemove.text()}
                                    }
                                }
                            }
                        }
                    }
                }
            }
            button { class: "button", r#type: "button", disabled: busy || count >= SERVER_RULE_LIMIT,
                onclick: move |_| {
                    edit_rules(draft, |entries| entries.push(ServerRule {
                        id: uuid::Uuid::new_v4().to_string(),
                        text: String::new(),
                        hint: String::new(),
                    }));
                    on_change.call(());
                },
                {Message::AdminRuleAdd.text()}
            }
        }
    }
}

fn edit_rules(mut draft: Signal<SiteSettings>, action: impl FnOnce(&mut Vec<ServerRule>)) {
    action(draft.write().rule_entries.get_or_insert_with(Vec::new));
}
