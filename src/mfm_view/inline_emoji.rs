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

    let review_key = match &author_host {
        Some(host) => format!("{name}@{host}"),
        None => name,
    };
    let label = identifier(&shortcode, author_host);
    rsx! {
        EmojiBubble { label: label.clone(), linked, review_key: (!linked).then_some(review_key),
            glyph: rsx! { img { src: src.clone(), alt: "", loading: "lazy" } },
            img { class, src, alt: if linked { label } else { String::new() }, onerror: move |_| failed.set(true) }
        }
    }
}

#[component]
pub(crate) fn EmojiInfo(
    label: String,
    glyph: Element,
    by: Option<String>,
    review_key: Option<String>,
) -> Element {
    let review = review_key.as_deref().and_then(|key| {
        let state = try_use_context::<crate::ui::AppState>()?;
        if !state
            .account
            .read()
            .as_ref()
            .is_some_and(|account| account.is_admin)
        {
            return None;
        }
        crate::ui::emoji_review_route(key)
    });
    rsx! {
        span { class: "emoji-info",
            span { class: "emoji-info-glyph", aria_hidden: true, {glyph} }
            if let Some(to) = review {
                Link { class: "emoji-review-link", to, code { "{label}" } }
            } else {
                code { "{label}" }
            }
            if let Some(by) = by { small { "{by}" } }
        }
    }
}

#[component]
pub(crate) fn EmojiBubble(
    label: String,
    glyph: Element,
    by: Option<String>,
    review_key: Option<String>,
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
                onclick: move |event| {
                    if linked { event.prevent_default(); }
                    event.stop_propagation();
                },
                EmojiInfo { label, glyph, by, review_key }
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
