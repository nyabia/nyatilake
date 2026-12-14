use crate::models::emoji::{is_emoji_name, local_emoji_name, EmojiOccurrence};
use html2text::render::{PlainDecorator, TaggedLine, TextDecorator};

use crate::models::note_html::text;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
enum Mark {
    #[default]
    Plain,
    Literal,
    Image,
}

#[derive(Clone)]
struct Decorator(PlainDecorator);

impl TextDecorator for Decorator {
    type Annotation = Mark;

    fn decorate_link_start(&mut self, url: &str) -> (String, Mark) {
        (self.0.decorate_link_start(url).0, Mark::Plain)
    }

    fn decorate_link_end(&mut self) -> String {
        self.0.decorate_link_end()
    }

    fn decorate_em_start(&self) -> (String, Mark) {
        (self.0.decorate_em_start().0, Mark::Plain)
    }

    fn decorate_em_end(&self) -> String {
        self.0.decorate_em_end()
    }

    fn decorate_strong_start(&self) -> (String, Mark) {
        (self.0.decorate_strong_start().0, Mark::Plain)
    }

    fn decorate_strong_end(&self) -> String {
        self.0.decorate_strong_end()
    }

    fn decorate_strikeout_start(&self) -> (String, Mark) {
        (self.0.decorate_strikeout_start().0, Mark::Plain)
    }

    fn decorate_strikeout_end(&self) -> String {
        self.0.decorate_strikeout_end()
    }

    fn decorate_code_start(&self) -> (String, Mark) {
        (self.0.decorate_code_start().0, Mark::Literal)
    }

    fn decorate_code_end(&self) -> String {
        self.0.decorate_code_end()
    }

    fn decorate_preformat_first(&self) -> Mark {
        Mark::Literal
    }

    fn decorate_preformat_cont(&self) -> Mark {
        Mark::Literal
    }

    fn decorate_image(&mut self, _: &str, alt: &str) -> (String, Mark) {
        let mark = if local_emoji_name(alt).is_some() {
            Mark::Image
        } else {
            Mark::Literal
        };
        (self.0.decorate_image("", alt).0, mark)
    }

    fn header_prefix(&self, level: usize) -> String {
        self.0.header_prefix(level)
    }

    fn quote_prefix(&self) -> String {
        self.0.quote_prefix()
    }

    fn unordered_item_prefix(&self) -> String {
        self.0.unordered_item_prefix()
    }

    fn ordered_item_prefix(&self, item: i64) -> String {
        self.0.ordered_item_prefix(item)
    }

    fn make_subblock_decorator(&self) -> Self {
        self.clone()
    }

    fn finalise(&mut self, urls: Vec<String>) -> Vec<TaggedLine<Mark>> {
        urls.into_iter()
            .enumerate()
            .map(|(index, url)| {
                TaggedLine::from_string(format!("[{}]: {url}", index + 1), &Mark::Literal)
            })
            .collect()
    }
}

pub(super) fn occurrences(
    html: &str,
    text: &str,
    allowed: impl Fn(&str) -> bool,
) -> Vec<EmojiOccurrence> {
    projection(html, text, allowed).0
}

/// Emoji occurrences plus the link a rejected quote appended after the
/// html2text-rendered body, when the retained text carries exactly that one-line
/// trailing suffix.
pub(super) fn projection(
    html: &str,
    text: &str,
    allowed: impl Fn(&str) -> bool,
) -> (Vec<EmojiOccurrence>, Option<String>) {
    if !text.contains(':') {
        return (Vec::new(), None);
    }
    let Some(lines) = text::annotated(html, Decorator(PlainDecorator::new())) else {
        return (Vec::new(), None);
    };
    let mut output = String::new();
    let mut matches = Vec::new();

    for line in lines {
        for segment in line.tagged_strings() {
            if !segment.tag.contains(&Mark::Literal) {
                collect(
                    &segment.s,
                    output.len(),
                    segment.tag.contains(&Mark::Image),
                    &allowed,
                    &mut matches,
                );
            }
            output.push_str(&segment.s);
        }
        output.push('\n');
    }

    let plain = output.trim_end();
    // A rejected quote may have appended a link to the original plain text.
    let quote_source = if text == plain {
        None
    } else if let Some(tail) = text
        .strip_prefix(plain)
        .filter(|tail| tail.starts_with("\n\n"))
    {
        let url = &tail["\n\n".len()..];
        (!url.is_empty() && !url.contains('\n') && nyatilake_mfm::is_safe_url(url))
            .then(|| url.to_owned())
    } else {
        return (Vec::new(), None);
    };
    (matches, quote_source)
}

