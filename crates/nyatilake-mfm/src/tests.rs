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
fn quoted_rows_preserve_authored_spacing_in_text_and_html() {
    for (source, plain, html) in [
        (
            "> > 인용\n> 야호",
            "인용\n야호",
            "<blockquote><blockquote>인용</blockquote>야호</blockquote>",
        ),
        (
            "> > 인용\n> \n> 야호",
            "인용\n\n야호",
            "<blockquote><blockquote>인용</blockquote><br>야호</blockquote>",
        ),
        (
            "> > 인용\n> \n> \n> 야호",
            "인용\n\n\n야호",
            "<blockquote><blockquote>인용</blockquote><br><br>야호</blockquote>",
        ),
        (
            "앞\n\n> 가\n\n> 나\n뒤",
            "앞\n\n가\n\n나\n뒤",
            "앞<br><br><blockquote>가</blockquote><br><blockquote>나</blockquote>뒤",
        ),
        (
            "> 앞\n> > 중간\n> 뒤",
            "앞\n중간\n뒤",
            "<blockquote>앞<br><blockquote>중간</blockquote>뒤</blockquote>",
        ),
        (
            "> \n> > 가\n> ",
            "\n가\n",
            "<blockquote><br><blockquote>가</blockquote><br></blockquote>",
        ),
        (
            "<center>가</center>\n\n> 나",
            "가\n\n나",
            "<div>가</div><br><blockquote>나</blockquote>",
        ),
    ] {
        let document = parse(source);
        assert_eq!(to_plain_text(&document), plain, "{source:?}");
        assert_eq!(to_html(&document), html, "{source:?}");
    }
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
fn effects_are_allowlisted_and_preserve_unsupported_source() {
    let document =
        parse("$[spin.speed=2s,left :cat:] $[fg.color=0f766e **초록**] $[scale.x=999 huge]");
    let Node::Function { effect, children } = &document.nodes[0] else {
        panic!("expected spin");
    };
    assert_eq!(effect.class(), "mfm-effect mfm-spin");
    assert!(effect.style().contains("--mfm-speed:2s"));
    assert!(matches!(&children[0], Node::CustomEmoji(name) if name == "cat"));
    assert_eq!(to_plain_text(&document), ":cat: 초록 huge");
    assert_eq!(to_html(&document), ":cat: <strong>초록</strong> huge");
    assert!(STYLES.contains("prefers-reduced-motion"));
}

#[test]
fn nested_sparkle_and_animated_colors_preserve_the_content() {
    let source = "<center>$[sparkle $[rainbow.speed=3s $[bg.color=20152e $[fg.color=ff66cc $[tada TITLE 🐱]]]]]</center>";
    let document = parse(source);
    assert!(!document.limited);
    let [Node::Center(children)] = document.nodes.as_slice() else {
        panic!("expected center: {document:?}");
    };
    let expected = [
        ("sparkle", "mfm-sparkle", ""),
        (
            "rainbow",
            "mfm-effect mfm-rainbow",
            "--mfm-speed:3s;--mfm-delay:0s;",
        ),
        ("bg", "mfm-effect", "background-color:#20152e;"),
        ("fg", "mfm-effect", "color:#ff66cc;"),
        (
            "tada",
            "mfm-effect mfm-tada",
            "--mfm-speed:1s;--mfm-delay:0s;",
        ),
    ];
    let mut children = children.as_slice();
    for (name, class, style) in expected {
        let [Node::Function {
            effect,
            children: nested,
        }] = children
        else {
            panic!("expected {name}: {children:?}");
        };
        assert_eq!(
            (effect.name(), effect.class(), effect.style()),
            (name, class, style)
        );
        children = nested;
    }
    assert_eq!(
        children,
        [Node::Text("TITLE ".into()), Node::UnicodeEmoji("🐱".into())]
    );
    assert_eq!(to_plain_text(&document), "TITLE 🐱");
}

#[test]
fn sparkle_and_list_animations_parse_without_hiding_neighbors() {
    let document = parse("$[sparkle SPARKLE]\n- $[jelly jelly] 🐱\n- $[bounce bounce]");
    assert!(!document.limited);
    assert_eq!(to_plain_text(&document), "SPARKLE\n- jelly 🐱\n- bounce");
    let [Node::Function { effect, .. }, Node::Newline, Node::Text(_), Node::Function { effect: jelly, .. }, Node::Text(_), Node::UnicodeEmoji(_), Node::Newline, Node::Text(_), Node::Function { effect: bounce, .. }] =
        document.nodes.as_slice()
    else {
        panic!("expected decorated list: {document:?}");
    };
    assert_eq!(effect.name(), "sparkle");
    assert!(effect.is_animated());
    assert_eq!(jelly.name(), "jelly");
    assert_eq!(bounce.name(), "bounce");
}

#[test]
fn multiline_sparkle_and_centered_art_keep_their_authored_rows() {
    let document = parse(include_str!("../fixtures/sparkle-art.mfm"));
    assert!(!document.limited);
    assert_eq!(
        to_plain_text(&document),
        concat!(
            "Sparkle link\n first  line\n\n  second  line  tail\n",
            " ╔══════╗\n  ║ ·  · ║\n  ║  ◁◇  ║\n\n  ╚══════╝ \n",
            "art caption +\n",
        ),
    );
    let Node::Function { children, .. } = &document.nodes[2] else {
        panic!("expected multiline sparkle");
    };
    assert_eq!(
        children,
        &[
            Node::Text(" first  line".into()),
            Node::Newline,
            Node::Newline,
            Node::Text("  second  line ".into()),
        ]
    );
}

#[test]
fn art_supports_alpha_and_finite_signed_geometry() {
    let document = parse("$[fg.color=6efc $[bg.color=132d $[scale.x=-1.25,y=0.125 ◁◇]]]");
    let mut nodes = document.nodes.as_slice();
    for style in [
        "color:#6efc;",
        "background-color:#132d;",
        "transform:scale(-1.25,0.125);",
    ] {
        let [Node::Function { effect, children }] = nodes else {
            panic!("expected nested art style {style}");
        };
        assert_eq!(effect.style(), style);
        nodes = children;
    }
    assert_eq!(nodes, [Node::Text("◁◇".into())]);

    for source in [
        "$[position.x=1e999 ignored]",
        "$[rotate.deg=12deg ignored]",
        "$[scale.x=1;opacity:0 ignored]",
        "$[scale.x=NaN ignored]",
        "$[fg.color=132dz ignored]",
        "$[bg.color=132dd ignored]",
    ] {
        assert_eq!(to_plain_text(&parse(source)), source);
    }
}

#[test]
fn cross_line_art_keeps_nested_transforms_and_readable_federation_fallback() {
    let document = parse(include_str!("../fixtures/position-art.mfm"));
    assert!(!document.limited);
    assert_eq!(
        to_html(&document),
        "Frame top<br>┤<br>🪟<br>:tile:<br>offscreen<br>Frame bottom signature<br>"
    );
    assert_eq!(custom_emoji_names(&document), ["tile"].into());
    let Node::Function { effect, children } = &document.nodes[2] else {
        panic!("expected artwork group");
    };
    assert_eq!(effect.style(), "transform:translate(1em,0em);");
    for (index, transforms) in [
        (
            0,
            &[
                "transform:translate(12.5em,2em);",
                "transform:scale(-7.5,5.5);",
            ][..],
        ),
        (
            2,
            &[
                "transform:translate(10em,1em);",
                "transform:rotate(-405deg);",
                "transform:scale(2,0.75);",
            ][..],
        ),
        (
            4,
            &["transform:translate(9em,-1.5em);", "transform:scale(1,-1);"][..],
        ),
    ] {
        let mut branch = &children[index];
        for &transform in transforms {
            let Node::Function { effect, children } = branch else {
                panic!("missing {transform} at row {index}");
            };
            assert_eq!(effect.style(), transform);
            branch = &children[0];
        }
    }
}

#[test]
fn sparkle_rejects_arguments_and_counts_toward_animation_budget() {
    for source in [
        "$[sparkle.speed=3s text]",
        "$[sparkle.foo=bar text]",
        "$[fg.color=ff66cc;display:none text]",
        "$[bg.color=20152e,url=x text]",
        "$[rainbow.speed=3s;display:none text]",
        "$[sparkle\ntext]",
        "$[sparkle\ttext]",
    ] {
        assert_eq!(parse(source).nodes, [Node::Text(source.into())], "{source}");
    }
    let source = "$[sparkle x] ".repeat(MAX_ANIMATIONS + 1);
    let document = parse(&source);
    assert!(document.limited);
    assert!(to_plain_text(&document).ends_with("$[sparkle x] "));
    let source = "$[sparkle $[rainbow unfinished";
    assert_eq!(to_plain_text(&parse(source)), source);
}

#[test]
fn misskey_border_wraps_nested_colors_inside_multiline_bold() {
    let source = concat!(
        "@reader@peer.example \n",
        "**첫 줄 $[border.radius=4,width=0 $[bg.color=e2e2e2 $[fg.color=131313  표시 시험 ]]]\n\n",
        "    $[bg.color=dd1e1e $[fg.color=fff2f2   다음 ➡️  ]]**",
    );
    let document = parse(source);
    assert!(!document.limited);
    let Some(Node::Bold(bold)) = document.nodes.last() else {
        panic!("expected multiline bold: {document:?}");
    };
    let Node::Function {
        effect: border,
        children,
    } = &bold[1]
    else {
        panic!("expected border inside bold: {bold:?}");
    };
    assert_eq!(border.class(), "mfm-effect");
    assert_eq!(
        border.style(),
        "border:0px solid var(--accent,#0f766e);border-radius:4px;overflow:clip;"
    );
    let [Node::Function {
        effect: bg,
        children,
    }] = children.as_slice()
    else {
        panic!("expected background inside border: {children:?}");
    };
    let [Node::Function { effect: fg, .. }] = children.as_slice() else {
        panic!("expected foreground inside background: {children:?}");
    };
    assert_eq!(bg.style(), "background-color:#e2e2e2;");
    assert_eq!(fg.style(), "color:#131313;");
    assert_eq!(
        to_html(&document),
        "@reader@peer.example <br><strong>첫 줄  표시 시험 <br><br>      다음 ➡️  </strong>"
    );
}

#[test]
fn border_effect_validates_css_arguments() {
    for (source, expected_style) in [
        (
            "$[border x]",
            "border:1px solid var(--accent,#0f766e);border-radius:0px;overflow:clip;",
        ),
        (
            "$[border.width=2.5,style=dashed,color=abcd,radius=8,noclip x]",
            "border:2.5px dashed #abcd;border-radius:8px;",
        ),
        (
            "$[border.width=999,radius=2048 x]",
            "border:999px solid var(--accent,#0f766e);border-radius:2048px;overflow:clip;",
        ),
    ] {
        let document = parse(source);
        let [Node::Function { effect, .. }] = document.nodes.as_slice() else {
            panic!("expected border: {document:?}");
        };
        assert_eq!(effect.style(), expected_style);
    }

    for source in [
        "$[border.width=-1 x]",
        "$[border.radius=NaN x]",
        "$[border.style=solid;display:none x]",
        "$[border.color=abc;background:red x]",
        "$[border.noclip=false x]",
        "$[border.width=1,width=2 x]",
    ] {
        assert_eq!(parse(source).nodes, [Node::Text(source.into())]);
    }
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
    for acct in [
        "user",
        "user@host",
        "a.b_c-d@sub.example",
        "user@host:8181",
        "user@[::1]:8181",
    ] {
        assert!(is_valid_acct(acct), "{acct} rejected");
    }
    for acct in [
        "",
        "@user",
        "user@",
        "user@host@",
        "a@b@c.test",
        "us er",
        "user@-bad",
    ] {
        assert!(!is_valid_acct(acct), "{acct} accepted");
    }
    // The validator agrees with the parser: exactly these accts parse as mentions.
    for acct in ["user", "user@host:8181"] {
        assert!(
            matches!(parse(&format!("@{acct}")).nodes[..], [Node::Mention(_)]),
            "mention grammar disagree: {acct}"
        );
    }
}
