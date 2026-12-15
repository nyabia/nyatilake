use super::{save_appearance, SaveSettings};
use crate::{
    models::preferences::{Appearance, AppearanceFields, ColorTheme, FontSize},
    ui::{
        appearance::{
            default_accent, font_size_value, palette_style, theme_value, BackgroundSettings,
        },
        i18n::Message,
        shared::ErrorNotice,
        AppState,
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{Moon, Palette, Sun, Type};

const THEMES: [(ColorTheme, Message, Message); 2] = [
    (
        ColorTheme::Light,
        Message::SettingsThemeLight,
        Message::SettingsThemeLightHint,
    ),
    (
        ColorTheme::Dark,
        Message::SettingsThemeDark,
        Message::SettingsThemeDarkHint,
    ),
];

const FONT_SIZES: [(FontSize, Message, &str); 5] = [
    (
        FontSize::VerySmall,
        Message::SettingsFontSizeVerySmall,
        "87.5%",
    ),
    (FontSize::Small, Message::SettingsFontSizeSmall, "93.75%"),
    (FontSize::Normal, Message::SettingsFontSizeNormal, "100%"),
    (FontSize::Large, Message::SettingsFontSizeLarge, "106.25%"),
    (
        FontSize::VeryLarge,
        Message::SettingsFontSizeVeryLarge,
        "112.5%",
    ),
];

fn same_theme(left: &Appearance, right: &Appearance) -> bool {
    left.theme == right.theme && left.accent_color == right.accent_color
}

fn edit_theme(
    state: AppState,
    mut draft: Signal<Option<Appearance>>,
    edit: impl FnOnce(&mut Appearance),
) {
    let stored = state.appearance.peek();
    let mut draft = draft.write();
    let input = draft.get_or_insert_with(|| (*stored).clone());
    edit(input);
    if same_theme(input, &stored) {
        *draft = None;
    }
}

#[component]
pub(super) fn ThemeSettings(account_id: String) -> Element {
    let state = use_context::<AppState>();
    let draft = use_signal(|| None::<Appearance>);
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let busy = state.appearance_write.pending();

    let stored = state.appearance.read();
    let pending = draft.read();
    let appearance = pending.as_ref().unwrap_or(&stored);
    let theme = appearance.theme;
    let custom = appearance.accent_color.is_some();
    let accent = appearance
        .accent_color
        .as_deref()
        .unwrap_or(default_accent(theme));
    let unchanged = same_theme(appearance, &stored);
    let preview_style = palette_style(appearance);
    let form_account = account_id.clone();

    rsx! {
        form { id: "theme-color-settings", class: "settings-card",
            oninput: move |_| { saved.set(false); error.set(None); },
            onsubmit: move |event| {
                event.prevent_default();
                let stored = state.appearance.peek();
                let pending = draft.peek();
                let Some(input) = pending.as_ref().filter(|input| !same_theme(input, &stored)) else {
                    return;
                };
                let input = Appearance { font_size: stored.font_size, ..input.clone() };
                drop(pending);
                drop(stored);
                save_appearance(state, &form_account, input, AppearanceFields::Theme, draft, saved, error);
            },
            fieldset { class: "layout-preference", disabled: busy,
                legend { Palette {} {Message::SettingsTheme.text()} }
                div { class: "layout-options",
                    for (option, label, hint) in THEMES {
                        label { key: "{option:?}", class: if theme == option { "layout-option selected" } else { "layout-option" },
                            input { id: format!("theme-{}", theme_value(option)), r#type: "radio", name: "theme",
                                value: theme_value(option), checked: theme == option,
                                onchange: move |_| edit_theme(state, draft, |input| input.theme = option),
                            }
                            if option == ColorTheme::Light { Sun {} } else { Moon {} }
                            strong { {label.text()} }
                            span { {hint.text()} }
                        }
                    }
                }
            }
            label { class: "theme-accent-toggle",
                input { id: "theme-accent-custom", r#type: "checkbox", checked: custom, disabled: busy,
                    onchange: move |event| {
                        let enabled = event.checked();
                        let stored = state.appearance.peek();
                        edit_theme(state, draft, |input| {
                            input.accent_color = enabled.then(|| {
                                stored.accent_color.clone().unwrap_or_else(|| default_accent(input.theme).to_owned())
                            });
                        });
                    },
                }
                {Message::SettingsAccentCustom.text()}
            }
            div { class: "settings-field theme-accent-field",
                label { r#for: "accent-color", {Message::SettingsAccent.text()} }
                input { id: "accent-color", r#type: "color", value: accent,
                    disabled: busy || !custom,
                    oninput: move |event| edit_theme(state, draft, |input| input.accent_color = Some(event.value())),
                }
                button { id: "theme-accent-reset", r#type: "button", class: "text-button", disabled: busy || !custom,
                    onclick: move |_| {
                        edit_theme(state, draft, |input| input.accent_color = None);
                        saved.set(false);
                        error.set(None);
                    },
                    {Message::SettingsAccentDefault.text()}
                }
            }
            p { class: "section-description", {Message::SettingsAccentHint.text()} }
            figure { class: "theme-accent-preview", "data-theme": theme_value(theme), style: preview_style,
                figcaption { {Message::SettingsThemePreview.text()} }
                div { class: "theme-accent-preview-surface",
                    strong { {Message::SettingsThemePreviewTitle.text()} }
                    mark { {Message::SettingsAccent.text()} }
                    p { {Message::SettingsThemePreviewSample.text()} }
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy, saved: saved(), unchanged }
        }
        BackgroundSettings { account_id }
    }
}

#[component]
pub(super) fn FontSizeSettings(account_id: String) -> Element {
    let state = use_context::<AppState>();
    let mut draft = use_signal(|| None::<FontSize>);
    let mut saved = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let stored = state.appearance.read().font_size;
    let selected = draft().unwrap_or(stored);
    let unchanged = selected == stored;
    let busy = state.appearance_write.pending();

    rsx! {
        form { class: "settings-card",
            oninput: move |_| { saved.set(false); error.set(None); },
            onsubmit: move |event| {
                event.prevent_default();
                let stored = state.appearance.peek();
                let Some(font_size) = (*draft.peek()).filter(|size| *size != stored.font_size) else {
                    return;
                };
                let input = Appearance { font_size, ..(*stored).clone() };
                drop(stored);
                save_appearance(state, &account_id, input, AppearanceFields::FontSize, draft, saved, error);
            },
            fieldset { class: "layout-preference", disabled: busy,
                legend { Type {} {Message::SettingsFontSize.text()} }
                div { class: "layout-options font-size-options",
                    for (size, label, percent) in FONT_SIZES {
                        label { key: "{size:?}", class: if selected == size { "layout-option selected" } else { "layout-option" },
                            input { r#type: "radio", name: "font-size", value: font_size_value(size), checked: selected == size,
                                onchange: move |_| draft.set((size != state.appearance.peek().font_size).then_some(size)),
                            }
                            strong { {label.text()} }
                            span { "{percent}" }
                        }
                    }
                }
            }
            p { class: "section-description", {Message::SettingsFontSizeHint.text()} }
            figure { class: "font-size-preview",
                figcaption { {Message::SettingsFontSizePreview.text()} }
                p { class: "font-size-preview-sample", "data-font-size": font_size_value(selected),
                    {Message::SettingsFontSizeSample.text()}
                }
            }
            if let Some(message) = error() { ErrorNotice { message } }
            SaveSettings { busy, saved: saved(), unchanged }
        }
    }
}
