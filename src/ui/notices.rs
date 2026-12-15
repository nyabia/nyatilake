use super::{i18n::Message, AppState};
use crate::{api, models::preferences::Notice};
use dioxus::prelude::*;
use lucide_dioxus::X;

#[derive(Default, Clone, Copy)]
pub(super) struct NoticeState {
    pub(super) dismissed: i16,
    saving: i16,
    failed: i16,
}

impl NoticeState {
    pub(super) fn new(dismissed: i16) -> Self {
        Self {
            dismissed,
            ..Self::default()
        }
    }
}

impl AppState {
    pub(super) fn shows_notice(self, notice: Notice) -> bool {
        self.notices.read().dismissed & notice.bit() == 0
    }

    fn dismiss_notice(mut self, notice: Notice) {
        let Some(owner) = self
            .account
            .peek()
            .as_ref()
            .map(|account| account.id.clone())
        else {
            return;
        };
        let bit = notice.bit();
        {
            let mut notices = self.notices.write();
            if (notices.saving | notices.dismissed) & bit != 0 {
                return;
            }
            notices.saving |= bit;
            notices.failed &= !bit;
        }
        dioxus::core::spawn_forever(async move {
            let result = api::settings::dismiss_notice(owner.clone(), notice).await;
            if self
                .account
                .peek()
                .as_ref()
                .is_none_or(|viewer| viewer.id != owner)
            {
                return;
            }
            let mut notices = self.notices.write();
            notices.saving &= !bit;
            match result {
                Ok(saved) => notices.dismissed |= saved,
                Err(_) => notices.failed |= bit,
            }
        });
    }
}

#[component]
pub(super) fn AccountNotice(
    notice: Notice,
    class: &'static str,
    id: Option<&'static str>,
    children: Element,
) -> Element {
    let state = use_context::<AppState>();
    let flags = (state.notices)();
    if flags.dismissed & notice.bit() != 0 {
        return rsx! {};
    }
    rsx! {
        NoticeBox {
            class, id, saving: flags.saving & notice.bit() != 0, failed: flags.failed & notice.bit() != 0,
            on_close: move |_| state.dismiss_notice(notice),
            {children}
        }
    }
}

#[component]
pub(super) fn NoticeBox(
    class: &'static str,
    id: Option<&'static str>,
    saving: bool,
    failed: bool,
    on_close: EventHandler<()>,
    children: Element,
) -> Element {
    rsx! {
        div { class: "dismissible-notice {class}",
            div { id, role: "status",
                {children}
                if failed { p { role: "alert", {Message::NoticeSaveFailed.text()} } }
            }
            button { class: "icon-button", r#type: "button", disabled: saving,
                title: Message::NoticeClose.text(), aria_label: Message::NoticeClose.text(),
                onclick: move |_| on_close.call(()), X {}
            }
        }
    }
}
