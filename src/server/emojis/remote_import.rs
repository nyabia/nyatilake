use super::admin::import_metadata;
use crate::server::{auth, federation::{attachments::direct_https_url, network::media as network_media}};
use crate::models::{is_emoji_name, EmojiImport};
use dioxus::{prelude::ServerFnError, server::axum::http::HeaderMap};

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
    let mut endpoint = direct_https_url(origin.trim())
        .filter(|u| u.path() == "/" && u.query().is_none() && u.fragment().is_none())
        .ok_or_else(|| auth::error(400, "원격 서버의 HTTPS 기본 주소를 입력해 주세요."))?;
    if !is_emoji_name(&name) {
        return Err(auth::error(400, "이모지 이름을 확인해 주세요."));
    }
    endpoint.set_path("/api/emoji");
    endpoint.query_pairs_mut().append_pair("name", &name);
    let (bytes, _) =
        network_media::download(endpoint, HeaderMap::new(), "application/json", 32 * 1024)
            .await
            .map_err(|s| auth::error(s.as_u16(), "원격 서버에서 이모지 정보를 읽지 못했습니다."))?;
    parse_detail(&bytes, &name)
}

fn parse_detail(bytes: &[u8], name: &str) -> Result<EmojiImport, ServerFnError> {
    let input: EmojiImport = serde_json::from_slice(bytes)
        .map_err(|_| auth::error(422, "Misskey 이모지 상세 응답이 아닙니다."))?;
    if input.name != name || direct_https_url(&input.url).is_none() {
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
}
