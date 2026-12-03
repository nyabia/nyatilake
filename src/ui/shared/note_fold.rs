use super::Message;
use dioxus::{core::current_scope_id, prelude::*};
use lucide_dioxus::{ChevronDown, ChevronUp};

#[component]
pub(super) fn FoldedNoteBody(body: Element, embeds: Element) -> Element {
    let id = format!("note-fold-{}", current_scope_id().0);
    let mut tall = use_signal(|| false);
    let mut expanded = use_signal(|| false);
    let mut observer = use_signal(|| None::<document::Eval>);
    use_drop(move || {
        if let Some(eval) = *observer.peek() {
            let _ = eval.send(());
        }
    });

    let folded = tall() && !expanded();
    rsx! {
        div { class: "note-fold",
            div { class: "note-fold-limit", aria_hidden: "true" }
            div { class: "note-fold-viewport", id: &id, "data-folded": folded.then_some(""),
                onmounted: {
                    let id = id.clone();
                    move |_| {
                        let mut eval = document::eval(include_str!("note_fold.js"));
                        let _ = eval.send(&id);
                        observer.set(Some(eval));
                        spawn(async move {
                            while let Ok(needs_fold) = eval.recv::<bool>().await {
                                tall.set(needs_fold);
                            }
                        });
                    }
                },
                {body}
            }
            if tall() {
                button { class: "note-fold-toggle text-button", r#type: "button", aria_controls: &id,
                    aria_expanded: !folded,
                    onclick: move |event| { event.stop_propagation(); expanded.toggle(); },
                    if folded {
                        {Message::NoteBodyExpand.text()} span { aria_hidden: "true", ChevronDown {} }
                    } else {
                        {Message::NoteBodyCollapse.text()} span { aria_hidden: "true", ChevronUp {} }
                    }
                }
            }
            if !folded { {embeds} }
        }
    }
}
