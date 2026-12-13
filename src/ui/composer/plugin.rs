use super::DraftState;
use crate::{extensions::AttachmentAction, models::compose::MAX_ATTACHMENTS, ui::AppState};
use dioxus::prelude::*;
use dioxus_primitives::dialog::DialogTitle;
use lucide_dioxus::*;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod broker;

const UNAVAILABLE: &str = "그림 편집 확장을 사용할 수 없어요.";
const EDITOR_MENU_ID: &str = "attachment-editor-menu";

#[derive(Clone, Copy, PartialEq)]
struct Revision {
    viewer: u64,
    draft: u64,
}

#[derive(Clone, PartialEq)]
pub(super) struct Invocation {
    action: AttachmentAction,
    account_id: String,
    draft: DraftState,
    pub(super) session: uuid::Uuid,
    revision: Revision,
}

struct Catalog {
    viewer: u64,
    extensions: u64,
    actions: Option<Vec<AttachmentAction>>,
}

#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Approval {
    Refreshing,
    Failed,
    Revoked,
    Approved,
}

impl Catalog {
    fn current(&self, viewer: u64, extensions: u64) -> bool {
        self.viewer == viewer && self.extensions == extensions
    }

    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    fn approval(&self, viewer: u64, extensions: u64, action: &AttachmentAction) -> Approval {
        if !self.current(viewer, extensions) {
            return Approval::Refreshing;
        }
        match &self.actions {
            None => Approval::Failed,
            Some(actions) if actions.contains(action) => Approval::Approved,
            Some(_) => Approval::Revoked,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct AttachmentActions {
    pub(super) active: Signal<Option<Invocation>>,
    pub(super) cancel: Callback<()>,
    catalog: Resource<Catalog>,
    open: Callback<AttachmentAction>,
    draft: DraftState,
    modal_open: Option<Signal<bool>>,
    pub(super) invalidate: Callback<()>,
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
impl AttachmentActions {
    fn owns_draft(self, state: AppState, invocation: &Invocation) -> bool {
        self.active.peek().as_ref() == Some(invocation)
            && self.modal_open.is_none_or(|open| *open.peek())
            && self.draft == invocation.draft
            && self.draft.owner.peek().as_ref() == Some(&invocation.account_id)
            && state
                .account
                .peek()
                .as_ref()
                .is_some_and(|account| account.id == invocation.account_id)
            && invocation.revision.viewer == *state.viewer_revision.peek()
            && invocation.revision.draft == *self.draft.generation.peek()
    }

    fn is_current(self, state: AppState, invocation: &Invocation) -> bool {
        self.owns_draft(state, invocation)
            && self.catalog.peek().as_ref().is_some_and(|catalog| {
                catalog.approval(
                    invocation.revision.viewer,
                    *state.extension_revision.peek(),
                    &invocation.action,
                ) == Approval::Approved
            })
    }
}

fn current_revision(state: AppState, draft: DraftState) -> Revision {
    Revision {
        viewer: *state.viewer_revision.peek(),
        draft: *draft.generation.peek(),
    }
}

pub(super) fn use_attachment_actions(
    draft: DraftState,
    modal_open: Option<Signal<bool>>,
    error: Signal<Option<String>>,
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
            let actions = if ready {
                crate::api::extensions::attachment_actions().await.ok()
            } else {
                None
            };
            Catalog {
                viewer,
                extensions,
                actions,
            }
        }
    });

    let mut report = error;
    let open = use_callback(move |action: AttachmentAction| {
        let owner = draft.owner.peek();
        let Some(account_id) = owner.as_ref().filter(|id| {
            state
                .account
                .peek()
                .as_ref()
                .is_some_and(|account| &account.id == *id)
        }) else {
            return;
        };
        if active.peek().is_some() || !action.is_supported() {
            return;
        }
        if draft.files.peek().len() >= MAX_ATTACHMENTS {
            report.set(Some(attachment_limit_error()));
            return;
        }
        report.set(None);
        active.set(Some(Invocation {
            action,
            account_id: account_id.clone(),
            draft,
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
        let viewer = (state.viewer_revision)();
        let generation = (draft.generation)();
        let shown = modal_open.is_none_or(|open| open());
        let stale = active.read().as_ref().is_some_and(|opened| {
            !shown
                || opened.draft != draft
                || opened.revision.viewer != viewer
                || opened.revision.draft != generation
        });
        if stale {
            cancel.call(());
        }
    });
    AttachmentActions {
        active,
        cancel,
        catalog,
        open,
        draft,
        modal_open,
        invalidate,
    }
}

#[component]
pub(super) fn AttachmentActionButtons(actions: AttachmentActions, disabled: bool) -> Element {
    let state = use_context::<AppState>();
    let catalog = actions.catalog.read();
    let Some(entries) = catalog
        .as_ref()
        .filter(|catalog| catalog.current((state.viewer_revision)(), (state.extension_revision)()))
        .and_then(|catalog| catalog.actions.as_ref())
    else {
        return rsx! {};
    };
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
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    return rsx! { broker::Frame { actions, invocation } };

    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    rsx! {
        Workbench {
            actions,
            title: invocation.action.label,
            destination: invocation.action.url,
            status: UNAVAILABLE.to_owned(),
            controls: EditorControls::default(),
            children: rsx! {},
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct EditorControls {
    complete: bool,
    download: bool,
    png_download: bool,
    png_copy: bool,
    recovery: bool,
    send: Option<Callback<EditorCommand>>,
    blocked: bool,
    can_attach: bool,
    retry: bool,
    attached: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum EditorCommand {
    Complete,
    Download,
    PngDownload,
    PngCopy,
}

#[component]
fn Workbench(
    actions: AttachmentActions,
    title: String,
    destination: String,
    status: String,
    controls: EditorControls,
    children: Element,
) -> Element {
    let mut discarding = use_signal(|| false);
    let mut close_button = use_signal(|| None::<std::rc::Rc<MountedData>>);
    use_effect(move || {
        if !discarding() {
            if let Some(button) = close_button.read().clone() {
                spawn(async move {
                    let _ = button.set_focus(true).await;
                });
            }
        }
    });
    let confirming = discarding() && !controls.attached;
    rsx! {
        section { class: "attachment-editor",
            header { inert: confirming.then_some(""),
                div { class: "attachment-editor-name",
                    DialogTitle { class: "composer-title", "{title}" }
                    p { class: "attachment-editor-status", role: "status", title: "{status}", "{status}" }
                }
                button { class: "button attachment-editor-more", r#type: "button",
                    "popovertarget": EDITOR_MENU_ID, "더 보기"
                }
                div { class: "attachment-editor-menu", id: EDITOR_MENU_ID, popover: "auto",
                    p { class: "attachment-editor-destination", "편집기: {destination}" }
                    p { class: "attachment-editor-menu-status", "{status}" }
                    if let Some(send) = controls.send {
                        if controls.download {
                            button { class: "button", r#type: "button", "data-attachment-editor-download": "",
                                "popovertarget": EDITOR_MENU_ID, "popovertargetaction": "hide",
                                disabled: controls.blocked, onclick: move |_| send.call(EditorCommand::Download), "작업 파일"
                            }
                        }
                        if controls.png_download {
                            button { class: "button", r#type: "button", "data-attachment-editor-png-download": "",
                                "popovertarget": EDITOR_MENU_ID, "popovertargetaction": "hide",
                                disabled: controls.blocked, onclick: move |_| send.call(EditorCommand::PngDownload), "PNG 다운로드"
                            }
                        }
                        if controls.png_copy {
                            button { class: "button", r#type: "button", "data-attachment-editor-png-copy": "",
                                "popovertarget": EDITOR_MENU_ID, "popovertargetaction": "hide",
                                disabled: controls.blocked, onclick: move |_| send.call(EditorCommand::PngCopy), "PNG 복사"
                            }
                        }
                    }
                }
                if controls.retry {
                    button { class: "button", r#type: "button",
                        onclick: move |_| {
                            let mut catalog = actions.catalog;
                            catalog.restart();
                        },
                        "다시 확인"
                    }
                }
                if let Some(send) = controls.send {
                    if controls.complete {
                        button { class: "button button-primary", r#type: "button", "data-attachment-editor-complete": "",
                            tabindex: confirming.then_some("-1"),
                            disabled: !controls.can_attach, onclick: move |_| send.call(EditorCommand::Complete), "완료"
                        }
                    }
                }
                button { class: "button", r#type: "button", "data-attachment-editor-cancel": "",
                    disabled: controls.attached,
                    tabindex: confirming.then_some("-1"),
                    onmounted: move |event| close_button.set(Some(event.data())),
                    onclick: move |_| discarding.set(true), X {} "닫기"
                }
            }
            div { class: "attachment-editor-stage", inert: confirming.then_some(""), {children} }
            if confirming {
                div { class: "attachment-editor-discard",
                    onkeydown: move |event: KeyboardEvent| {
                        if event.key() == Key::Escape {
                            event.stop_propagation();
                            discarding.set(false);
                        }
                    },
                    div { class: "attachment-editor-discard-panel", role: "alertdialog",
                        aria_modal: "true", aria_label: "그림 편집기를 닫을까요?",
                        p { if controls.recovery {
                            "지금 닫으면 그림은 첨부되지 않아요. 이 브라우저에서 같은 계정으로 다시 열면 편집기가 마지막으로 저장한 작업을 이어갈 수 있어요."
                        } else {
                            "지금 닫으면 그림은 첨부되지 않아요. 자동 복구를 사용할 수 없으니 필요한 작업 파일을 먼저 저장해 주세요."
                        } }
                        div { class: "attachment-editor-discard-actions",
                            button { class: "button button-primary", r#type: "button",
                                onmounted: move |event| {
                                    spawn(async move { let _ = event.data().set_focus(true).await; });
                                },
                                onclick: move |_| discarding.set(false), "계속 편집"
                            }
                            button { class: "button", r#type: "button", "data-attachment-editor-discard": "",
                                onclick: move |_| actions.cancel.call(()), "첨부하지 않고 닫기"
                            }
                        }
                    }
                }
            }
        }
    }
}

fn attachment_limit_error() -> String {
    format!("파일은 한 글에 {MAX_ATTACHMENTS}개까지 첨부할 수 있어요.")
}

#[cfg(test)]
#[test]
fn editor_reconnect_requires_the_same_action_in_the_refreshed_catalog() {
    let action = AttachmentAction {
        id: "org.example.draw".into(),
        url: "https://draw.example.org/".into(),
        protocol: "attachment-editor/v1".into(),
        label: "그리기".into(),
        icon: "pencil".into(),
    };
    let mut catalog = Catalog {
        viewer: 1,
        extensions: 3,
        actions: Some(vec![action.clone()]),
    };
    assert_eq!(catalog.approval(1, 4, &action), Approval::Refreshing);
    catalog.extensions = 4;
    assert_eq!(catalog.approval(1, 4, &action), Approval::Approved);
    assert_eq!(catalog.approval(2, 4, &action), Approval::Refreshing);

    catalog.actions = None;
    assert_eq!(catalog.approval(1, 4, &action), Approval::Failed);
    catalog.actions = Some(Vec::new());
    assert_eq!(catalog.approval(1, 4, &action), Approval::Revoked);
    catalog.actions = Some(vec![AttachmentAction {
        url: "https://replacement.example.org/".into(),
        ..action.clone()
    }]);
    assert_eq!(catalog.approval(1, 4, &action), Approval::Revoked);
}
