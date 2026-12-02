use super::{i18n::{server_rule_permalink, Message}, pages::commit_api_error, shared::*, Route};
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
                        Link { to: Route::Rules {}, class: if kind == PolicyKind::Rules { "active" } else { "" }, aria_current: (kind == PolicyKind::Rules).then_some("page"), {Message::ServerRules.text()} }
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
    let resource = use_server_future(api::server_rules)?;
    let Some(result) = resource() else {
        return rsx! { Loading {} };
    };
    let rules = match result {
        Ok(rules) => rules,
        Err(error) => return policy_error(&error),
    };
    let has_introduction = !rules.introduction.trim().is_empty();

    rsx! {
        PolicyDocument { kind: PolicyKind::Rules, published: has_introduction || !rules.entries.is_empty(),
            if has_introduction {
                div { class: "legal-content", "{rules.introduction}" }
            }
            if !rules.entries.is_empty() {
                ol { class: "legal-rules",
                    for (index, entry) in rules.entries.iter().enumerate() {
                        li { key: "{entry.id}", id: "rule-{entry.id}", tabindex: "-1",
                            div { class: "legal-rule-heading",
                                p { class: "legal-rule-text", "{entry.text}" }
                                a { class: "legal-rule-permalink", href: "#rule-{entry.id}",
                                    aria_label: server_rule_permalink(index + 1), "#" }
                            }
                            if !entry.hint.is_empty() {
                                p { class: "legal-rule-hint", "{entry.hint}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PolicyPage(kind: PolicyKind) -> Element {
    let resource = use_server_future(use_reactive((&kind,), move |(kind,)| async move {
        api::policy(kind).await
    }))?;
    let Some(result) = resource() else {
        return rsx! { Loading {} };
    };
    let content = match result {
        Ok(value) => value.filter(|text| !text.trim().is_empty()),
        Err(error) => return policy_error(&error),
    };

    rsx! {
        PolicyDocument { kind, published: content.is_some(),
            if let Some(text) = content {
                div { class: "legal-content", "{text}" }
            }
        }
    }
}

fn policy_error(error: &ServerFnError) -> Element {
    commit_api_error(error);
    rsx! {
        document::Title { "문서를 불러오지 못했어요" }
        document::Meta { name: "robots", content: "noindex" }
        header { class: "legal-header", h1 { "문서를 불러오지 못했어요" } }
        p { class: "legal-unavailable", "잠시 후 다시 시도해 주세요." }
        Link { to: Route::Landing {}, class: "public-home-link", {Message::ServerHomeLink.text()} }
    }
}

#[component]
fn PolicyDocument(kind: PolicyKind, published: bool, children: Element) -> Element {
    let site = use_site_info()().and_then(Result::ok).unwrap_or_default();
    let heading = if !published {
        #[cfg(feature = "server")]
        dioxus::fullstack::FullstackContext::commit_http_status(
            dioxus::fullstack::StatusCode::NOT_FOUND,
            None,
        );
        "페이지를 찾을 수 없어요".to_owned()
    } else {
        match kind {
            PolicyKind::Rules => Message::ServerRules.text(),
            PolicyKind::Terms => "이용약관".to_owned(),
            PolicyKind::Privacy => "개인정보처리방침".to_owned(),
        }
    };
    let title = if site.name.trim().is_empty() {
        heading.clone()
    } else {
        format!("{heading} · {}", site.name)
    };
    rsx! {
        document::Title { "{title}" }
        if !published { document::Meta { name: "robots", content: "noindex" } }
        header { class: "legal-header", h1 { "{heading}" } }
        if published {
            {children}
        } else {
            p { class: "legal-unavailable", "공개된 문서가 없습니다." }
            Link { to: Route::Landing {}, class: "public-home-link", {Message::ServerHomeLink.text()} }
        }
    }
}
