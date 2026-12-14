use super::*;
use crate::models::note_html::mentions::MentionTags;

fn retained(html: &str) -> HtmlBody {
    let base = url::Url::parse("https://peer.example/notes/1").unwrap();
    HtmlBody::parse(html, &base, |name| name == "cat", &MentionTags::default()).unwrap()
}

fn mfm(source: &str, limit: usize) -> HtmlBody {
    HtmlBody::mfm_quote_excerpt(
        &nyatilake_mfm::parse(source),
        limit,
        &HashSet::new(),
        None,
        "lake.test",
        &BTreeMap::new(),
    )
}

fn paragraph(children: Vec<HtmlInline>) -> HtmlBlock {
    HtmlBlock::Paragraph { children }
}

#[test]
fn renders_one_repository_link_followed_by_the_original_paragraph() {
    let repo = "https://github.com/yaml/yamlscript";
    let message = "この言語を試してみた。\n次は設定を書く。";
    let remote = retained(&format!(
        r#"<p><a href="{repo}">{repo}</a></p><p>{}</p>"#,
        message.replace('\n', "<br>"),
    ));
    let expected = HtmlBody {
        blocks: vec![
            paragraph(vec![HtmlInline::Link {
                url: repo.into(),
                children: vec![HtmlInline::Text(repo.into())],
            }]),
            paragraph(vec![
                HtmlInline::Text("この言語を試してみた。".into()),
                HtmlInline::Break,
                HtmlInline::Text("次は設定を書く。".into()),
            ]),
        ],
    };

    // The retained HTML, not its reference-style plain-text conversion, is the source.
    assert_eq!(remote.static_excerpt(280), expected);
    assert_eq!(
        mfm(&format!("[{repo}]({repo})\n\n{message}"), 280),
        expected
    );
}

#[test]
fn clips_multibyte_text_and_code_at_the_visible_character_boundary() {
    let prefix = "界".repeat(279);
    let remote = retained(&format!(
        "<b>{prefix}</b><code>🐈:cat:</code><p>not reached</p>"
    ));
    let expected = HtmlBody {
        blocks: vec![paragraph(vec![
            HtmlInline::Bold(vec![HtmlInline::Text(prefix.clone())]),
            HtmlInline::Code("🐈".into()),
        ])],
    };
    assert_eq!(remote.static_excerpt(280), expected);
    assert_eq!(
        mfm(&format!("**{prefix}**`🐈:cat:`\n\nnot reached"), 280),
        expected
    );
}

#[test]
fn retains_typed_html_structure_and_suppresses_unsafe_links() {
    let source = "https://peer.example/notes/source";
    let mut remote = retained(concat!(
        "<ol><li><blockquote><em>一</em><del>二</del> :cat:</blockquote></li>",
        "<li><pre>:cat: https://x.test</pre></li></ol>",
        "<p><a href=\"javascript:alert(1)\">label</a><img src=\"https://untrusted.example/pixel\"></p>",
    ));
    remote.blocks.extend([
        HtmlBlock::Source {
            url: "javascript:alert(1)".into(),
        },
        HtmlBlock::Source { url: source.into() },
    ]);
    assert_eq!(
        remote.static_excerpt(280).blocks,
        vec![
            HtmlBlock::List {
                ordered: true,
                items: vec![
                    vec![HtmlBlock::Quote {
                        children: vec![paragraph(vec![
                            HtmlInline::Italic(vec![HtmlInline::Text("一".into())]),
                            HtmlInline::Strike(vec![HtmlInline::Text("二".into())]),
                            HtmlInline::Text(" ".into()),
                            HtmlInline::Emoji { name: "cat".into() },
                        ])]
                    }],
                    vec![HtmlBlock::Code {
                        text: ":cat: https://x.test".into()
                    }],
                ]
            },
            paragraph(vec![HtmlInline::Text("label".into())]),
            HtmlBlock::Source { url: source.into() },
        ]
    );
}

#[test]
fn empty_items_and_wrappers_cannot_make_a_large_excerpt() {
    let first = paragraph(vec![HtmlInline::Text("first".into())]);
    let mut blocks = vec![
        first.clone(),
        HtmlBlock::List {
            ordered: false,
            items: vec![Vec::new(); MAX_VISITED],
        },
    ];
    blocks.push(paragraph(vec![HtmlInline::Text("unvisited".into())]));
    assert_eq!(HtmlBody { blocks }.static_excerpt(280).blocks, vec![first]);

    let mut wrappers = "start ".to_owned();
    for _ in 0..MAX_VISITED {
        wrappers.push_str("<b></b>");
    }
    wrappers.push_str("unvisited");
    assert_eq!(
        mfm(&wrappers, 280).blocks,
        vec![paragraph(vec![HtmlInline::Text("start ".into())]),]
    );
}

