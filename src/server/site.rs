use super::{auth, db, schema::site_settings as site};
use crate::models::{
    PolicyKind, SiteInfo, SiteSettings, SiteSettingsGroup, DEFAULT_DISPLAY_TIMEZONE,
    DEFAULT_SOFTWARE_URL,
};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::prelude::ServerFnError;
use url::Url;

pub async fn info() -> Result<SiteInfo, ServerFnError> {
    let mut conn = db::connection().await?;

    let (
        name,
        description,
        software_url,
        has_rules,
        has_terms,
        has_privacy,
        registration_open,
        initial_setup,
        display_timezone,
    ) = site::table
        .find(true)
        .select((
            site::name,
            site::description,
            site::software_url,
            site::rules.ne(""),
            site::terms.ne(""),
            site::privacy.ne(""),
            site::registration_open,
            site::initial_setup,
            site::display_timezone,
        ))
        .first::<(
            String,
            String,
            Option<String>,
            bool,
            bool,
            bool,
            bool,
            bool,
            String,
        )>(&mut conn)
        .await
        .map_err(db::internal)?;

    Ok(SiteInfo {
        name,
        description,
        software_url: software_url.unwrap_or_else(|| DEFAULT_SOFTWARE_URL.to_owned()),
        has_rules,
        has_terms,
        has_privacy,
        registration_open,
        initial_setup,
        display_timezone,
    })
}

pub async fn policy(kind: PolicyKind) -> Result<Option<String>, ServerFnError> {
    let mut conn = db::connection().await?;
    let query = site::table.find(true);
    let body: String = match kind {
        PolicyKind::Rules => query.select(site::rules).first(&mut conn).await,
        PolicyKind::Terms => query.select(site::terms).first(&mut conn).await,
        PolicyKind::Privacy => query.select(site::privacy).first(&mut conn).await,
    }
    .map_err(db::internal)?;
    Ok((!body.is_empty()).then_some(body))
}

async fn read(conn: &mut diesel_async::AsyncPgConnection) -> Result<SiteSettings, ServerFnError> {
    let (
        name,
        description,
        software_url,
        rules,
        terms,
        privacy,
        default_media_quota_bytes,
        registration_open,
        display_timezone,
    ) = site::table
        .find(true)
        .select((
            site::name,
            site::description,
            site::software_url,
            site::rules,
            site::terms,
            site::privacy,
            site::default_media_quota_bytes,
            site::registration_open,
            site::display_timezone,
        ))

        .first::<(
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            Option<i64>,
            bool,
            String,
        )>(conn)
        .await
        .map_err(db::internal)?;

    Ok(SiteSettings {
        name,
        description,
        software_url,
        rules,
        terms,
        privacy,
        default_media_quota_bytes,
        registration_open: Some(registration_open),
        display_timezone: Some(display_timezone),
    })
}

pub async fn settings() -> Result<SiteSettings, ServerFnError> {
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    let mut conn = db::connection().await?;
    read(&mut conn).await
}

pub async fn update(
    mut input: SiteSettings,
    group: Option<SiteSettingsGroup>,
) -> Result<SiteSettings, ServerFnError> {
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 서버 정보를 변경할 수 있습니다."));
    }

    let general = group.is_none_or(|group| group == SiteSettingsGroup::General);
    let policies = group.is_none_or(|group| group == SiteSettingsGroup::Policies);
    let storage = group.is_none_or(|group| group == SiteSettingsGroup::Storage);

    if storage
        && input
            .default_media_quota_bytes
            .is_some_and(|limit| limit < 0)
    {
        return Err(auth::error(400, "첨부 용량 한도는 0 이상이어야 합니다."));
    }

    input.name = input.name.trim().to_owned();
    input.description = input.description.trim().to_owned();
    input.rules = input.rules.trim().to_owned();
    input.terms = input.terms.trim().to_owned();
    input.privacy = input.privacy.trim().to_owned();

    if (general && (input.name.chars().count() > 100 || input.description.chars().count() > 2000))
        || (policies
            && [&input.rules, &input.terms, &input.privacy]
                .iter()
                .any(|text| text.len() > 32 * 1024))
    {
        return Err(auth::error(
            400,
            "서버 이름은 100자, 소개는 2,000자, 각 정책은 32 KiB까지 입력할 수 있습니다.",
        ));
    }

    let software_url = input
        .software_url
        .as_deref()
        .filter(|_| general)
        .map(validate_software_url)
        .transpose()?;
    let display_timezone = input
        .display_timezone
        .as_deref()
        .filter(|_| general)
        .map(validate_display_timezone)
        .transpose()?;

    let mut conn = db::connection().await?;
    diesel::update(site::table.find(true))
        .set((
            general.then(|| site::name.eq(&input.name)),
            general.then(|| site::description.eq(&input.description)),
            software_url.map(|value| site::software_url.eq(value)),
            policies.then(|| site::rules.eq(&input.rules)),
            policies.then(|| site::terms.eq(&input.terms)),
            policies.then(|| site::privacy.eq(&input.privacy)),
            storage.then(|| site::default_media_quota_bytes.eq(input.default_media_quota_bytes)),
            input
                .registration_open
                .filter(|_| general)
                .map(|open| site::registration_open.eq(open)),
            display_timezone.map(|value| site::display_timezone.eq(value)),
        ))
        .execute(&mut conn)
        .await
        .map_err(db::internal)?;

    read(&mut conn).await
}

