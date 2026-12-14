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
    let src = try_use_context::<Signal<Option<Result<SiteInfo, ServerFnError>>>>()
        .and_then(|site| configured(&site.read()).map(str::to_owned));
    let fallback = fallback
        .unwrap_or_else(|| rsx! { img { class, src: BUILTIN, alt: "", aria_hidden: "true" } });
    rsx! { SiteIconImage { class, src, fallback } }
}

#[component]
pub(super) fn SiteIconImage(
    class: &'static str,
    src: Option<String>,
    fallback: Element,
) -> Element {
    let mut failed = use_signal(|| None::<String>);
    let Some(src) = src.filter(|url| failed.read().as_ref() != Some(url)) else {
        return fallback;
    };
    rsx! {
        img { class, src: src.clone(), alt: "", aria_hidden: "true", referrerpolicy: "no-referrer",
            onmounted: move |event| {
                if let Some(src) = super::failed_image_src(event) { failed.set(Some(src)); }
            },
            onerror: move |_| failed.set(Some(src.clone()))
        }
    }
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