#[test]
fn bounds_link_metadata_separately_from_short_labels() {
    let prefix = "https://example.test/";
    let href = format!("{prefix}{}", "x".repeat(MAX_LINK_BYTES - prefix.len()));
    let label = HtmlInline::Text("go".into());
    let link = HtmlInline::Link {
        url: href.clone(),
        children: vec![label.clone()],
    };
    let count = MAX_METADATA_BYTES / href.len();
    let mut children = vec![HtmlInline::Link {
        url: format!("{href}x"),
        children: vec![label.clone()],
    }];
    children.extend(std::iter::repeat_n(link.clone(), count + 1));
    let excerpt = HtmlBody {
        blocks: vec![paragraph(children)],
    }
    .static_excerpt(280);
    let mut expected = vec![HtmlInline::Verbatim("go".into())];
    expected.extend(std::iter::repeat_n(link, count));
    expected.push(HtmlInline::Verbatim("go".into()));
    assert_eq!(excerpt.blocks, vec![paragraph(expected)]);
}

#[test]
fn mfm_uses_static_markup_and_only_backed_emoji() {
    let document = nyatilake_mfm::parse(concat!(
        "> $[spin **猫** :cat:] :fake: :bad-name:\n\n",
        "```html\n<script>:cat:</script>\n```",
    ));
    let excerpt = HtmlBody::mfm_quote_excerpt(
        &document,
        280,
        &HashSet::from(["cat".into(), "bad-name".into()]),
        None,
        "lake.test",
        &BTreeMap::new(),
    );
    assert_eq!(
        excerpt.blocks,
        vec![
            HtmlBlock::Quote {
                children: vec![paragraph(vec![
                    HtmlInline::Bold(vec![HtmlInline::Text("猫".into())]),
                    HtmlInline::Text(" ".into()),
                    HtmlInline::Emoji { name: "cat".into() },
                    HtmlInline::Text(" ".into()),
                    HtmlInline::Verbatim(":fake:".into()),
                    HtmlInline::Text(" ".into()),
                    HtmlInline::Verbatim(":bad-name:".into()),
                ])]
            },
            HtmlBlock::Code {
                text: "<script>:cat:</script>".into()
            },
        ]
    );
}

#[test]
fn quote_literal_sidecar_distinguishes_identical_labels_without_new_wire_nodes() {
    let mut body = mfm("morning **<plain>morning</plain>**", 280);
    let projected = body.clone();
    let indices = body.take_quote_literals();
    assert_eq!(
        body.blocks,
        [paragraph(vec![
            HtmlInline::Text("morning ".into()),
            HtmlInline::Bold(vec![HtmlInline::Text("morning".into())])
        ])]
    );
    let mut wire: HtmlBody = serde_json::from_value(serde_json::to_value(&body).unwrap()).unwrap();
    wire.restore_quote_literals(&indices);
    assert_eq!(wire, projected);
    assert_eq!(indices, [1]);
}

#[test]
fn mfm_bare_remote_mentions_preserve_guest_urls_and_count_the_display_host() {
    let document = nyatilake_mfm::parse("@Reader");
    let acct = "reader@peer.example";
    let profile = "https://peer.example/@Reader";
    let project = |limit, guest_url: &str| {
        HtmlBody::mfm_quote_excerpt(
            &document,
            limit,
            &HashSet::new(),
            Some("peer.example"),
            "lake.test",
            &BTreeMap::from([(acct.into(), guest_url.into())]),
        )
    };
    let label = HtmlInline::Text("@Reader".into());
    let mention = |external_url: Option<&str>| {
        paragraph(vec![HtmlInline::Mention {
            acct: Some(acct.into()),
            external_url: external_url.map(str::to_owned),
            children: vec![label.clone()],
        }])
    };

    assert_eq!(project(20, profile).blocks, vec![mention(Some(profile))]);
    assert_eq!(
        project(20, "javascript:alert(1)").blocks,
        vec![mention(None)]
    );
    assert_eq!(
        project(19, profile).blocks,
        vec![paragraph(vec![HtmlInline::Verbatim("@Reader".into())])]
    );
}
