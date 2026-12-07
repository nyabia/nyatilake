use crate::{models::emoji::is_emoji_name, ui::local_domain};
use dioxus::{core::current_scope_id, prelude::*};

#[component]
pub(super) fn InlineCustomEmoji(
    name: String,
    remote_emoji_note_id: Option<String>,
    #[props(default)] author_host: Option<String>,
    #[props(default)] doubled: bool,
    #[props(default)] inspect: bool,
    #[props(default)] linked: bool,
) -> Element {
    let mut failed = use_signal(|| false);
    let shortcode = format!(":{name}:");
    if failed() || !is_emoji_name(&name) {
        return rsx! { span { class: "mfm-custom-emoji", "{shortcode}" } };
    }

    let src = match remote_emoji_note_id {
        Some(id) => format!("/remote-note-emoji-icons/{id}/{name}"),
        None => format!("/emoji-icons/{name}"),
    };
    let class = if doubled {
        "inline-custom-emoji inline-custom-emoji-lone"
    } else {
        "inline-custom-emoji"
    };
    if !inspect {
        return rsx! {
            EmojiBubble { label: shortcode.clone(), linked: true,
                glyph: rsx! { img { src: src.clone(), alt: "", loading: "lazy" } },
                img { class, src, alt: &shortcode, onerror: move |_| failed.set(true) }
            }
        };
    }

    let label = identifier(&shortcode, author_host);
    rsx! {
        EmojiBubble { label: label.clone(), linked,
            glyph: rsx! { img { src: src.clone(), alt: "", loading: "lazy" } },
            img { class, src, alt: if linked { label } else { String::new() }, onerror: move |_| failed.set(true) }
        }
    }
}

#[component]
pub(crate) fn EmojiInfo(label: String, glyph: Element, by: Option<String>) -> Element {
    rsx! {
        span { class: "emoji-info",
            span { class: "emoji-info-glyph", aria_hidden: true, {glyph} }
            code { "{label}" }
            if let Some(by) = by { small { "{by}" } }
        }
    }
}

#[component]
pub(crate) fn EmojiBubble(
    label: String,
    glyph: Element,
    by: Option<String>,
    #[props(default)] linked: bool,
    children: Element,
) -> Element {
    let id = format!("emoji-info-{}", current_scope_id().0);
    rsx! {
        span { class: "body-emoji", style: "--body-emoji-anchor: --{id}",
            onmounted: { let id = id.clone(); move |_| mount_emoji_details(&id) },
            if linked {
                span { class: "body-emoji-linked",
                    {children}
                }
            } else {
                button { class: "body-emoji-trigger", r#type: "button", aria_label: &label,
                    "popovertarget": &id,
                    {children}
                }
            }
            span { class: "body-emoji-details", id: &id, popover: "auto", aria_hidden: linked,
                onclick: move |event| { event.prevent_default(); event.stop_propagation(); },
                EmojiInfo { label, glyph, by }
            }
        }
    }
}

fn identifier(shortcode: &str, host: Option<String>) -> String {
    let host = host.unwrap_or_else(local_domain);
    if host.is_empty() {
        shortcode.to_owned()
    } else {
        format!("{shortcode} · {host}")
    }
}

fn mount_emoji_details(id: &str) {
    let eval = document::eval(include_str!("emoji_hover.js"));
    let _ = eval.send(id);
}