fn validate_display_timezone(input: &str) -> Result<String, ServerFnError> {
    let value = input.trim();
    let value = if value.is_empty() {
        DEFAULT_DISPLAY_TIMEZONE
    } else {
        value
    };
    if value.len() > 64 {
        return Err(auth::error(
            400,
            "표시 시간대는 64바이트 이하의 IANA 시간대 이름이어야 합니다.",
        ));
    }
    let timezone: chrono_tz::Tz = value.parse().map_err(|_| {
        auth::error(
            400,
            "표시 시간대는 IANA 시간대 이름이어야 합니다. 예: Asia/Seoul, UTC",
        )
    })?;
    Ok(timezone.name().to_owned())
}

fn validate_software_url(input: &str) -> Result<Option<&str>, ServerFnError> {
    let value = input.trim();
    if value.is_empty() {
        return Ok(None);
    }

    let valid_authority = value.split_once("://").is_some_and(|(scheme, rest)| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            && !authority.is_empty()
            && !authority.contains('@')
    });
    if value.len() <= 2048
        && valid_authority
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
        && Url::parse(value).is_ok_and(|url| url.has_host())
    {
        return Ok(Some(value));
    }

    Err(auth::error(
        400,
        "소프트웨어 링크는 사용자 인증 정보가 없는 HTTP 또는 HTTPS 주소로 2,048바이트까지 입력할 수 있습니다.",
    ))
}

#[cfg(test)]
mod tests {
    use super::{validate_display_timezone, validate_software_url};

    #[test]
    fn display_timezone_accepts_iana_names_and_resets_blank_input() {
        assert_eq!(validate_display_timezone(" Asia/Seoul ").unwrap(), "Asia/Seoul");
        assert_eq!(validate_display_timezone("").unwrap(), "UTC");
        assert_eq!(validate_display_timezone("UTC").unwrap(), "UTC");
        assert!(validate_display_timezone("Mars/Olympus").is_err());
        assert!(validate_display_timezone(&"x".repeat(65)).is_err());
    }

    #[test]
    fn software_link_accepts_http_and_https_and_resets_blank_input() {
        assert_eq!(validate_software_url("  ").unwrap(), None);
        let http = "http://localhost:8080/";
        assert_eq!(validate_software_url(http).unwrap(), Some(http));
        let https = "https://example.com/about?owner=@lake#source";
        assert_eq!(
            validate_software_url(&format!(" {https} ")).unwrap(),
            Some(https)
        );
    }

    #[test]
    fn software_link_requires_an_explicit_http_origin_without_credentials() {
        for invalid in [
            "/about",
            "//example.com",
            "https:",
            "https:example.com",
            "https:example.com/?next=https://example.com",
            "https:user:pwd@first.example/?next=https://other.example",
            "https:///example.com",
            "https://example.com/a b",
            "https://example.com\\path",
            "https://user:pass@example.com",
            "https://@example.com",
            "https://us\ner@example.com",
            "javascript://example.com",
        ] {
            assert!(validate_software_url(invalid).is_err(), "{invalid:?}");
        }
        let prefix = "https://example.com/";
        let max = format!("{prefix}{}", "x".repeat(2048 - prefix.len()));
        assert!(validate_software_url(&max).is_ok());
        assert!(validate_software_url(&format!("{max}x")).is_err());
    }
}
