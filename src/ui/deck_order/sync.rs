use super::{controls::WidgetDrafts, DeckChange, Viewer};
use crate::{api, models::deck::SavedDeck, ui::i18n::Message};
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct DeckSync {
    pub saved: Signal<Option<SavedDeck>>,
    phase: Signal<Phase>,
    pub focus: Signal<Option<String>>,
    pub widget_drafts: WidgetDrafts,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Reading,
    Saving,
    LoadFailed,
    RefreshFailed(Pending),
    Retryable {
        change: DeckChange,
        conflict: bool,
    },
    Stale {
        widget: Option<String>,
    },
}

#[derive(Clone)]
struct Pending {
    change: DeckChange,
    expected: i64,
    layout: crate::models::deck::DeckLayout,
    conflict: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DeckAccess {
    Hidden,
    Browse,
    Layout,
}

pub(super) fn use_deck_sync(
    viewer: Viewer,
    access: DeckAccess,
) -> (DeckSync, Callback<()>, Callback<DeckChange>) {
    let sync = DeckSync {
        saved: use_signal(|| None),
        phase: use_signal(Phase::default),
        focus: use_signal(|| None),
        widget_drafts: WidgetDrafts::use_drafts(),
    };
    let mut opened_as = use_signal(|| DeckAccess::Hidden);
    let retry_viewer = viewer.clone();
    let retry = use_callback(move |_| {
        opened_as.set(access);
        sync.retry(retry_viewer.clone(), access);
    });
    let submit_viewer = viewer.clone();
    let change = use_callback(move |change| sync.submit(submit_viewer.clone(), change));

    let interactive = viewer.state.interactive;
    use_effect(use_reactive((&access,), move |(access,)| {
        if access == DeckAccess::Hidden {
            opened_as.set(access);
        } else if interactive()
            && *opened_as.peek() != access
            && matches!(*sync.phase.read(), Phase::Idle)
        {
            opened_as.set(access);
            sync.read(viewer.clone(), access);
        }
    }));
    (sync, retry, change)
}

impl DeckSync {
    pub(super) fn editable(self) -> bool {
        matches!(*self.phase.read(), Phase::Idle) && self.saved.read().is_some()
    }

    pub(super) fn failed_to_load(self) -> bool {
        matches!(*self.phase.read(), Phase::LoadFailed)
    }

    pub(super) fn widget_discardable(self) -> bool {
        !matches!(
            *self.phase.read(),
            Phase::Reading | Phase::Saving | Phase::RefreshFailed(_)
        )
    }

    pub(super) fn discard_widget(mut self, id: &str) {
        let pending = match &*self.phase.peek() {
            Phase::Reading | Phase::Saving | Phase::RefreshFailed(_) => return,
            Phase::Retryable { change, .. } => change.widget_target() == Some(id),
            Phase::Stale { widget } => widget.as_deref() == Some(id),
            _ => false,
        };
        self.widget_drafts.remove(id);
        if pending {
            self.phase.set(Phase::Idle);
        }
    }

    fn read(mut self, viewer: Viewer, access: DeckAccess) {
        if !viewer.current() {
            return;
        }
        self.phase.set(Phase::Reading);
        spawn(async move {
            let result = load(&viewer, access).await;
            if !viewer.current() {
                return;
            }
            match result {
                Ok(receipt) => {
                    self.widget_drafts.rebase(&receipt.layout);
                    self.saved.set(Some(receipt));
                    self.phase.set(Phase::Idle);
                }
                Err(_) => self.phase.set(Phase::LoadFailed),
            }
        });
    }

    pub(super) fn submit(self, viewer: Viewer, change: DeckChange) {
        if matches!(*self.phase.peek(), Phase::Idle) {
            self.write(viewer, change);
        }
    }

    fn write(mut self, viewer: Viewer, change: DeckChange) {
        if !viewer.current() {
            return;
        }
        let proposal = {
            let receipt = self.saved.peek();
            receipt.as_ref().and_then(|receipt| {
                change
                    .apply(&receipt.layout)
                    .map(|layout| (receipt.revision, layout))
            })
        };
        let Some((expected, layout)) = proposal else {
            self.phase.set(Phase::Stale {
                widget: change.widget_target().map(str::to_owned),
            });
            return;
        };

        self.phase.set(Phase::Saving);
        spawn(async move {
            let result = api::settings::save_deck_layout(
                viewer.account.to_string(),
                expected,
                layout.clone(),
            )
            .await;
            if !viewer.current() {
                return;
            }
            match result {
                Ok(receipt) => self.finish(receipt, change),
                Err(error) => {
                    let conflict = matches!(error, ServerFnError::ServerError { code: 409, .. });
                    self.refresh(
                        viewer,
                        Pending {
                            change,
                            expected,
                            layout,
                            conflict,
                        },
                    )
                    .await;
                }
            }
        });
    }

    fn finish(mut self, receipt: SavedDeck, change: DeckChange) {
        if let Some(id) = change.widget_target() {
            self.widget_drafts.remove(id);
        }
        self.widget_drafts.rebase(&receipt.layout);
        self.focus.set(Some(change.focus_target(&receipt.layout)));
        self.saved.set(Some(receipt));
        self.phase.set(Phase::Idle);
    }

