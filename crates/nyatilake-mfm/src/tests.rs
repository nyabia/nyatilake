use crate::*;

// These three failures were found by comparison with mfm-js 0.28.0. Literal
// regions must be consumed before looking for the enclosing formatting marker.
#[test]
fn closing_markers_inside_literal_regions_do_not_close_the_parent() {
    assert_eq!(plain_text("$[spin `]`]"), "]");
    assert_eq!(plain_text("$[x2 <plain>]</plain>]"), "]");
    assert_eq!(plain_text("**bold `**`**"), "bold **");
}

#[test]
fn note_and_composer_share_readable_ast() {
    let document = parse("**안녕** <i>lake</i> ~~old~~ <small>작게</small>\n@cat@example.org #고양이 :nyan: 👩🏽‍💻\n[문서](https://example.org/?a=1&b=2)");
    assert!(!document.limited);
    assert!(
        matches!(&document.nodes[0], Node::Bold(nodes) if nodes == &vec![Node::Text("안녕".into())])
    );
    assert!(document
        .nodes
        .iter()
        .any(|node| matches!(node, Node::UnicodeEmoji(emoji) if emoji == "👩🏽‍💻")));
    assert_eq!(
        to_plain_text(&document),
        "안녕 lake old 작게\n@cat@example.org #고양이 :nyan: 👩🏽‍💻\n문서"
    );
    assert_eq!(to_html(&document), "<strong>안녕</strong> <em>lake</em> <del>old</del> <small>작게</small><br>@cat@example.org #고양이 :nyan: 👩🏽‍💻<br><a href=\"https://example.org/?a=1&amp;b=2\" rel=\"nofollow noopener noreferrer\">문서</a>");
}

#[test]
fn emoji_sizing_targets_emoji_presentation_graphemes() {
    for emoji in ["🦜", "❤️", "👩🏽‍💻", "1️⃣", "🇰🇷"] {
        assert!(is_display_emoji(emoji), "{emoji:?}");
    }
    for text in ["❤", "❤\u{fe0e}", "©", "✎", "1", "🦜🦜", ":parrot:"] {
        assert!(!is_display_emoji(text), "{text:?}");
    }
    for emoji in ["☝🏽", "✌🏾"] {
        assert!(is_display_emoji(emoji), "{emoji:?}");
        assert_eq!(parse(emoji).nodes, [Node::UnicodeEmoji(emoji.into())]);
    }
    assert!(!is_display_emoji("☝"));
}

#[test]
fn blocks_and_literal_regions() {
    let document = parse("> **인용**\n> 다음 줄\n\n```rust\nlet html = \"<b>\";\n```\n<center>중앙 :cat:</center>\n<plain>**그대로**</plain> `@not_a_mention`");
    assert!(matches!(&document.nodes[0], Node::Quote(_)));
    assert!(document.nodes.iter().any(|node| matches!(node, Node::CodeBlock { language: Some(language), .. } if language == "rust")));
    assert_eq!(
        to_plain_text(&document),
        "인용\n다음 줄\n\nlet html = \"<b>\";\n중앙 :cat:\n**그대로** @not_a_mention"
    );
    assert!(
        to_html(&document).contains("<pre><code>let html = &quot;&lt;b&gt;&quot;;</code></pre>")
    );
    assert_eq!(
        to_html(&parse("<plain>first\nsecond</plain>")),
        "first<br>second"
    );
}

#[test]
fn unsafe_html_urls_and_unknown_functions_stay_text() {
    let source = "<script>alert(1)</script> [누르기](javascript:alert(1)) $[fg.color=red;display:none 비밀] $[not-supported **원문**] \\(a * b\\)";
    let document = parse(source);
    assert_eq!(to_plain_text(&document), source);
    let html = to_html(&document);
    assert!(html.starts_with("&lt;script&gt;"));
    assert!(!html.contains("<script"));
    assert!(!html.contains("<a "));
    assert!(!html.contains("style="));
    assert!(!is_safe_url("data:text/html,hi"));
    assert!(!is_safe_url("java\nscript:alert(1)"));
}

