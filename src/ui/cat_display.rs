mod fragments;
pub(super) use fragments::rewrite;

#[cfg(any(feature = "server", all(feature = "web", target_arch = "wasm32")))]
mod catalog;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
use catalog::active_display;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod browser;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) use browser::{use_ears, use_text, Session};
#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(crate) use browser::invalidate;

type Properties = std::collections::BTreeMap<String, serde_json::Value>;

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
pub(super) fn use_ears(large: bool, _: &Properties, initial: bool) -> bool {
    large && initial
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
pub(super) fn use_text(
    _: Option<&str>,
    _: &Properties,
    _: impl FnOnce() -> Vec<String>,
) -> Option<Vec<String>> {
    None
}