    async fn refresh(mut self, viewer: Viewer, pending: Pending) {
        let result = api::settings::deck_layout(viewer.account.to_string()).await;
        if !viewer.current() {
            return;
        }
        match result {
            Ok(receipt)
                if receipt.layout == pending.layout
                    || pending
                        .change
                        .widget_saved(&pending.layout, &receipt.layout) =>
            {
                self.finish(receipt, pending.change);
            }
            Ok(receipt) => {
                let conflict = pending.conflict || receipt.revision != pending.expected;
                self.widget_drafts.rebase(&receipt.layout);
                self.saved.set(Some(receipt));
                self.phase.set(Phase::Retryable {
                    change: pending.change,
                    conflict,
                });
            }
            Err(_) => self.phase.set(Phase::RefreshFailed(pending)),
        }
    }

    fn retry(mut self, viewer: Viewer, access: DeckAccess) {
        let phase = self.phase.peek();
        match &*phase {
            Phase::LoadFailed => {
                drop(phase);
                self.read(viewer, access);
            }
            Phase::RefreshFailed(pending) => {
                let pending = pending.clone();
                drop(phase);
                self.phase.set(Phase::Reading);
                spawn(self.refresh(viewer, pending));
            }
            Phase::Retryable { change, .. } => {
                let change = change.clone();
                drop(phase);
                self.write(viewer, change);
            }
            _ => {}
        }
    }
}

#[component]
pub(super) fn SyncNotice(sync: DeckSync, retry: Callback<()>) -> Element {
    let (message, retry_label, dismiss) = match &*sync.phase.read() {
        Phase::Idle => return VNode::empty(),
        Phase::Reading if sync.saved.read().is_none() => return VNode::empty(),
        Phase::Reading => (Message::DeckLoading, None, None),
        Phase::Saving => (Message::DeckSaving, None, None),
        Phase::LoadFailed => (Message::DeckLoadError, Some(Message::DeckRetry), None),
        Phase::RefreshFailed(_) => (
            Message::DeckConflictLoadError,
            Some(Message::DeckRetry),
            None,
        ),
        Phase::Retryable { conflict, change } => (
            if *conflict {
                Message::DeckConflict
            } else {
                Message::DeckSaveError
            },
            Some(Message::DeckRetryEdit),
            Some(if change.widget_target().is_some() {
                Message::DeckWidgetBackToEdit
            } else {
                Message::DeckDismiss
            }),
        ),
        Phase::Stale { widget } => (
            Message::DeckStaleEdit,
            None,
            Some(if widget.is_some() {
                Message::DeckWidgetBackToEdit
            } else {
                Message::DeckDismiss
            }),
        ),
    };
    let announcement = if retry_label.is_some() || dismiss.is_some() {
        "alert"
    } else {
        "status"
    };
    let mut phase = sync.phase;
    rsx! {
        div { class: "deck-sync", role: announcement,
            span { {message.text()} }
            if let Some(label) = retry_label {
                button { r#type: "button", class: "button button-small", onclick: move |_| retry.call(()), {label.text()} }
            }
            if let Some(label) = dismiss {
                button { r#type: "button", class: "button button-small", onclick: move |_| phase.set(Phase::Idle), {label.text()} }
            }
        }
    }
}

async fn load(viewer: &Viewer, access: DeckAccess) -> Result<SavedDeck, ServerFnError> {
    let receipt = api::settings::deck_layout(viewer.account.to_string()).await?;
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    if access == DeckAccess::Layout && receipt.revision == 0 && viewer.current() {
        let Some((storage, key, layout)) = legacy_for(&viewer.account, &receipt.layout) else {
            return Ok(receipt);
        };

        return match api::settings::save_deck_layout(
            viewer.account.to_string(),
            receipt.revision,
            layout,
        )
        .await
        {
            Ok(saved) => {
                let _ = storage.remove_item(&key);
                Ok(saved)
            }
            Err(ServerFnError::ServerError { code: 409, .. }) => {
                api::settings::deck_layout(viewer.account.to_string()).await
            }
            Err(error) => Err(error),
        };
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let _ = access;
    Ok(receipt)
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn legacy_for(
    account: &str,
    default: &crate::models::deck::DeckLayout,
) -> Option<(web_sys::Storage, String, crate::models::deck::DeckLayout)> {
    let storage = web_sys::window()?.local_storage().ok()??;
    let key = format!("nyatilake:deck:{account}");
    let value = storage.get_item(&key).ok()??;
    let layout = legacy_layout(&value, default.clone())?;
    Some((storage, key, layout))
}

#[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
fn legacy_layout(
    value: &str,
    mut default: crate::models::deck::DeckLayout,
) -> Option<crate::models::deck::DeckLayout> {
    let mut keys = value.split(',');
    for index in 0..default.stacks.len() {
        let key = keys.next()?;
        let offset = default.stacks[index..]
            .iter()
            .position(|stack| stack[0].id == key)?;
        default.stacks[index..=index + offset].rotate_right(1);
    }
    keys.next().is_none().then_some(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_unambiguous_device_order_can_be_imported() {
        let deck = legacy_layout("social,local,notifications,home", Default::default()).unwrap();
        let ids: Vec<_> = deck
            .stacks
            .iter()
            .map(|stack| stack[0].id.as_str())
            .collect();
        assert_eq!(ids, ["social", "local", "notifications", "home"]);
        for invalid in [
            "home,local,social,home",
            "home,local,social",
            "home,local,social,notifications,home",
        ] {
            assert!(legacy_layout(invalid, Default::default()).is_none());
        }
    }
}