#[test]
fn effects_are_allowlisted_bounded_and_preserve_unsupported_source() {
    let document =
        parse("$[spin.speed=2s,left :cat:] $[fg.color=0f766e **초록**] $[scale.x=999 huge]");
    let Node::Function { effect, children } = &document.nodes[0] else {
        panic!("expected spin");
    };
    assert_eq!(effect.class(), "mfm-effect mfm-spin");
    assert!(effect.style().contains("--mfm-speed:2s"));
    assert!(matches!(&children[0], Node::CustomEmoji(name) if name == "cat"));
    assert_eq!(to_plain_text(&document), ":cat: 초록 $[scale.x=999 huge]");
    assert_eq!(
        to_html(&document),
        ":cat: <strong>초록</strong> $[scale.x=999 huge]"
    );
    assert!(STYLES.contains("prefers-reduced-motion"));
}

#[test]
fn animation_timing_and_spin_flags_follow_misskey() {
    for (name, speed) in [
        ("tada", "1s"),
        ("jelly", "1s"),
        ("twitch", "0.5s"),
        ("shake", "0.5s"),
        ("jump", "0.75s"),
        ("bounce", "0.75s"),
        ("spin", "1.5s"),
        ("rainbow", "1s"),
    ] {
        let document = parse(&format!("$[{name} x]"));
        let [Node::Function { effect, .. }] = document.nodes.as_slice() else {
            panic!("expected {name} effect");
        };
        assert!(effect
            .style()
            .contains(&format!("--mfm-speed:{speed};--mfm-delay:0s;")));
    }
    let spin = parse("$[spin.alternate,left,y,x,speed=0.1s,delay=-35s x]");
    let [Node::Function { effect, .. }] = spin.nodes.as_slice() else {
        panic!("expected spin");
    };
    assert_eq!(effect.class(), "mfm-effect mfm-spin-x");
    assert_eq!(
        effect.style(),
        "animation-direction:reverse;--mfm-speed:0.1s;--mfm-delay:-35s;"
    );
}

#[test]
fn resource_limits_preserve_source_instead_of_truncating_it() {
    let oversized = "가".repeat(MAX_INPUT_BYTES / 3 + 1);
    let document = parse(&oversized);
    assert!(document.limited);
    assert_eq!(to_plain_text(&document), oversized);
    let nested = format!(
        "{}keep{}",
        "<b>".repeat(MAX_DEPTH + 2),
        "</b>".repeat(MAX_DEPTH + 2)
    );
    let document = parse(&nested);
    assert!(document.limited);
    assert!(to_plain_text(&document).contains("<b><b>keep</b></b>"));
    let unfinished = "[".repeat(20_000);
    let document = parse(&unfinished);
    assert!(document.limited);
    assert_eq!(to_plain_text(&document), unfinished);
    let document = parse(&"$[spin x] ".repeat(MAX_ANIMATIONS + 1));
    assert!(document.limited);
    assert!(to_plain_text(&document).ends_with("$[spin x] "));
}

#[test]
fn custom_emoji_selection_preserves_literal_spans_and_namespaces() {
    let source = ":shown: **:nested:** :shown: `:code:` :shown@remote.example: <plain>:literal:</plain>\n\n```text\n:block:\n```";
    let document = parse(source);
    assert_eq!(
        custom_emoji_names(&document)
            .into_iter()
            .collect::<Vec<_>>(),
        ["nested", "shown"]
    );
    let text = to_plain_text(&document);
    assert!(text.contains(":shown@remote.example:"));
    assert!(text.contains(":code:"));
    assert!(text.contains(":literal:"));
    assert!(text.contains(":block:"));
}

#[test]
fn acct_validation_follows_the_mention_grammar() {
    for acct in ["user", "user@host", "a.b_c-d@sub.example", "user@host:8181", "user@[::1]:8181"] {
        assert!(is_valid_acct(acct), "{acct} rejected");
    }
    for acct in ["", "@user", "user@", "user@host@", "a@b@c.test", "us er", "user@-bad"] {
        assert!(!is_valid_acct(acct), "{acct} accepted");
    }
    // The validator agrees with the parser: exactly these accts parse as mentions.
    for acct in ["user", "user@host:8181"] {
        assert!(matches!(parse(&format!("@{acct}")).nodes[..], [Node::Mention(_)]), "mention grammar disagree: {acct}");
    }
}
