use super::{
    composer::publishing::{PublicationOrigin, TransferStatus},
    deck_order::{use_single_column, DeckWorkspace, MobileWorkspace},
    feed::{FeedColumn, NotificationsColumn},
    i18n::Message,
    note_navigation::{Column, NotePlacement, Workspace},
    profile_header::{ProfileHeader, ProfileLookupError},
    public_note::PublicNoteCard,
    shared::*,
    AppState, Route,
};
use crate::{
    api,
    models::{
        feed::{FeedKind, FeedPage},
        note_id::note_db_id,
        site::ShareMetadata,
    },
};
use dioxus::prelude::Link;
use dioxus::prelude::*;
use lucide_dioxus::*;
use std::rc::Rc;

pub(super) mod auth;
pub(super) mod public;
mod signup_captcha;
pub(super) mod timeline;

pub(super) fn commit_api_error(error: &ServerFnError) {
    #[cfg(feature = "server")]
    dioxus::fullstack::FullstackContext::commit_error_status(error.clone());
    #[cfg(not(feature = "server"))]
    let _ = error;
}
