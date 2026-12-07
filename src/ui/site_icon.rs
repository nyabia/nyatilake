use super::{shared::use_site_info, PWA};
use crate::models::site::SiteInfo;
use dioxus::prelude::*;

pub(super) const BUILTIN: Asset = asset!("/assets/icon.svg");

pub(super) fn configured(site: &Option<Result<SiteInfo, ServerFnError>>) -> Option<&str> {
    site.as_ref()?.as_ref().ok()?.icon_url.as_deref()
}

/// Decorative local identity. Navigation and brand marks retain their own glyph when unset.
#[component]
pub(crate) fn LocalSiteIcon(class: &'static str, fallback: Option<Element>) -> Element {
    let site = try_use_context::<Signal<Option<Result<SiteInfo, ServerFnError>>>>();
    if let Some(url) = site
        .as_ref()
        .and_then(|s| configured(&s.read()).map(str::to_owned))
    {
        return rsx! { img { class, src: url, alt: "", aria_hidden: "true" } };
    }
    fallback.unwrap_or_else(|| rsx! { img { class, src: BUILTIN, alt: "", aria_hidden: "true" } })
}

fn head_icons(icon: Option<&str>) -> (String, String, &'static str) {
    match icon {
        Some(url) => (url.into(), url.into(), "image/png"),
        None => (
            BUILTIN.to_string(),
            format!("{PWA}/icon-192.png"),
            "image/svg+xml",
        ),
    }
}

#[component]
pub(super) fn SiteHeadIcons() -> Element {
    let site = use_site_info();
    let (favicon, touch, mime) = use_hook(|| head_icons(configured(&site.peek())));
    // document::Link only inserts a head tag on mount. Update those same SSR links
    // on the client, rather than appending competing favicons on each replacement.
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_effect(move || {
        let (favicon, touch, mime) = head_icons(configured(&site.read()));
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        for (id, href) in [("site-favicon", favicon), ("site-touch-icon", touch)] {
            if let Some(link) = doc.get_element_by_id(id) {
                if link.get_attribute("href").as_deref() != Some(&href) {
                    if id == "site-favicon" {
                        let _ = link.set_attribute("type", mime);
                    }
                    let _ = link.set_attribute("href", &href);
                }
            }
        }
    });
    rsx! {
        document::Link { id: "site-touch-icon", rel: "apple-touch-icon", href: touch }
        document::Link { id: "site-favicon", rel: "icon", r#type: mime, href: favicon }
    }
}
