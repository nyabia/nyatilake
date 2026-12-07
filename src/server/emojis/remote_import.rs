use super::admin::{clean_license, import_metadata};
use crate::models::emoji::{is_emoji_name, EmojiImport};
use crate::server::{
    auth,
    federation::{attachments::direct_https_url, network::media as network_media},
};
use dioxus::prelude::ServerFnError;
use url::{Position, Url};

pub(crate) async fn from_misskey(
    origin: String,
    name: String,
) -> Result<EmojiImport, ServerFnError> {
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(
            403,
            "관리자만 원격 이모지를 조회할 수 있습니다.",
        ));
    }
    let endpoint = detail_endpoint(&origin, &name)?;
    parse_detail(&request_detail(endpoint).await?, &name)
}

fn detail_endpoint(origin: &str, name: &str) -> Result<Url, ServerFnError> {
    let mut endpoint = direct_https_url(origin.trim())
        .filter(|u| u.path() == "/" && u.query().is_none() && u.fragment().is_none())
        .ok_or_else(|| auth::error(400, "원격 서버의 HTTPS 기본 주소를 입력해 주세요."))?;
    if !is_emoji_name(name) {
        return Err(auth::error(400, "이모지 이름을 확인해 주세요."));
    }
    endpoint.set_path("/api/emoji");
    endpoint.query_pairs_mut().append_pair("name", name);
    Ok(endpoint)
}

async fn request_detail(endpoint: Url) -> Result<Vec<u8>, ServerFnError> {
    network_media::download_same_origin(endpoint, "application/json", 32 * 1024)
        .await
        .map_err(|s| auth::error(s.as_u16(), "원격 서버에서 이모지 정보를 읽지 못했습니다."))
}

pub(super) async fn known_license(host: &str, name: &str, original: &str) -> Option<String> {
    if original.len() > 2048 {
        return None;
    }
    let original = direct_https_url(original)?;
    let endpoint = detail_endpoint(&format!("https://{host}"), name).ok()?;
    if &endpoint[Position::BeforeHost..Position::AfterPort] != host {
        return None;
    }
    let bytes = request_detail(endpoint).await.ok()?;
    matching_license(&bytes, name, &original)
}

fn matching_license(bytes: &[u8], name: &str, original: &Url) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Detail {
        name: String,
        url: String,
        host: Option<String>,
        license: Option<String>,
    }
    let item: Detail = serde_json::from_slice(bytes).ok()?;
    // Misskey's own emoji has no host field or a null host. An icon may be
    // on a CDN, but its exact URL and shortcode must match the stored row.
    if item.host.is_some()
        || item.name != name
        || direct_https_url(&item.url).as_ref() != Some(original)
    {
        return None;
    }
    clean_license(item.license.as_deref()).ok().flatten()
}

fn parse_detail(bytes: &[u8], name: &str) -> Result<EmojiImport, ServerFnError> {
    #[derive(serde::Deserialize)]
    struct Detail {
        host: Option<serde::de::IgnoredAny>,
        #[serde(flatten)]
        input: EmojiImport,
    }
    let Detail { host, input } = serde_json::from_slice(bytes)
        .map_err(|_| auth::error(422, "Misskey 이모지 상세 응답이 아닙니다."))?;
    if host.is_some() || input.name != name || direct_https_url(&input.url).is_none() {
        return Err(auth::error(
            422,
            "이모지 이름 또는 원본 주소가 올바르지 않습니다.",
        ));
    }
    import_metadata(&input)?;
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn misskey_detail_keeps_usage_conditions_on_copy() {
        let detail = br#"{"name":"cat","url":"https://cdn.example/c.png","category":"cats","aliases":["neko"],"license":"attribution required","localOnly":true,"isSensitive":true,"roleIdsThatCanBeUsedThisEmojiAsReaction":["artist"]}"#;
        let copy = parse_detail(detail, "cat").unwrap();
        assert!(copy.local_only && copy.sensitive);
        assert_eq!(copy.allowed_roles, ["artist"]);
        assert_eq!(copy.license.as_deref(), Some("attribution required"));
        assert!(parse_detail(detail, "dog").is_err());
    }

    #[test]
    fn peer_license_requires_the_original_shortcode_and_icon() {
        // Fields from misskey.kyu.sh /api/emoji, not an assumed fallback license.
        let licensed = r#"{"name":"1000won","host":null,"url":"https://misskey.kyu.sh/files/8edc7261-60e3-4292-8dc4-c6be32d02eb0","license":"한국조폐공사 / From. YoDangang.EXpress"}"#;
        let icon = Url::parse("https://misskey.kyu.sh/files/8edc7261-60e3-4292-8dc4-c6be32d02eb0")
            .unwrap();
        assert_eq!(
            matching_license(licensed.as_bytes(), "1000won", &icon).as_deref(),
            Some("한국조폐공사 / From. YoDangang.EXpress")
        );
        assert_eq!(
            matching_license(licensed.as_bytes(), "other_code", &icon),
            None
        );
        let other = Url::parse("https://misskey.kyu.sh/files/a5248d92-a3c0-40cd-a6dc-a50886ecbea0")
            .unwrap();
        assert_eq!(
            matching_license(licensed.as_bytes(), "1000won", &other),
            None
        );
        let foreign = licensed.replace("\"host\":null", "\"host\":\"other.example\"");
        assert_eq!(matching_license(foreign.as_bytes(), "1000won", &icon), None);
        let unlicensed = br#"{"name":"ablobcatfloofpat","host":null,"url":"https://misskey.kyu.sh/files/a5248d92-a3c0-40cd-a6dc-a50886ecbea0","license":null}"#;
        assert_eq!(
            matching_license(unlicensed, "ablobcatfloofpat", &other),
            None
        );
    }
}
