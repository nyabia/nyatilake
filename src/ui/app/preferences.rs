use super::super::AppState;
use crate::{
    api,
    models::preferences::{DisplayMode, ViewerSettings},
};
use dioxus::prelude::*;
use std::future::Future;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct WriteState {
    generation: u64,
    pending: bool,
}

impl WriteState {
    fn start(&mut self) -> Option<u64> {
        if self.pending {
            return None;
        }
        self.generation += 1;
        self.pending = true;
        Some(self.generation)
    }

    fn finish(&mut self, generation: u64) -> bool {
        if self.generation != generation {
            return false;
        }
        self.invalidate();
        true
    }

    fn invalidate(&mut self) {
        self.generation += 1;
        self.pending = false;
    }

    fn accepts_read(self, generation: u64) -> bool {
        !self.pending && self.generation == generation
    }
}

/// A background read started before or during a save cannot replace its result.
#[derive(Clone, Copy)]
pub(in crate::ui) struct PreferenceWrite(Signal<WriteState>);

impl PreferenceWrite {
    pub(in crate::ui) fn new() -> Self {
        Self(Signal::new(WriteState::default()))
    }

    pub(in crate::ui) fn pending(self) -> bool {
        self.0.read().pending
    }

    fn generation(self) -> u64 {
        self.0.peek().generation
    }

    fn accepts_read(self, generation: u64) -> bool {
        self.0.peek().accepts_read(generation)
    }

    pub(in crate::ui) fn save<T: 'static>(
        mut self,
        request: impl Future<Output = Result<T, ServerFnError>> + 'static,
        complete: impl FnOnce(Result<T, ServerFnError>) + 'static,
    ) {
        let Some(generation) = self.0.write().start() else {
            return;
        };
        dioxus::core::spawn_forever(async move {
            if self.generation() != generation {
                return;
            }
            let result = request.await;
            if self.0.write().finish(generation) {
                complete(result);
            }
        });
    }
}

pub(in crate::ui) struct SettingsEpochs {
    mode: u64,
    appearance: u64,
    default_visibility: u64,
    mobile_primary_feed: u64,
    follow_locked: u64,
}

impl AppState {
    pub(in crate::ui) fn reset_preferences(mut self) {
        for mut write in [
            self.mode_write,
            self.appearance_write,
            self.mobile_primary_feed_write,
            self.default_visibility_write,
            self.follow_locked_write,
        ] {
            write.0.write().invalidate();
        }
        self.mode.set(DisplayMode::Single);
        self.federation_enabled.set(false);
        self.follow_locked.set(false);
        self.mobile_primary_feed.set(Default::default());
        self.default_visibility.set(None);
        self.default_visibility_ready.set(false);
        self.appearance.set(Default::default());
    }

    pub(in crate::ui) fn settings_epochs(self) -> SettingsEpochs {
        SettingsEpochs {
            mode: self.mode_write.generation(),
            appearance: self.appearance_write.generation(),
            default_visibility: self.default_visibility_write.generation(),
            mobile_primary_feed: self.mobile_primary_feed_write.generation(),
            follow_locked: self.follow_locked_write.generation(),
        }
    }

    pub(in crate::ui) fn apply_privacy(
        mut self,
        settings: &ViewerSettings,
        epochs: &SettingsEpochs,
    ) {
        if self.follow_locked_write.accepts_read(epochs.follow_locked)
            && *self.follow_locked.peek() != settings.follow_locked
        {
            self.follow_locked.set(settings.follow_locked);
        }
        if self
            .default_visibility_write
            .accepts_read(epochs.default_visibility)
        {
            self.set_default_visibility(settings.default_visibility);
        }
    }

    pub(in crate::ui) fn apply_settings(
        mut self,
        settings: ViewerSettings,
        epochs: SettingsEpochs,
    ) {
        self.apply_privacy(&settings, &epochs);
        self.set_account(Some(settings.account));
        if *self.federation_enabled.peek() != settings.federation_enabled {
            self.federation_enabled.set(settings.federation_enabled);
        }
        if self.mode_write.accepts_read(epochs.mode) && *self.mode.peek() != settings.display_mode {
            self.mode.set(settings.display_mode);
        }
        if self.appearance_write.accepts_read(epochs.appearance)
            && *self.appearance.peek() != settings.appearance
        {
            self.appearance.set(settings.appearance);
        }
        if self.notices.peek().dismissed & settings.dismissed_notices != settings.dismissed_notices
        {
            self.notices.write().dismissed |= settings.dismissed_notices;
        }
        if *self.max_upload_bytes.peek() != settings.max_upload_bytes {
            self.max_upload_bytes.set(settings.max_upload_bytes);
        }
        if self
            .mobile_primary_feed_write
            .accepts_read(epochs.mobile_primary_feed)
            && *self.mobile_primary_feed.peek() != settings.mobile_primary_feed
        {
            self.mobile_primary_feed.set(settings.mobile_primary_feed);
        }
    }

    pub(in crate::ui) fn save_display_mode(
        mut self,
        mode: DisplayMode,
        complete: impl FnOnce(Result<(), ServerFnError>) + 'static,
    ) {
        let previous = *self.mode.peek();
        if previous == mode || self.mode_write.pending() {
            return;
        }
        let Some(owner) = self.account.peek().as_ref().map(|a| a.id.clone()) else {
            return;
        };
        self.mode.set(mode);
        self.mode_write.save(
            api::settings::update_display_settings(mode, Some(owner)),
            move |result| {
                if result.is_err() {
                    self.mode.set(previous);
                }
                complete(result.map(|_| ()));
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::WriteState;

    #[test]
    fn background_reads_cannot_undo_a_local_choice() {
        let mut state = WriteState::default();
        let before = state.generation;
        let save = state.start().unwrap();
        let during = state.generation;

        assert!(!state.accepts_read(before));
        assert!(!state.accepts_read(during));
        assert!(state.start().is_none());
        assert!(state.finish(save));
        assert!(!state.accepts_read(before));
        assert!(!state.accepts_read(during));
        assert!(state.accepts_read(state.generation));
    }

    #[test]
    fn late_completion_cannot_unlock_another_sessions_save() {
        let mut state = WriteState::default();
        let first = state.start().unwrap();
        state.invalidate();
        let second = state.start().unwrap();
        assert!(!state.finish(first));
        assert!(state.pending);
        assert!(state.finish(second));
        assert!(!state.pending);
    }
}
