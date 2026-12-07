// SPDX-FileCopyrightText: syuilo and misskey-project
// SPDX-License-Identifier: AGPL-3.0-only
// Rules adapted from misskey-dev/misskey, packages/misskey-js/src/nyaize.ts.

pub fn text(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    push_text(&mut out, source, true);
    out
}

fn push_text(out: &mut String, source: &str, display: bool) {
    let mut pos = 0;
    while pos < source.len() {
        let tail = &source[pos..];
        let ch = tail.chars().next().unwrap();
        let next = tail[ch.len_utf8()..].chars().next();
        let before = &source.as_bytes()[..pos];
        let suffix = |word: &[u8]| {
            before.len() >= word.len()
                && before[before.len() - word.len()..].eq_ignore_ascii_case(word)
        };
        let prefix = |word: &[u8]| {
            tail.as_bytes()
                .get(..word.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(word))
        };
        let mut advance = ch.len_utf8();
        match ch {
            'な' => out.push_str("にゃ"),
            'ナ' => out.push_str("ニャ"),
            'ﾅ' => out.push_str("ﾆｬ"),
            '나'..='낳' => {
                out.push(char::from_u32(ch as u32 + ('냐' as u32 - '나' as u32)).unwrap())
            }
            '다' if matches!(next, None | Some(' ' | '\n' | '\r' | '.' | '!' | '?')) => {
                out.push_str("다냥")
            }
            '야' if matches!(next, None | Some(' ' | '\n' | '\r' | '?')) => out.push('냥'),
            // Only word substitutions emit a final n before a previously
            // unrelated `a`. `morning` emits `mornyan`; `everyone` emits at
            // least `verynyan` (its leading e may overlap a preceding `one`).
            'a' | 'A'
                if suffix(b"n") && !(display && (suffix(b"mornyan") || suffix(b"verynyan"))) =>
            {
                out.push_str(if ch == 'A' { "YA" } else { "ya" })
            }
            'i' | 'I' if suffix(b"morn") && prefix(b"ing") => {
                out.push_str(if tail.starts_with("ING") {
                    "YAN"
                } else {
                    "yan"
                });
                advance = 3;
            }
            'o' | 'O' if suffix(b"every") && prefix(b"one") => {
                out.push_str(if tail.starts_with("ONE") {
                    "NYAN"
                } else {
                    "nyan"
                });
                advance = 3;
            }
            _ => out.push(ch),
        }
        pos += advance;
    }
}

// Preserve source spelling of links, account names, MFM controls, emoji and code.
pub fn compose(source: &str) -> String {
    let mut result = String::with_capacity(source.len());
    let mut plain = 0;
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        let c = rest.chars().next().unwrap();
        let end = if c == '`' {
            let n = rest.bytes().take_while(|b| *b == b'`').count();
            rest[n..].find(&rest[..n]).map_or(rest.len(), |i| n + i + n)
        } else if rest.starts_with("https://")
            || rest.starts_with("http://")
            || c == '@'
            || c == '#'
            || rest.starts_with("$[")
        {
            rest.find(char::is_whitespace).unwrap_or(rest.len())
        } else if c == ':' {
            let n = rest[1..]
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            if n > 0 && rest.as_bytes().get(n + 1) == Some(&b':') {
                n + 2
            } else {
                0
            }
        } else {
            0
        };
        if end == 0 {
            at += c.len_utf8();
            continue;
        }
        push_text(&mut result, &source[plain..at], false);
        result.push_str(&rest[..end]);
        at += end;
        plain = at;
    }
    push_text(&mut result, &source[plain..], false);
    result
}

#[cfg(all(target_arch = "wasm32", feature = "guest"))]
mod guest;

#[cfg(test)]
mod tests {
    #[test]
    fn transforms_three_languages_without_changing_addresses() {
        assert_eq!(super::compose("나는 간다. な ナ ﾅ morning everyone NAME @nana :banana: https://a.test/banana `banana`"),
            "냐는 간다냥. にゃ ニャ ﾆｬ mornyan everynyan NYAME @nana :banana: https://a.test/banana `banana`");
    }

    #[test]
    fn display_is_a_fixed_point_for_composed_and_bare_word_boundaries() {
        let source = "morninga everyONEA naNA MORNINGa everyoneana 나다. な ナ ﾅ 야?";
        let canonical = super::compose(source);
        assert_eq!(
            canonical,
            "mornyana everyNYANA nyaNYA MORNYANa everynyananya 냐다냥. にゃ ニャ ﾆｬ 냥?"
        );
        assert_eq!(super::text(source), canonical);
        assert_eq!(super::text(&canonical), canonical);
        for a in [
            "morning",
            "EVERYONE",
            "everyoneveryone",
            "mornyan",
            "everynyan",
            "다",
            "나",
            "な",
            "na",
        ] {
            for b in ["a", "ANa", "ing", "morning", "everyonea", ".", "나", "야?"] {
                let raw = format!("{a}{b}");
                let rendered = super::text(&raw);
                assert_eq!(super::text(&rendered), rendered, "{raw}");
                let stored = super::compose(&raw);
                assert_eq!(super::text(&stored), stored, "{raw}");
            }
        }
    }
}
