use super::{auth, db, schema::site_settings as site};
use crate::models::site::{
    display_site_short_name, PolicyKind, ServerRule, ServerRules, SiteInfo, SiteSettings,
    SiteSettingsGroup, DEFAULT_DISPLAY_TIMEZONE, DEFAULT_SOFTWARE_URL, SERVER_RULE_HINT_LIMIT,
    SERVER_RULE_LIMIT, SERVER_RULE_TEXT_LIMIT, SERVER_RULE_TOTAL_BYTES,
};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::prelude::ServerFnError;
use std::collections::HashSet;
use url::Url;

pub async fn info() -> Result<SiteInfo, ServerFnError> {
    let mut conn = db::connection().await?;
    info_on(&mut conn).await
}

pub(super) async fn info_on(
    conn: &mut diesel_async::AsyncPgConnection,
) -> Result<SiteInfo, ServerFnError> {
    let (
        name,
        short_name,
        icon_version,
        description,
        software_url,
        rules,
        has_rule_entries,
        has_terms,
        has_privacy,
        registration_open,
        initial_setup,
        display_timezone,
    ) = site::table
        .find(true)
        .select((
            site::name,
            site::short_name,
            site::icon_version,
            site::description,
            site::software_url,
            site::rules,
            site::rule_entries.ne(serde_json::json!([])),
            site::terms.ne(""),
            site::privacy.ne(""),
            site::registration_open.and(super::operations::operations_capacity_open()),
            site::initial_setup,
            site::display_timezone,
        ))
        .first::<(
            String,
            String,
            Option<String>,
            String,
            Option<String>,
            String,
            bool,
            bool,
            bool,
            bool,
            bool,
            String,
        )>(conn)
        .await
        .map_err(db::internal)?;

    Ok(SiteInfo {
        name,
        short_name: display_site_short_name(Some(short_name)),
        icon_url: icon_version.as_deref().map(super::site_icon::url),
        description,
        software_url: software_url.unwrap_or_else(|| DEFAULT_SOFTWARE_URL.to_owned()),
        has_rules: !rules.trim().is_empty() || has_rule_entries,
        has_terms,
        has_privacy,
        registration_open,
        initial_setup,
        display_timezone,
    })
}

pub async fn server_rules() -> Result<ServerRules, ServerFnError> {
    let mut conn = db::connection().await?;
    let (introduction, entries): (String, serde_json::Value) = site::table
        .find(true)
        .select((site::rules, site::rule_entries))
        .first(&mut conn)
        .await
        .map_err(db::internal)?;
    Ok(ServerRules {
        introduction,
        entries: serde_json::from_value(entries).map_err(db::internal)?,
    })
}

pub async fn policy(kind: PolicyKind) -> Result<Option<String>, ServerFnError> {
    if kind == PolicyKind::Rules {
        let rules = server_rules().await?;
        let body = project_rules(rules);
        return Ok((!body.is_empty()).then_some(body));
    }
    let mut conn = db::connection().await?;
    let query = site::table.find(true);
    let body: String = match kind {
        PolicyKind::Rules => unreachable!(),
        PolicyKind::Terms => query.select(site::terms).first(&mut conn).await,
        PolicyKind::Privacy => query.select(site::privacy).first(&mut conn).await,
    }
    .map_err(db::internal)?;
    Ok((!body.is_empty()).then_some(body))
}

fn project_rules(rules: ServerRules) -> String {
    let mut body = rules.introduction;
    for (index, rule) in rules.entries.iter().enumerate() {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(&format!("{}. {}", index + 1, rule.text));
        if !rule.hint.is_empty() {
            body.push('\n');
            body.push_str(&rule.hint);
        }
    }
    body
}

