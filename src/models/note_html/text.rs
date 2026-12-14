//! Plain projections of ActivityPub HTML. Formatting belongs in `HtmlBody`, never in the
//! Unicode characters used for searching, sharing or computing emoji byte offsets.
use super::{MAX_NOTE_HTML_BYTES, MAX_SUMMARY_HTML_BYTES};
use html2text::{
    config::{self, Config},
    render::{PlainDecorator, TaggedLine, TextDecorator},
};

const WIDTH: usize = 10_000;
pub(crate) const LEGACY_STRIKE: char = '\u{0336}';

fn plain<D: TextDecorator>(decorator: D) -> Config<D> {
    config::with_decorator(decorator).unicode_strikeout(false)
}

// The stored fallback and the annotated pass must include identical link footnotes.
fn note_config<D: TextDecorator>(decorator: D) -> Config<D> {
    plain(decorator).do_decorate().link_footnotes(true)
}

pub(crate) fn note(html: &str) -> anyhow::Result<String> {
    convert(html, MAX_NOTE_HTML_BYTES)
}

pub(crate) fn warning(html: &str) -> anyhow::Result<String> {
    convert(html, MAX_SUMMARY_HTML_BYTES)
}

fn convert(html: &str, max_bytes: usize) -> anyhow::Result<String> {
    anyhow::ensure!(html.len() <= max_bytes, "content too large");
    let mut text = note_config(PlainDecorator::new()).string_from_read(html.as_bytes(), WIDTH)?;
    text.truncate(text.trim_end().len());
    Ok(text)
}

pub(crate) fn annotated<D: TextDecorator>(
    html: &str,
    decorator: D,
) -> Option<Vec<TaggedLine<Vec<D::Annotation>>>> {
    if html.len() > MAX_NOTE_HTML_BYTES {
        return None;
    }
    note_config(decorator)
        .lines_from_read(html.as_bytes(), WIDTH)
        .ok()
}

pub(crate) fn restore(stored: &str, html: &str) -> Option<String> {
    restore_with_limit(stored, html, MAX_NOTE_HTML_BYTES)
}

pub(crate) fn restore_warning(stored: &str, html: &str) -> Option<String> {
    restore_with_limit(stored, html, MAX_SUMMARY_HTML_BYTES)
}

/// Old fallbacks may include a server-appended quote URL. Only replace the HTML-derived
/// prefix, and only when the retained source accounts for every other character.
fn restore_with_limit(stored: &str, html: &str, max_bytes: usize) -> Option<String> {
    if !stored.contains(LEGACY_STRIKE) {
        return None;
    }
    let mut plain = convert(html, max_bytes).ok()?;
    if plain == stored {
        return None;
    }
    // Prove this exact string came from the old converter, not a user's literal marks.
    let legacy = note_config(PlainDecorator::new())
        .unicode_strikeout(true)
        .string_from_read(html.as_bytes(), WIDTH)
        .ok()?;
    let suffix = stored.strip_prefix(legacy.trim_end())?;
    if !suffix.is_empty() {
        let url = suffix.strip_prefix("\n\n")?;
        if url.contains('\n') || !nyatilake_mfm::is_safe_url(url) {
            return None;
        }
        plain.push_str(suffix);
    }
    Some(plain)
}

pub(crate) fn summary(source: &str, limit: usize) -> String {
    let source = source.trim();
    if !source.contains(['<', '&']) {
        return source.chars().take(limit).collect();
    }
    if source.len() > MAX_SUMMARY_HTML_BYTES {
        return String::new();
    }
    plain(PlainDecorator::new())
        .string_from_read(source.as_bytes(), WIDTH)
        .map(|text| text.trim().chars().take(limit).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::note_html::{HtmlBlock, HtmlBody, HtmlInline};

    #[test]
    fn strike_is_markup_not_a_combining_character() {
        for tag in ["s", "del", "strike"] {
            let html = format!("<p><{tag}>지난 공지</{tag}> 새 소식</p>");
            assert_eq!(note(&html).unwrap(), "지난 공지 새 소식");
            assert_eq!(summary(&html, 5), "지난 공지");
            let body = HtmlBody::summary(&html, 5).unwrap();
            assert_eq!(
                body.blocks,
                vec![HtmlBlock::Paragraph {
                    children: vec![HtmlInline::Strike(vec![HtmlInline::Text(
                        "지난 공지".into()
                    )])],
                }]
            );
        }
    }

    #[test]
    fn literal_marks_survive_and_summary_cannot_activate_remote_content() {
        let html = "<p><a href='https://example.org'>가&#x336;</a><br><code>나<script>hidden</script></code></p>";
        assert_eq!(
            HtmlBody::summary(html, 50).unwrap().blocks,
            vec![HtmlBlock::Paragraph {
                children: vec![
                    HtmlInline::Text("가\u{0336}".into()),
                    HtmlInline::Break,
                    HtmlInline::Code("나".into())
                ],
            }]
        );
        let literal = "가\u{0336} 나";
        assert_eq!(note(literal).unwrap(), literal);
        assert_eq!(summary(literal, 50), literal);
        assert_eq!(summary("<s>가&#x336;</s>", 50), "가\u{0336}");
    }

    #[test]
    fn restores_only_derived_marks_and_keeps_the_appended_quote() {
        let source = "<del>전</del> 가&#x336;";
        let cached = "전\u{0336} 가\u{0336}\n\nhttps://peer.example/notes/1";
        assert_eq!(
            restore(cached, source).as_deref(),
            Some("전 가\u{0336}\n\nhttps://peer.example/notes/1")
        );
        assert!(restore(cached, "<del>다른 글</del>").is_none());
        assert!(restore("전 가\u{0336}", source).is_none());
        assert!(restore("예\u{0336}\n\njavascript:alert(1)", "<s>예</s>").is_none());
    }

    #[test]
    fn note_html_byte_limit_keeps_full_text_and_a_formatted_quote_excerpt() {
        let head = "<p><s>지난 공지</s> 새 소식</p><!--";
        let tail = "-->";
        let mut html = format!(
            "{head}{}{tail}",
            "x".repeat(MAX_NOTE_HTML_BYTES - head.len() - tail.len())
        );
        let base = "https://peer.example/notes/one".parse().unwrap();
        let body = |value: &str| HtmlBody::parse(value, &base, |_| false, &Default::default());

        assert_eq!(note(&html).unwrap(), "지난 공지 새 소식");
        assert!(annotated(&html, PlainDecorator::new()).is_some());
        assert_eq!(
            body(&html).unwrap().static_excerpt(4).blocks,
            vec![HtmlBlock::Paragraph {
                children: vec![HtmlInline::Strike(vec![HtmlInline::Text("지난 공".into())])],
            }]
        );

        html.push(' ');
        assert!(note(&html).is_err());
        assert!(body(&html).is_none());
        assert!(annotated(&html, PlainDecorator::new()).is_none());
    }

    #[test]
    fn warning_and_summary_html_keep_their_original_conversion_limits() {
        let html = format!("<s>공지</s><!--{}-->", "a".repeat(MAX_SUMMARY_HTML_BYTES));
        assert!(warning(&html).is_err());
        assert!(summary(&html, 50).is_empty());
        assert!(HtmlBody::summary(&html, 50).is_none());
    }
}
