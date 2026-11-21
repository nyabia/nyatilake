use serde_json::{json, Value};

pub(super) const MFM_MEDIA_TYPE: &str = "text/x.misskeymarkdown";

pub(super) fn set(object: &mut Value, text: &str, document: Option<&nyatilake_mfm::Document>) {
    let (media_type, html) = match document {
        Some(document) => {
            object["_misskey_content"] = json!(text);
            (MFM_MEDIA_TYPE, nyatilake_mfm::to_html(document))
        }
        None => ("text/plain", super::outgoing::html_text(text)),
    };
    object["source"] = json!({"mediaType": media_type, "content": text});
    object["content"] = json!(html);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_explicit_source_and_preserves_the_misskey_compatibility_field() {
        let text = "$[spin test] <html>";
        let mut plain = json!({});
        set(&mut plain, text, None);
        assert_eq!(
            plain["source"],
            json!({"mediaType":"text/plain", "content":text})
        );
        assert!(plain.get("_misskey_content").is_none());
        assert_eq!(plain["content"], "$[spin test] &lt;html&gt;");

        let mut mfm = json!({});
        set(&mut mfm, text, Some(&nyatilake_mfm::parse(text)));
        assert_eq!(
            mfm["source"],
            json!({"mediaType":MFM_MEDIA_TYPE, "content":text})
        );
        assert_eq!(mfm["_misskey_content"], text);
    }
}
