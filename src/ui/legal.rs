use super::{i18n::Message, shared::*, Route};
use crate::{api, models::PolicyKind};
use dioxus::prelude::*;

#[component]
pub(super) fn PolicyLayout() -> Element {
    let site = use_site_info()().and_then(Result::ok).unwrap_or_default();
    let kind = match use_route::<Route>() {
        Route::Rules {} => PolicyKind::Rules,
        Route::Terms {} => PolicyKind::Terms,
        _ => PolicyKind::Privacy,
    };
    rsx! {
        main { class: "legal-main",
            if site.has_rules || site.has_terms || site.has_privacy {
                nav { class: "legal-tabs", aria_label: "서버 안내",
                    if site.has_rules {
                        Link { to: Route::Rules {}, class: if kind == PolicyKind::Rules { "active" } else { "" }, aria_current: (kind == PolicyKind::Rules).then_some("page"), "서버 규칙" }
                    }
                    if site.has_terms {
                        Link { to: Route::Terms {}, class: if kind == PolicyKind::Terms { "active" } else { "" }, aria_current: (kind == PolicyKind::Terms).then_some("page"), "이용약관" }
                    }
                    if site.has_privacy {
                        Link { to: Route::Privacy {}, class: if kind == PolicyKind::Privacy { "active" } else { "" }, aria_current: (kind == PolicyKind::Privacy).then_some("page"), "개인정보처리방침" }
                    }
                }
            }
            SuspenseBoundary { fallback: |_| rsx! { Loading {} }, Outlet::<Route> {} }
        }
    }
}

#[component]
pub fn Terms() -> Element {
    rsx! { PolicyPage { kind: PolicyKind::Terms } }
}

#[component]
pub fn Privacy() -> Element {
    rsx! { PolicyPage { kind: PolicyKind::Privacy } }
}

#[component]
pub fn Rules() -> Element {
    rsx! { PolicyPage { kind: PolicyKind::Rules } }
}

#[component]
fn PolicyPage(kind: PolicyKind) -> Element {
    let resource = use_server_future(use_reactive((&kind,), move |(kind,)| async move {
        api::policy(kind).await
    }))?;
    let Some(result) = resource() else {
        return rsx! { Loading {} };
    };
    let site = use_site_info()().and_then(Result::ok).unwrap_or_default();
    let content = match result {
        Ok(value) => value,
        Err(error) => {
            #[cfg(feature = "server")]
            dioxus::fullstack::FullstackContext::commit_error_status(error.clone());
            #[cfg(not(feature = "server"))]
            let _ = error;
            return rsx! {
                document::Title { "문서를 불러오지 못했어요" }
                document::Meta { name: "robots", content: "noindex" }
                header { class: "legal-header", h1 { "문서를 불러오지 못했어요" } }
                p { class: "legal-unavailable", "잠시 후 다시 시도해 주세요." }
                Link { to: Route::Landing {}, class: "public-home-link", {Message::ServerHomeLink.text()} }
            };
        }
    };
    let content = content.filter(|text| !text.trim().is_empty());
    let heading = if content.is_none() {
        #[cfg(feature = "server")]
        dioxus::fullstack::FullstackContext::commit_http_status(
            dioxus::fullstack::StatusCode::NOT_FOUND,
            None,
        );
        "페이지를 찾을 수 없어요"
    } else {
        match kind {
            PolicyKind::Rules => "서버 규칙",
            PolicyKind::Terms => "이용약관",
            PolicyKind::Privacy => "개인정보처리방침",
        }
    };
    let title = if site.name.trim().is_empty() {
        heading.to_string()
    } else {
        format!("{heading} · {}", site.name)
    };
    rsx! {
        document::Title { "{title}" }
        if content.is_none() { document::Meta { name: "robots", content: "noindex" } }
        header { class: "legal-header", h1 { "{heading}" } }
        if let Some(text) = content {
            // Policy text is an escaped text node. No HTML or MFM parsing.
            div { class: "legal-content", "{text}" }
        } else {
            p { class: "legal-unavailable", "공개된 문서가 없습니다." }
            Link { to: Route::Landing {}, class: "public-home-link", {Message::ServerHomeLink.text()} }
        }
    }
}