fn collect(
    text: &str,
    base: usize,
    image_alt: bool,
    allowed: &impl Fn(&str) -> bool,
    matches: &mut Vec<EmojiOccurrence>,
) {
    let mut cursor = 0;
    while let Some(offset) = text[cursor..].find(':') {
        let colon = cursor + offset;
        let content = colon + 1;
        let Some(length) = text[content..].find(':') else {
            break;
        };
        let name = &text[content..content + length];
        cursor = content;

        if !is_emoji_name(name) {
            continue;
        }
        cursor += length + 1;

        let start = if image_alt {
            if colon == 0
                || text.as_bytes()[colon - 1] != b'['
                || text.as_bytes().get(cursor) != Some(&b']')
            {
                continue;
            }
            colon - 1
        } else {
            colon
        };

        if allowed(name) {
            matches.push(EmojiOccurrence {
                start: base + start,
                name: name.to_owned(),
                image_alt,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_code_and_only_annotates_exact_authorized_alt_text() {
        let html = r#"<p>한 :cat: <code>:cat:</code> :untagged: <img alt=":cat:" src="https://ignored.example/cat.png">
            <img alt="alt :cat:" src="https://ignored.example/other.png"></p><pre>:cat:</pre>"#;
        let text = text::note(html).unwrap();
        let text = text.as_str();
        let entries = occurrences(html, text, |name| name == "cat");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].start, "한 ".len());
        assert!(text[entries[1].start..].starts_with("[:cat:]"));
        assert!(entries[1].image_alt);
        assert!(occurrences(html, text, |_| false).is_empty());
        assert!(occurrences(html, ":cat:", |_| true).is_empty());
    }

    #[test]
    fn recognizes_emoji_in_misskey_html_with_zero_width_separators() {
        let html = "Misskey \u{200b}:cat:\u{200b}";
        let text = text::note(html).unwrap();
        let text = text.as_str();
        let entries = occurrences(html, text, |name| name == "cat");
        assert_eq!(entries.len(), 1);
        assert_eq!(
            text.get(entries[0].start..entries[0].start + 5),
            Some(":cat:")
        );
    }

    #[test]
    fn strike_does_not_shift_emoji_offsets_or_hide_a_quote_source() {
        let html = "<p><del>이전 안내</del> :cat:</p>";
        let plain = text::note(html).unwrap();
        let text = format!("{plain}\n\nhttps://remote.example/notes/2");
        let (matches, source) = projection(html, &text, |name| name == "cat");
        assert_eq!(source.as_deref(), Some("https://remote.example/notes/2"));
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].start, "이전 안내 ".len());
        assert_eq!(&text[matches[0].start..][..5], ":cat:");
    }

    #[test]
    fn reports_only_an_appended_single_line_quote_source() {
        let html = "<p>hello</p>";
        let plain = text::note(html).unwrap();
        let plain = plain.as_str();
        assert_eq!(projection(html, plain, |_| false).1, None);
        let quoted = format!("{plain}\n\nhttps://remote.example/notes/1");
        assert_eq!(
            projection(html, &quoted, |_| false).1.as_deref(),
            Some("https://remote.example/notes/1")
        );
        assert!(projection(html, &format!("{quoted}\nmore"), |_| false)
            .1
            .is_none());
        assert!(
            projection(html, &format!("{plain}\n\njavascript:alert(1)"), |_| false)
                .1
                .is_none()
        );
    }

    #[test]
    fn keeps_emoji_matches_and_the_quote_source_together() {
        let html = "<p>hi :cat:</p>";
        let plain = text::note(html).unwrap();
        let text = format!("{plain}\n\nhttps://remote.example/notes/1");
        let (matches, source) = projection(html, &text, |name| name == "cat");
        assert_eq!(matches.len(), 1);
        assert_eq!(source.as_deref(), Some("https://remote.example/notes/1"));
    }
}
