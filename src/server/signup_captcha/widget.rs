use super::{config, db, policy, Active, CaptchaProvider, Policy};
use dioxus::server::axum::{
    extract::Request,
    http::{header, uri::Authority, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{Html, IntoResponse, Response},
};
use url::{Host, Url};
use uuid::Uuid;

const FRAME_PREFIX: &str = "/extensions/signup-captcha/";
const WIDGET_JS: &str = include_str!("widget.js");

pub(in crate::server) fn validate_origin(app: &Url, widget: &Url) -> anyhow::Result<()> {
    let loopback = |url: &Url| match url.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    let local = app.scheme() == "http"
        && widget.scheme() == "http"
        && loopback(app)
        && loopback(widget)
        && app.host() != widget.host();
    let production = app.scheme() == "https"
        && widget.scheme() == "https"
        && crate::extensions::separate_site(app, widget);
    let safe_host = |url: &Url| match url.host() {
        Some(Host::Domain(host)) => host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        }),
        Some(Host::Ipv4(_) | Host::Ipv6(_)) => true,
        None => false,
    };
    anyhow::ensure!(widget.path() == "/" && widget.query().is_none() && widget.fragment().is_none()
        && widget.username().is_empty() && widget.password().is_none()
        && safe_host(app) && safe_host(widget) && (local || production),
        "NYATILAKE_CAPTCHA_WIDGET_ORIGIN must be an HTTPS origin on a separate site (distinct HTTP loopback hosts are allowed locally)");
    Ok(())
}

fn widget_authority(authority: &Authority, origin: &Url) -> bool {
    let host = origin.host_str().unwrap_or_default();
    if authority.as_str().eq_ignore_ascii_case(host) {
        return origin.port().is_none();
    }
    authority.port_u16() == origin.port_or_known_default()
        && authority
            .as_str()
            .rsplit_once(':')
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case(host))
}

fn missing() -> Response {
    (
        StatusCode::NOT_FOUND,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
    )
        .into_response()
}

pub(in crate::server) async fn isolate_widget_host(request: Request, next: Next) -> Response {
    let path = request.uri().path().strip_prefix(FRAME_PREFIX);
    if let Some(origin) = config().captcha_widget_origin.as_ref() {
        let headers = request.headers().get_all(header::HOST);
        let host = headers
            .iter()
            .next()
            .and_then(|value| value.to_str().ok())
            .and_then(|text| text.parse::<Authority>().ok());
        let authority = request.uri().authority();
        let widget_host = |value: &Authority| {
            origin.host_str().is_some_and(|expected| {
                value
                    .host()
                    .trim_end_matches('.')
                    .eq_ignore_ascii_case(expected)
            })
        };
        if authority.is_some_and(widget_host) || host.as_ref().is_some_and(widget_host) {
            let exact = authority.is_none_or(|value| widget_authority(value, origin))
                && host
                    .as_ref()
                    .is_none_or(|value| widget_authority(value, origin))
                && headers.iter().count() <= usize::from(host.is_some());
            let embedded = request
                .headers()
                .get("sec-fetch-dest")
                .is_some_and(|value| value == "iframe")
                && request
                    .headers()
                    .get("sec-fetch-mode")
                    .is_some_and(|value| value == "navigate")
                && request
                    .headers()
                    .get("sec-fetch-site")
                    .is_some_and(|value| value == "cross-site");
            if exact
                && embedded
                && request.method() == Method::GET
                && request.uri().query().is_none()
            {
                if let Some((revision, channel)) = path.and_then(|path| path.split_once('/')) {
                    return frame(revision, channel).await;
                }
            }
            return missing();
        }
    }
    if path.is_some() || request.uri().path() == FRAME_PREFIX.trim_end_matches('/') {
        return missing();
    }
    next.run(request).await
}

async fn frame(revision: &str, channel: &str) -> Response {
    if revision.len() > 64 || channel.len() != 36 || Uuid::parse_str(channel).is_err() {
        return missing();
    }
    let active = match async {
        let mut conn = db::connection().await?;
        policy(&mut conn, false).await
    }
    .await
    {
        Ok(Policy::Required(active)) if active.revision == revision => active,
        _ => return missing(),
    };
    let Ok(app) = Url::parse(&config().public_url) else {
        return missing();
    };
    document(&active, &app.origin().ascii_serialization(), channel)
}