async fn read(conn: &mut diesel_async::AsyncPgConnection) -> Result<SiteSettings, ServerFnError> {
    let (
        name,
        short_name,
        description,
        software_url,
        rules,
        terms,
        rule_entries,
        privacy,
        default_media_quota_bytes,
        registration_open,
        display_timezone,
    ) = site::table
        .find(true)
        .select((
            site::name,
            site::short_name,
            site::description,
            site::software_url,
            site::rules,
            site::terms,
            site::rule_entries,
            site::privacy,
            site::default_media_quota_bytes,
            site::registration_open,
            site::display_timezone,
        ))
        .first::<(
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            serde_json::Value,
            String,
            Option<i64>,
            bool,
            String,
        )>(conn)
        .await
        .map_err(db::internal)?;

    Ok(SiteSettings {
        name,
        short_name: Some(short_name),
        description,
        software_url,
        rules,
        terms,
        rule_entries: Some(serde_json::from_value(rule_entries).map_err(db::internal)?),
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

    let short_name = input
        .short_name
        .as_deref()
        .filter(|_| general)
        .map(validate_short_name)
        .transpose()?;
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
    let rule_entries = input
        .rule_entries
        .as_ref()
        .filter(|_| policies)
        .map(|entries| {
            validate_rules(entries)?;
            serde_json::to_value(entries).map_err(db::internal)
        })
        .transpose()?;

    let mut conn = db::connection().await?;
    diesel::update(site::table.find(true))
        .set((
            general.then(|| site::name.eq(&input.name)),
            short_name.map(|value| site::short_name.eq(value)),
            general.then(|| site::description.eq(&input.description)),
            rule_entries
                .as_ref()
                .map(|entries| site::rule_entries.eq(entries)),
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

fn validate_rules(entries: &[ServerRule]) -> Result<(), ServerFnError> {
    if entries.len() > SERVER_RULE_LIMIT {
        return Err(auth::error(400, "서버 규칙은 64개까지 입력할 수 있습니다."));
    }
    let mut ids = HashSet::with_capacity(entries.len());
    let mut bytes = 0;
    for entry in entries {
        let id = uuid::Uuid::parse_str(&entry.id).ok().filter(|id| {
            id.get_version_num() == 4
                && id.get_variant() == uuid::Variant::RFC4122
                && id.hyphenated().to_string() == entry.id
        });
        if id.is_none_or(|id| !ids.insert(id)) {
            return Err(auth::error(
                400,
                "서버 규칙 ID는 중복되지 않는 UUID v4여야 합니다.",
            ));
        }
        if entry.text.trim().is_empty()
            || entry.text.chars().count() > SERVER_RULE_TEXT_LIMIT
            || entry.hint.chars().count() > SERVER_RULE_HINT_LIMIT
            || entry.text.contains('\0')
            || entry.hint.contains('\0')
        {
            return Err(auth::error(400, "서버 규칙은 공백이 아닌 300자 이하, 설명은 2,000자 이하여야 하며 NUL 문자를 포함할 수 없습니다."));
        }
        bytes += entry.text.len() + entry.hint.len();
    }
    if bytes > SERVER_RULE_TOTAL_BYTES {
        return Err(auth::error(
            400,
            "서버 규칙과 설명의 합계는 32 KiB까지 입력할 수 있습니다.",
        ));
    }
    Ok(())
}

fn validate_short_name(input: &str) -> Result<&str, ServerFnError> {
    let value = input.trim();
    if input.chars().any(char::is_control) || value.chars().count() > 24 {
        return Err(auth::error(
            400,
            "사이드바 짧은 이름은 제어 문자 없이 24자까지 입력할 수 있습니다.",
        ));
    }
    Ok(value)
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
    use super::{project_rules, validate_display_timezone, validate_rules, validate_software_url};
    use crate::models::site::{ServerRule, ServerRules};

    #[test]
    fn server_rules_validate_identity_and_limits() {
        let rule = ServerRule {
            id: "9a27a027-045d-4f96-9334-bf570651b204".into(),
            text: "규칙".into(),
            hint: String::new(),
        };
        assert!(validate_rules(std::slice::from_ref(&rule)).is_ok());
        assert!(validate_rules(&[rule.clone(), rule.clone()]).is_err());
        let mut invalid = rule.clone();
        invalid.id = "not-a-uuid".into();
        assert!(validate_rules(&[invalid]).is_err());
        let mut invalid = rule.clone();
        invalid.text = " ".into();
        assert!(validate_rules(&[invalid]).is_err());
        let mut invalid = rule.clone();
        invalid.text = "한".repeat(301);
        assert!(validate_rules(&[invalid]).is_err());
        let mut invalid = rule;
        invalid.hint = "x".repeat(2001);
        assert!(validate_rules(&[invalid]).is_err());
    }

    #[test]
    fn server_rules_projection_preserves_intro_and_order() {
        let intro = "  기존 규정\n".to_owned();
        assert_eq!(
            project_rules(ServerRules {
                introduction: intro.clone(),
                entries: vec![]
            }),
            intro
        );
        let entries = vec![
            ServerRule {
                id: String::new(),
                text: "첫째".into(),
                hint: "설명".into(),
            },
            ServerRule {
                id: String::new(),
                text: "둘째".into(),
                hint: String::new(),
            },
        ];
        assert_eq!(
            project_rules(ServerRules {
                introduction: intro,
                entries
            }),
            "  기존 규정\n\n\n1. 첫째\n설명\n\n2. 둘째"
        );
    }

    #[test]
    fn display_timezone_accepts_iana_names_and_resets_blank_input() {
        assert_eq!(
            validate_display_timezone(" Asia/Seoul ").unwrap(),
            "Asia/Seoul"
        );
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
