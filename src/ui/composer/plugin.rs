use super::{attachments::MAX_ATTACHMENTS, DraftState};
use crate::{extensions::AttachmentAction, ui::AppState};
use dioxus::prelude::*;
use dioxus_primitives::dialog::DialogTitle;
use lucide_dioxus::*;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod broker;

const UNAVAILABLE: &str = "그림 편집 확장을 사용할 수 없어요.";

#[derive(Clone, Copy, PartialEq)]
struct Revision {
    viewer: u64,
    extensions: u64,
    draft: u64,
}

#[derive(Clone, PartialEq)]
pub(super) struct Invocation {
    action: AttachmentAction,
    session: uuid::Uuid,
    revision: Revision,
}

type Catalog = (u64, u64, Vec<AttachmentAction>);

#[derive(Clone, Copy, PartialEq)]
pub(super) struct AttachmentActions {
    pub(super) active: Signal<Option<Invocation>>,
    pub(super) cancel: Callback<()>,
    catalog: Resource<Option<Catalog>>,
    open: Callback<AttachmentAction>,
    error: Signal<Option<String>>,
    draft: DraftState,
    modal_open: Option<Signal<bool>>,
    pub(super) invalidate: Callback<()>,
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
impl AttachmentActions {
    fn is_current(self, state: AppState, invocation: &Invocation) -> bool {
        self.active.peek().as_ref() == Some(invocation)
            && self.modal_open.is_none_or(|open| *open.peek())
            && state.account.peek().is_some()
            && invocation.revision == current_revision(state, self.draft)
    }
}

fn current_revision(state: AppState, draft: DraftState) -> Revision {
    Revision {
        viewer: *state.viewer_revision.peek(),
        extensions: *state.extension_revision.peek(),
        draft: *draft.generation.peek(),
    }
}

pub(super) fn use_attachment_actions(
    draft: DraftState,
    modal_open: Option<Signal<bool>>,
    error: Signal<Option<String>>,
    busy: Signal<bool>,
    invalidate: Callback<()>,
) -> AttachmentActions {
    let state = use_context::<AppState>();
    let mut active = use_signal(|| None::<Invocation>);
    let catalog = use_resource(move || {
        let viewer = (state.viewer_revision)();
        let extensions = (state.extension_revision)();
        let ready = (state.interactive)()
            && state.account.read().is_some()
            && modal_open.is_none_or(|open| open());
        async move {
            if !ready {
                return None;
            }
            let actions = crate::api::attachment_actions().await.ok()?;
            Some((viewer, extensions, actions))
        }
    });

    let mut report = error;
    let open = use_callback(move |action: AttachmentAction| {
        if *busy.peek()
            || active.peek().is_some()
            || state.account.peek().is_none()
            || !action.is_supported()
        {
            return;
        }
        if draft.files.peek().len() >= MAX_ATTACHMENTS {
            report.set(Some(attachment_limit_error()));
            return;
        }
        report.set(None);
        active.set(Some(Invocation {
            action,
            session: uuid::Uuid::new_v4(),
            revision: current_revision(state, draft),
        }));
    });
    let cancel = use_callback(move |()| {
        if active.peek().is_some() {
            active.set(None);
        }
    });
    use_effect(move || {
        let revision = Revision {
            viewer: (state.viewer_revision)(),
            extensions: (state.extension_revision)(),
            draft: (draft.generation)(),
        };
        let shown = modal_open.is_none_or(|open| open());
        let opened = active.read().as_ref().map(|invocation| invocation.revision);
        if let Some(opened) = opened.filter(|opened| !shown || *opened != revision) {
            cancel.call(());
            if shown && opened.extensions != revision.extensions {
                report.set(Some(UNAVAILABLE.into()));
            }
        }
    });
    AttachmentActions {
        active,
        cancel,
        catalog,
        open,
        error,
        draft,
        modal_open,
        invalidate,
    }
}

#[component]
pub(super) fn AttachmentActionButtons(actions: AttachmentActions, disabled: bool) -> Element {
    let state = use_context::<AppState>();
    let catalog = actions.catalog.read();
    let Some((viewer, extensions, entries)) = catalog.as_ref().and_then(Option::as_ref) else {
        return rsx! {};
    };
    if *viewer != (state.viewer_revision)() || *extensions != (state.extension_revision)() {
        return rsx! {};
    }
    let open = actions.open;
    rsx! {
        for action in entries.iter().filter(|action| action.is_supported()) {
            if let Some(icon) = action_icon(&action.icon) {
                button {
                    key: "{action.id}",
                    class: "icon-button attachment-plugin-button",
                    r#type: "button",
                    "data-attachment-action": "{action.id}",
                    aria_label: "{action.label}",
                    title: "{action.label} · {action.url}",
                    disabled,
                    onclick: {
                        let action = action.clone();
                        move |_| open.call(action.clone())
                    },
                    {icon}
                }
            }
        }
    }
}

fn action_icon(name: &str) -> Option<Element> {
    Some(match name {
        "pencil" => rsx! { Pencil {} },
        "brush" => rsx! { Brush {} },
        "palette" => rsx! { Palette {} },
        "image-plus" => rsx! { ImagePlus {} },
        _ => return None,
    })
}

#[component]
pub(super) fn AttachmentEditor(actions: AttachmentActions, invocation: Invocation) -> Element {
    rsx! {
        section { class: "attachment-editor",
            header {
                div {
                    DialogTitle { class: "composer-title", "{invocation.action.label}" }
                    small { class: "attachment-editor-destination", title: "{invocation.action.url}",
                        "{invocation.action.url}"
                    }
                }
                button { class: "button", r#type: "button", "data-attachment-editor-cancel": "",
                    onmounted: move |event| {
                        spawn(async move { let _ = event.data().set_focus(true).await; });
                    },
                    onclick: move |_| actions.cancel.call(()), X {} "편집 닫기"
                }
            }
            {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                { rsx! { broker::Frame { actions, invocation: invocation.clone() } } }
                #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
                { rsx! {} }
            }
        }
    }
}

fn attachment_limit_error() -> String {
    format!("파일은 한 글에 {MAX_ATTACHMENTS}개까지 첨부할 수 있어요.")
}
