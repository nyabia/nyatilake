use dioxus::fullstack::ServerEvents;
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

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

#[get("/api/stream")]
pub async fn stream_updates() -> Result<ServerEvents<LiveEvent>, ServerFnError> {
    crate::server::events::stream().await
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
