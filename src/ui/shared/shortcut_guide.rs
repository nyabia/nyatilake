use super::Message;
use crate::ui::AppState;
use dioxus::prelude::*;
use lucide_dioxus::{Keyboard, X};

const DIALOG_ID: &str = "shortcut-guide";
const DESKTOP_TRIGGER: &str = "shortcut-guide-sidebar";
const OPEN_EVENT: &str = "nyatilake:open-shortcut-guide";

#[component]
pub(in crate::ui) fn ShortcutGuideButton(
    #[props(default)] before_open: Option<EventHandler<()>>,
    #[props(default)] return_to: Option<&'static str>,
) -> Element {
    let label = Message::ShortcutGuideMenu.text();
    rsx! {
        button { class: "nav-item shortcut-guide-launch", r#type: "button",
            id: return_to.is_none().then_some(DESKTOP_TRIGGER),
            "data-shortcut-guide-return": return_to.is_none().then_some(""),
            aria_label: &label, title: &label, aria_haspopup: "dialog", aria_controls: DIALOG_ID, aria_keyshortcuts: "?",
            onclick: move |_| {
                if let Some(close) = before_open { close.call(()); }
                request_open(return_to.unwrap_or(DESKTOP_TRIGGER));
            },
            Keyboard {} span { "{label}" }
        }
    }
}

#[component]
pub(in crate::ui) fn ShortcutGuide() -> Element {
    let state = use_context::<AppState>();
    let mut listener = use_signal(|| None::<document::Eval>);
    use_drop(move || {
        if let Some(eval) = *listener.peek() { let _ = eval.send(()); }
    });
    rsx! {
        dialog { class: "shortcut-guide", id: DIALOG_ID, aria_labelledby: "shortcut-guide-title",
            "data-shortcut-guide-blocked": (state.composer_open)().then_some(""),
            onmounted: move |_| listener.set(Some(mount_guide())),
            header { class: "shortcut-guide-header",
                h2 { id: "shortcut-guide-title", {Message::ShortcutGuideTitle.text()} }
                form { method: "dialog",
                    button { class: "button button-small", r#type: "submit", autofocus: true,
                        X {} span { {Message::ShortcutGuideClose.text()} }
                    }
                }
            }
            div { class: "shortcut-guide-content",
                ShortcutGroup { title: Message::ShortcutGuideApp.text(),
                    ShortcutRow { label: Message::ShortcutGuideOpen.text(), kbd { "?" } }
                    ShortcutRow { label: Message::ShortcutGuideCloseAction.text(), kbd { "Esc" } }
                }
                ShortcutGroup { title: Message::ShortcutGuideTimeline.text(), hint: Some(Message::ShortcutGuideFocusHint.text()),
                    for (key, label) in [
                        ("Tab", Message::ShortcutGuideFocus), ("j", Message::ShortcutGuideNext),
                        ("k", Message::ShortcutGuidePrevious), ("n", Message::ShortcutGuideNewNote),
                    ] {
                        ShortcutRow { key: "{key}", label: label.text(), kbd { "{key}" } }
                    }
                }
                ShortcutGroup { title: Message::ShortcutGuideFocused.text(),
                    for (key, label) in [
                        ("↓", Message::ShortcutGuideNext), ("↑", Message::ShortcutGuidePrevious),
                        ("Enter", Message::ShortcutGuideDetail), ("r", Message::ShortcutGuideReply),
                        ("e", Message::ShortcutGuideReaction), ("b", Message::ShortcutGuideRenote),
                        ("m", Message::ShortcutGuideMore),
                    ] {
                        ShortcutRow { key: "{key}", label: label.text(), kbd { "{key}" } }
                    }
                }
                ShortcutGroup { title: Message::ShortcutGuideComposer.text(),
                    ShortcutRow { label: Message::ShortcutGuideSubmit.text(),
                        span { kbd { "Ctrl" } " + " kbd { "Enter" } }
                        span { "/" }
                        span { kbd { "Cmd" } " + " kbd { "Enter" } }
                    }
                }
            }
        }
    }
}

#[component]
fn ShortcutGroup(title: String, #[props(default)] hint: Option<String>, children: Element) -> Element {
    rsx! {
        section { class: "shortcut-guide-group",
            h3 { "{title}" }
            if let Some(hint) = hint { p { class: "shortcut-guide-hint", "{hint}" } }
            dl { {children} }
        }
    }
}

#[component]
fn ShortcutRow(label: String, children: Element) -> Element {
    rsx! { div { class: "shortcut-guide-row", dt { {children} } dd { "{label}" } } }
}

fn request_open(opener: &str) {
    let eval = document::eval(r#"
        const [id, type, opener] = await dioxus.recv();
        document.getElementById(id)?.dispatchEvent(new CustomEvent(type, {detail: opener}));
    "#);
    let _ = eval.send((DIALOG_ID, OPEN_EVENT, opener));
}

fn mount_guide() -> document::Eval {
    let eval = document::eval(r#"
        const [id, openEvent] = await dioxus.recv();
        const dialog = document.getElementById(id);
        if (!dialog) return;
        const editors = 'input,textarea,select,[role="textbox"],[role="searchbox"],[role="combobox"],[role="spinbutton"]';
        const visible = node => node.getClientRects().length && getComputedStyle(node).visibility === 'visible';
        const canFocus = node => node instanceof HTMLElement && node !== document.body
            && !node.closest('[inert],[hidden],[aria-hidden="true"]') && !node.matches(':disabled') && visible(node);
        const blocked = () => dialog.hasAttribute('data-shortcut-guide-blocked')
            || document.querySelector('dialog[open],:popover-open')
            || Array.from(document.querySelectorAll('[role="dialog"],[role="alertdialog"],[aria-modal="true"]')).some(visible);
        let invoker;

        const show = opener => {
            if (!dialog.isConnected || blocked()) return false;
            invoker = canFocus(opener) ? opener : null;
            invoker?.focus({preventScroll: true});
            dialog.showModal();
            return true;
        };
        const keydown = event => {
            if (event.key !== '?' || event.defaultPrevented || event.repeat || event.isComposing
                || event.keyCode === 229 || event.altKey || event.ctrlKey || event.metaKey) return;
            if (event.composedPath().some(node => node instanceof Element
                && (node.isContentEditable || node.matches(editors)))) return;
            if (show(document.activeElement)) event.preventDefault();
        };
        const request = event => show(document.getElementById(event.detail));
        const closed = () => {
            if (dialog.open) return;
            if (!canFocus(document.activeElement) && !blocked()) {
                const fallback = canFocus(invoker) ? invoker :
                    Array.from(document.querySelectorAll('[data-shortcut-guide-return]')).find(canFocus);
                fallback?.focus({preventScroll: true});
            }
            invoker = null;
        };

        document.addEventListener('keydown', keydown);
        dialog.addEventListener(openEvent, request);
        dialog.addEventListener('close', closed);
        try { await dioxus.recv(); }
        finally {
            document.removeEventListener('keydown', keydown);
            dialog.removeEventListener(openEvent, request);
            dialog.removeEventListener('close', closed);
        }
    "#);
    let _ = eval.send((DIALOG_ID, OPEN_EVENT));
    eval
}
