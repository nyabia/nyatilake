use crate::{models::is_emoji_name, ui::local_domain};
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
    let class = if doubled { "inline-custom-emoji inline-custom-emoji-lone" } else { "inline-custom-emoji" };
    if !inspect {
        return rsx! { img { class, src, alt: &shortcode, title: &shortcode, onerror: move |_| failed.set(true) } };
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
pub(crate) fn EmojiBubble(label: String, glyph: Element, by: Option<String>, #[props(default)] linked: bool, children: Element) -> Element {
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
    if host.is_empty() { shortcode.to_owned() } else { format!("{shortcode} · {host}") }
}

fn mount_emoji_details(id: &str) {
    let eval = document::eval(
        r#"const popup = document.getElementById(await dioxus.recv());
        if (!popup?.showPopover) return;
        const wrapper = popup.parentElement;
        const trigger = popup.previousElementSibling;
        const link = trigger.closest('a');
        const focusTarget = link ?? trigger;
        const open = () => popup.matches(':popover-open');
        if (!CSS.supports('position-area: bottom span-all')) {
            popup.addEventListener('beforetoggle', event => {
                if (event.newState !== 'open') return;
                const rect = trigger.getBoundingClientRect();
                popup.style.left = `${Math.max(4, Math.min(rect.left, window.innerWidth - 236))}px`;
                const placeAbove = rect.bottom + 100 > window.innerHeight;
                popup.style.top = `${placeAbove ? rect.top : rect.bottom}px`;
                popup.style.transform = placeAbove ? 'translateY(-100%)' : '';
            });
        }
        let transient = false;
        const show = () => {
            if (!open()) {
                transient = true;
                popup.showPopover({source: trigger});
            }
        };
        const hide = () => { if (transient && open()) popup.hidePopover(); };
        wrapper.addEventListener('pointerenter', event => { if (event.pointerType === 'mouse') show(); });
        wrapper.addEventListener('pointerleave', () => {
            if (!focusTarget.matches(':focus-visible')) hide();
        });
        focusTarget.addEventListener('focus', () => {
            if (!focusTarget.matches(':focus-visible')) return;
            if (!link || link.querySelector('.body-emoji-linked') === trigger) show();
        });
        focusTarget.addEventListener('blur', () => { if (!wrapper.matches(':hover')) hide(); });
        if (link) return; // Activating an explicit link must still navigate.
        trigger.addEventListener('click', event => {
            if (transient && open()) event.preventDefault();
            transient = false;
        });
    "#,
    );
    let _ = eval.send(id);
}
