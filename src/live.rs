#[cfg(feature = "server")]
use crate::server::auth::request::Member;
use dioxus::fullstack::ServerEvents;
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(all(feature = "web", target_arch = "wasm32"))]
use std::future::Future;

#[cfg(any(feature = "server", all(feature = "web", target_arch = "wasm32")))]
pub(crate) const HEARTBEAT_MILLIS: u32 = 30_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LiveEvent {
    pub kind: String,
    pub revision: u64,
    pub home: bool,
    pub local: bool,
    #[serde(default)]
    pub global: bool,
    pub notifications: bool,
    #[serde(default)]
    pub bookmarks: bool,
    #[serde(default)]
    pub profile_pins: bool,
    #[serde(default)]
    pub follow_requests: bool,
    pub account: bool,
    #[serde(default)]
    pub extensions: bool,
    pub reset: bool,
    pub note_ids: Vec<String>,
    pub deleted_ids: Vec<String>,
}

impl LiveEvent {
    #[cfg(any(
        all(test, feature = "server"),
        all(feature = "web", target_arch = "wasm32")
    ))]
    pub(crate) fn invalidates_bookmarks(&self) -> bool {
        self.bookmarks || self.reset || !self.deleted_ids.is_empty()
    }

    #[cfg(any(feature = "web", test))]
    pub fn changed_since(&self, previous: &mut Option<u64>) -> bool {
        match self.kind.as_str() {
            // Every connection closes the gap between the last read and subscription,
            // including reconnects where the last retained revision did not change.
            "connected" => {
                *previous = Some(self.revision);
                true
            }
            "changed" => {
                let changed = previous.replace(self.revision) != Some(self.revision);
                self.reset || changed
            }
            _ => false,
        }
    }
}

#[get("/api/stream", member: Member)]
pub async fn stream_updates() -> Result<ServerEvents<LiveEvent>, ServerFnError> {
    crate::server::events::stream(member).await
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(crate) async fn receive_update(
    events: &mut ServerEvents<LiveEvent>,
) -> Option<Result<LiveEvent, ServerFnError>> {
    use futures_util::future::{select, Either};

    let next = events.recv();
    futures_util::pin_mut!(next);
    match select(
        next,
        gloo_timers::future::TimeoutFuture::new(2 * HEARTBEAT_MILLIS + 5_000),
    )
    .await
    {
        Either::Left((event, _)) => event,
        Either::Right(_) => None,
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(crate) async fn until_network_changes<T>(work: impl Future<Output = T>) -> Option<T> {
    use futures_util::future::{AbortHandle, Abortable};
    use web_sys::wasm_bindgen::{closure::Closure, JsCast};

    struct NetworkListener(web_sys::Window, Closure<dyn FnMut()>);
    impl Drop for NetworkListener {
        fn drop(&mut self) {
            for event in ["online", "offline"] {
                let _ = self
                    .0
                    .remove_event_listener_with_callback(event, self.1.as_ref().unchecked_ref());
            }
        }
    }

    let (abort, registration) = AbortHandle::new_pair();
    let _listener = web_sys::window().map(|window| {
        let callback = Closure::<dyn FnMut()>::new(move || abort.abort());
        for event in ["online", "offline"] {
            let _ =
                window.add_event_listener_with_callback(event, callback.as_ref().unchecked_ref());
        }
        NetworkListener(window, callback)
    });
    Abortable::new(work, registration).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_syncs_and_heartbeats_do_not_invalidate() {
        let mut previous = None;
        let event = |kind: &str, revision| LiveEvent {
            kind: kind.into(),
            revision,
            ..Default::default()
        };
        assert!(event("connected", 7).changed_since(&mut previous));
        assert!(!event("heartbeat", 7).changed_since(&mut previous));
        assert!(!event("changed", 7).changed_since(&mut previous));
        assert!(event("changed", 8).changed_since(&mut previous));
        assert!(event("connected", 8).changed_since(&mut previous));
    }
}
