use super::super::*;

pub(crate) const LIVE_RECONNECTING: &str = "다시 연결 중";

#[component]
pub(super) fn LiveUpdates(account_id: String) -> Element {
    let state = use_context::<AppState>();

    use_future(move || {
        let account_id = account_id.clone();
        async move {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            watch_live_updates(state, account_id).await;
            #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
            let _ = (state, account_id);
        }
    });
    rsx! {}
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
async fn watch_live_updates(mut state: AppState, account_id: String) {
    use crate::live::until_network_changes;

    state.live.set("연결 중".into());
    let mut attempts = 0_u32;
    while state
        .account
        .peek()
        .as_ref()
        .is_some_and(|account| account.id == account_id)
    {
        let connection = receive_live_updates(state, &account_id, &mut attempts);
        if let Some(std::ops::ControlFlow::Break(())) = until_network_changes(connection).await {
            return;
        }

        state.live.set(LIVE_RECONNECTING.into());
        attempts = attempts.saturating_add(1);
        let delay = (1_000_u32.saturating_mul(2_u32.pow(attempts.min(4)))).min(20_000);
        let _ = until_network_changes(gloo_timers::future::TimeoutFuture::new(delay)).await;
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
async fn receive_live_updates(
    mut state: AppState,
    account_id: &str,
    attempts: &mut u32,
) -> std::ops::ControlFlow<()> {
    use std::ops::ControlFlow::{Break, Continue};

    let viewer_revision = *state.viewer_revision.peek();
    let mut events = match crate::live::stream_updates().await {
        Ok(events) => events,
        Err(error) if state.expire_session(viewer_revision, &error) => return Break(()),
        Err(_) => return Continue(()),
    };

    let mut revision = None;
    'stream: while let Some(Ok(event)) = crate::live::receive_update(&mut events).await {
        if viewer_revision != *state.viewer_revision.peek() {
            break;
        }
        if event.kind == "connected" {
            state.live.set("실시간 연결됨".into());
            *attempts = 0;
        }
        if !event.changed_since(&mut revision) {
            continue;
        }

        if event.extensions || event.reset {
            cat_display::invalidate();
            state.extension_revision += 1;
        }
        if event.reset {
            state.changed_notes.write().clear();
            state.incoming += 1;
        }
        if event.follow_requests {
            state.follow_requests_incoming += 1;
        }
        if event.profile_pins {
            state.profile_pins_revision += 1;
        }
        if event.home {
            state.home_incoming += 1;
        }
        if event.local {
            state.local_incoming += 1;
        }
        if event.global {
            state.global_incoming += 1;
        }
        if event.notifications || event.reset || !event.deleted_ids.is_empty() {
            state.notifications_incoming += 1;
        }
        if event.invalidates_bookmarks() {
            state.bookmark_revision += 1;
        }

        state.notes_deleted(event.deleted_ids);

        let batches = note_lookup_batches(event.note_ids, &state.visible_notes.peek());
        for ids in batches {
            match api::notes::lookup_notes(ids).await {
                Ok(notes) if viewer_revision == *state.viewer_revision.peek() => {
                    for note in notes {
                        state.note_changed(note);
                    }
                }
                // Reconnect performs a full synchronization after a failed targeted read.
                _ => break 'stream,
            }
        }

        if event.account || event.reset {
            let settings_epochs = state.settings_epochs();
            match api::settings::preferences().await {
                Ok(settings)
                    if settings.account.id == account_id
                        && viewer_revision == *state.viewer_revision.peek() =>
                {
                    state.apply_settings(settings, settings_epochs);
                }
                Err(error) if state.expire_session(viewer_revision, &error) => return Break(()),
                _ => break,
            }
        }
    }
    Continue(())
}

#[cfg(any(
    all(test, feature = "server"),
    all(feature = "web", target_arch = "wasm32")
))]
fn note_lookup_batches(
    mut ids: Vec<String>,
    visible: &HashMap<String, usize>,
) -> impl Iterator<Item = Vec<String>> + use<> {
    use crate::models::note::MAX_NOTE_LOOKUP_IDS;

    ids.retain(|id| visible.contains_key(id));
    // Keep the event's allocation in the usual single-request case.
    std::iter::from_fn(move || {
        if ids.is_empty() {
            return None;
        }
        let mut batch = std::mem::take(&mut ids);
        if batch.len() > MAX_NOTE_LOOKUP_IDS {
            ids = batch.split_off(MAX_NOTE_LOOKUP_IDS);
        }
        Some(batch)
    })
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;
    use crate::models::note::MAX_NOTE_LOOKUP_IDS;

    #[test]
    fn live_note_lookup_batches_preserve_later_visible_ids() {
        // A burst of 128 reply edits can carry both the reply and parent IDs.
        let ids: Vec<_> = (0..256).map(|index| format!("note-{index:03}")).collect();
        let visible: HashMap<_, _> = ids
            .iter()
            .enumerate()
            .filter(|(index, _)| index % 8 != 0)
            .map(|(_, id)| (id.clone(), 1))
            .collect();
        let expected: Vec<_> = ids
            .iter()
            .filter(|id| visible.contains_key(*id))
            .cloned()
            .collect();
        let batches: Vec<_> = note_lookup_batches(ids, &visible).collect();

        assert!(batches
            .iter()
            .all(|batch| batch.len() <= MAX_NOTE_LOOKUP_IDS));
        assert_eq!(batches.into_iter().flatten().collect::<Vec<_>>(), expected);
    }
}
