use super::*;
use crate::server::schema::{custom_emojis, federation_actors, federation_objects};
use clap::Parser;

async fn database(authors: &[(&str, Option<&str>)]) -> AsyncPgConnection {
    crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test", "--federation-enabled"]));
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table).values(authors.iter().map(|&(id, host)| (
        accounts::id.eq(id), accounts::username.eq(id), accounts::display_name.eq(id),
        accounts::password_hash.eq("!"), accounts::host.eq(host),
    )).collect::<Vec<_>>()).execute(&mut conn).await.unwrap();
    conn
}

async fn publish(conn: &mut AsyncPgConnection, author: &str, key: &str, text: String, target: Option<&str>) -> String {
    let input = CreateNote { text, quote_id: target.map(str::to_owned), allow_quotes: true,
        request_id: key.to_owned(), ..Default::default() };
    let prepared = publication::Prepared { input, mentions: Vec::new(), execution: None };
    publication::create_locked(conn, author, prepared, None).await.unwrap()
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn published_quotes_stop_after_one_visible_original() {
    let outer = "quote_chain_outer";
    let inner = "quote_chain_inner";
    let viewer = Some(outer);
    let mut conn = database(&[(outer, None), (inner, None)]).await;
    diesel::insert_into(custom_emojis::table).values((custom_emojis::name.eq("quote_cat"),
        custom_emojis::mime_type.eq("image/png"))).execute(&mut conn).await.unwrap();

    let c = publish(&mut conn, outer, "chain-c", "only after navigation".into(), None).await;
    let url = "https://github.com/yaml/yamlscript";
    let text = format!("日本語の段落 :quote_cat:\n\n{} [source]({url})", "あ".repeat(240));
    let b = publish(&mut conn, inner, "chain-b", text, Some(&c)).await;
    let a = publish(&mut conn, outer, "chain-a", "Quoted conversation".into(), Some(&b)).await;
    let current = read_thread(&mut conn, &a, viewer).await.unwrap();
    let wire = serde_json::to_string(&current).unwrap();
    assert!(!wire.contains(&c) && !wire.contains(&note_path_id(&c)) && !wire.contains("only after navigation"));

    let preview = current.note.renote.unwrap();
    assert_eq!(preview.id, b);
    assert!(preview.has_nested_quote);
    let body = preview.html.unwrap();
    assert_eq!(body.link_urls(), [url]);
    assert!(preview.excerpt_emojis.iter().any(|emoji| emoji.name == "quote_cat"));
    assert!(!preview.remote_emojis);
    let next = read_thread(&mut conn, &b, viewer).await.unwrap().note.renote.unwrap();
    assert_eq!(next.id, c);
    assert!(!next.has_nested_quote);

    let boost = renote_local(&mut conn, outer, &b, Visibility::Public, "renote-local:chain-boost", None).await.unwrap();
    let query = visible_notes(viewer).filter(notes::id.eq_any([a.clone(), boost.clone()]));
    let mixed = page(&mut conn, query, None, viewer).await.unwrap().items;
    let share = mixed.iter().find(|note| note.id == boost).unwrap();
    assert_eq!(share.renote_target.as_ref().unwrap().id, b);
    assert!(share.renote.as_ref().unwrap().html.is_none());
    assert_eq!(mixed.iter().find(|note| note.id == a).unwrap().renote.as_ref().unwrap().html.as_ref(), Some(&body));

    crate::server::polls::create(&mut conn, &b, &PollDraft {
        choices: vec!["hidden poll A".into(), "hidden poll B".into()], ..Default::default()
    }).await.unwrap();
    diesel::update(notes::table.find(&b)).set(notes::cw.eq("content warning")).execute(&mut conn).await.unwrap();
    let cw = read_thread(&mut conn, &a, viewer).await.unwrap().note.renote.unwrap();
    assert_eq!(cw.excerpt, "content warning");
    assert!(cw.html.is_none() && cw.title.is_none() && !cw.poll && !cw.has_nested_quote);
    assert!(cw.excerpt_emojis.is_empty() && !cw.remote_emojis);

    // The target author could still read their own followers-only note; that
    // does not make it eligible for a public quote preview.
    diesel::update(notes::table.find(&b)).set(notes::visibility.eq("followers")).execute(&mut conn).await.unwrap();
    assert!(read_thread(&mut conn, &a, Some(inner)).await.unwrap().note.renote.is_none());
    diesel::update(notes::table.find(&b)).set(notes::visibility.eq("public")).execute(&mut conn).await.unwrap();
    diesel::insert_into(blocks::table).values((blocks::blocker_id.eq(inner), blocks::blocked_id.eq(outer)))
        .execute(&mut conn).await.unwrap();
    assert!(read_thread(&mut conn, &a, None).await.unwrap().note.renote.is_none());
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL and FEDERATION_ENABLED=true"]
async fn remote_quote_uses_retained_body_even_without_excerpt_shortcodes() {
    let writer = "quote_html_writer";
    let peer = "quote_html_peer";
    let b = "quote_html_b";
    let mut conn = database(&[(writer, None), (peer, Some("peer.example"))]).await;
    diesel::insert_into(federation_actors::table).values((federation_actors::account_id.eq(peer),
        federation_actors::actor_uri.eq("https://peer.example/users/peer"),
        federation_actors::inbox_uri.eq("https://peer.example/inbox"), federation_actors::raw_json.eq(json!({})),
    )).execute(&mut conn).await.unwrap();
    // The plain renderer includes image alt text and link footnotes; the safe
    // rich body drops this non-emoji image, exposing an emoji outside the plain prefix.
    let html = format!("<p><a href='/yaml/yamlscript'>リポジトリ</a></p><p><img src='/ignored' alt='{}'>日本語の段落 :quote_cat:<script>bad script</script></p>", "x".repeat(300));
    let fallback = html2text::from_read(html.as_bytes(), crate::server::federation::receive::NOTE_HTML_WIDTH).unwrap();
    let fallback = fallback.trim_end();
    let prefix: String = fallback.chars().take(280).collect();
    assert!(!prefix.contains(':') && fallback.contains(":quote_cat:"));
    diesel::insert_into(notes::table).values((notes::id.eq(b), notes::author_id.eq(peer), notes::audience_id.eq(peer),
        notes::text.eq(fallback), notes::visibility.eq("public"), notes::request_id.eq(b), notes::is_mfm.eq(false),
        notes::local_author.eq(false))).execute(&mut conn).await.unwrap();

    let raw = json!({
        "content": html,
        "tag": [{"type":"Emoji", "name":":quote_cat:", "id":"https://peer.example/emojis/quote_cat",
            "icon":{"type":"Image", "url":"https://cdn.example/cat.png"}}]
    });
    diesel::insert_into(federation_objects::table).values((federation_objects::note_id.eq(b),
        federation_objects::actor_id.eq(peer), federation_objects::object_uri.eq("https://peer.example/notes/b"),
        federation_objects::raw_json.eq(&raw))).execute(&mut conn).await.unwrap();
    let a = publish(&mut conn, writer, "remote-quote-a", "Shared remote link".into(), Some(b)).await;
    let preview = read_thread(&mut conn, &a, Some(writer)).await.unwrap().note.renote.unwrap();
    assert_eq!(preview.id, b);
    assert!(preview.remote_emojis && preview.excerpt_emojis.is_empty());
    let body = preview.html.unwrap();
    assert_eq!(body.link_urls(), ["https://peer.example/yaml/yamlscript"]);
    let [HtmlBlock::Paragraph { children: link }, HtmlBlock::Paragraph { children: text }] = body.blocks.as_slice()
        else { panic!("missing original paragraphs: {body:?}") };
    assert!(matches!(&link[..], [HtmlInline::Link { children, .. }] if children == &[HtmlInline::Text("リポジトリ".into())]));
    assert_eq!(text, &[HtmlInline::Text("日本語の段落 ".into()), HtmlInline::Emoji { name: "quote_cat".into() }]);

    let mut plain = raw;
    plain["mediaType"] = json!("text/plain");
    diesel::update(federation_objects::table.filter(federation_objects::note_id.eq(b)))
        .set(federation_objects::raw_json.eq(plain)).execute(&mut conn).await.unwrap();
    let preview = read_thread(&mut conn, &a, Some(writer)).await.unwrap().note.renote.unwrap();
    assert!(preview.html.is_none());
    assert_eq!(preview.excerpt, prefix);
}
