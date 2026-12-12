mod fragments;
pub(super) use fragments::rewrite;

#[cfg(any(feature = "server", all(feature = "web", target_arch = "wasm32")))]
mod catalog;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
use catalog::active_display;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod browser;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(crate) use browser::invalidate;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) use browser::{use_avatar_decorations, use_ears, use_text, Session};

type Properties = std::collections::BTreeMap<String, serde_json::Value>;

use crate::extensions::WebDescriptor;
use dioxus::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct AvatarCatalog(pub(super) Resource<Vec<WebDescriptor>>);

pub(super) async fn initial_avatar_catalog() -> Vec<WebDescriptor> {
    #[cfg(any(feature = "server", all(feature = "web", target_arch = "wasm32")))]
    {
        catalog::active_display()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| entry.avatar_ears || entry.avatar_decorations)
            .map(|mut entry| {
                entry.module_url = None;
                entry
            })
            .collect()
    }
    #[cfg(not(any(feature = "server", all(feature = "web", target_arch = "wasm32"))))]
    Vec::new()
}

fn initial_decorations() -> bool {
    try_consume_context::<AvatarCatalog>().is_some_and(|catalog| {
        catalog
            .0
            .read()
            .as_ref()
            .is_some_and(|entries| entries.iter().any(|entry| entry.avatar_decorations))
    })
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
pub(super) fn use_avatar_decorations(eligible: bool) -> bool {
    eligible && initial_decorations()
}

fn initial_ears(props: &Properties) -> bool {
    try_consume_context::<AvatarCatalog>().is_some_and(|catalog| {
        catalog
            .0
            .read()
            .as_ref()
            .is_some_and(|entries| entries.iter().any(|entry| entry.decorates_avatar(props)))
    })
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
pub(super) fn use_ears(props: &Properties) -> bool {
    !props.is_empty() && initial_ears(props)
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
pub(super) fn use_text(
    _: &str,
    _: bool,
    _: &Properties,
    _: impl FnOnce() -> Vec<String>,
) -> Option<Vec<String>> {
    None
}