fn document(active: &Active, app_origin: &str, channel: &str) -> Response {
    let nonce = Uuid::new_v4().simple().to_string();
    let (api, script_src, frame_src, connect_src, style_src, img_src) = match active.provider {
        CaptchaProvider::LocalQuiz => return missing(),
        CaptchaProvider::Recaptcha => (
            "https://www.google.com/recaptcha/api.js?onload=nyatiCaptchaReady&amp;render=explicit",
            "https://www.google.com/recaptcha/ https://www.gstatic.com/recaptcha/",
            "https://www.google.com/recaptcha/ https://recaptcha.google.com/recaptcha/",
            "https://www.google.com/recaptcha/",
            "https://www.gstatic.com/recaptcha/",
            "https://www.google.com/recaptcha/ https://www.gstatic.com/recaptcha/",
        ),
        CaptchaProvider::Hcaptcha => (
            "https://js.hcaptcha.com/1/api.js?onload=nyatiCaptchaReady&amp;render=explicit",
            "https://hcaptcha.com https://*.hcaptcha.com",
            "https://hcaptcha.com https://*.hcaptcha.com",
            "https://hcaptcha.com https://*.hcaptcha.com",
            "https://hcaptcha.com https://*.hcaptcha.com",
            "https://hcaptcha.com https://*.hcaptcha.com",
        ),
    };
    let csp = format!(
        "default-src 'none'; base-uri 'none'; object-src 'none'; form-action 'none'; \
        frame-ancestors {app_origin}; sandbox allow-scripts allow-same-origin; \
        script-src 'nonce-{nonce}' {script_src}; frame-src {frame_src}; connect-src {connect_src}; \
        style-src 'unsafe-inline' {style_src}; img-src data: {img_src}"
    );
    let Ok(csp) = HeaderValue::from_str(&csp) else {
        return missing();
    };
    // The origin is serialized by Url; the channel and key have restricted ASCII grammars.
    let key = &active.site_key;
    let name = active.provider.name();
    let html = format!(
        r#"<!doctype html><html lang="ko"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1"><title>{name}</title>
<style>html,body{{margin:0;background:transparent}}#captcha{{display:flex;justify-content:center;padding:8px 0}}</style>
</head><body><div id="captcha" data-sitekey="{key}" data-parent="{app_origin}" data-channel="{channel}"></div>
<script nonce="{nonce}">{WIDGET_JS}</script><script id="provider-sdk" nonce="{nonce}" src="{api}" async defer></script></body></html>"#
    );
    let mut response = Html(html).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, csp);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=()"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deployment_requires_exact_dedicated_cross_site_origin() {
        let app = Url::parse("https://social.example.org").unwrap();
        for bad in [
            "https://social.example.org:444",
            "https://captcha.example.org",
            "http://widget.example.net",
            "https://user@widget.example.net",
            "https://widget.example.net/path",
            "https://widget.example.net?key=value",
            "https://widget.example.net.",
        ] {
            assert!(
                validate_origin(&app, &Url::parse(bad).unwrap()).is_err(),
                "accepted {bad}"
            );
        }
        let widget = Url::parse("https://widget.example.net").unwrap();
        assert!(validate_origin(&app, &widget).is_ok());
        assert!(widget_authority(
            &"WIDGET.EXAMPLE.NET:443".parse().unwrap(),
            &widget
        ));
        for spoof in [
            "widget.example.net:444",
            "widget.example.net.:443",
            "someone@widget.example.net",
        ] {
            assert!(
                !widget_authority(&spoof.parse().unwrap(), &widget),
                "accepted {spoof}"
            );
        }
        let app = Url::parse("http://127.0.0.1:11192").unwrap();
        assert!(validate_origin(&app, &Url::parse("http://localhost:11192").unwrap()).is_ok());
        assert!(validate_origin(&app, &Url::parse("http://127.0.0.1:11193").unwrap()).is_err());
    }

    #[test]
    fn widget_headers_allow_only_selected_sdk_and_exact_parent() {
        for (provider, expected, other) in [
            (
                CaptchaProvider::Recaptcha,
                "https://www.google.com/recaptcha/",
                "hcaptcha.com",
            ),
            (
                CaptchaProvider::Hcaptcha,
                "https://*.hcaptcha.com",
                "google.com",
            ),
        ] {
            let active = Active {
                provider,
                revision: String::new(),
                site_key: "site-key-for-test".into(),
            };
            let response = document(
                &active,
                "https://social.example.org:8443",
                "6c1c40dd-7a96-4cac-9870-741de3281211",
            );
            let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap();
            assert!(csp.contains(expected) && !csp.contains(other));
            assert!(csp.contains("frame-ancestors https://social.example.org:8443;"));
            assert!(csp.contains("sandbox allow-scripts allow-same-origin;"));
            assert!(!csp.contains("script-src 'unsafe-inline'"));
            assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
    }
}
