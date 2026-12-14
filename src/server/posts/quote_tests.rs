use super::{
    publication::{self, validate_note},
    renotes::renote_local,
    revisions,
    thread::read_thread,
};
use crate::models::{
    compose::{CreateNote, PollDraft, QuoteComposerSettings},
    note::{Note, ReplyParentBody, Visibility, REPLY_EXCERPT_CHARS},
    note_html::{HtmlBlock, HtmlInline},
    note_id::note_path_id,
};
use crate::server::{
    db::{self, TransactionError},
    feeds::{global, local_notes, page, page_global},
    note_access::visible_notes,
    schema::{accounts, blocks, custom_emojis, federation_actors, federation_objects, notes},
};
use clap::Parser;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde_json::json;

async fn database(authors: &[(&str, Option<&str>)]) -> AsyncPgConnection {
    crate::server::CONFIG.get_or_init(|| {
        crate::server::config::Config::parse_from(["test", "--federation-enabled"])
    });
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values(
            authors
                .iter()
                .map(|&(id, host)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(id),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(host),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(&mut conn)
        .await
        .unwrap();
    conn
}

async fn publish(
    conn: &mut AsyncPgConnection,
    author: &str,
    key: &str,
    text: String,
    target: Option<&str>,
) -> String {
    let input = CreateNote {
        text,
        quote_id: target.map(str::to_owned),
        allow_quotes: Some(true),
        request_id: key.to_owned(),
        ..Default::default()
    };
    let prepared = publication::Prepared {
        input,
        mentions: Vec::new(),
        execution: None,
    };
    publication::create_prepared_locked(conn, author, prepared)
        .await
        .unwrap()
}

async fn publish_input(
    conn: &mut AsyncPgConnection,
    author: &str,
    payload: serde_json::Value,
) -> Result<Note, TransactionError> {
    let input = serde_json::from_value::<CreateNote>(payload).unwrap();
    validate_note(&input)?;
    let prepared = publication::Prepared {
        input,
        mentions: Vec::new(),
        execution: None,
    };
    let id = conn
        .transaction(async |conn| publication::create_prepared_locked(conn, author, prepared).await)
        .await?;
    Ok(publication::read_created(conn, author, &id).await?)
}

fn input(key: &str, visibility: Visibility) -> serde_json::Value {
    json!({"request_id": key, "text": key, "attachment_ids": [], "visibility": visibility})
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn remembers_successful_public_or_home_quote_choices_per_account() {
    let author = "quote_preference_writer";
    let other = "quote_preference_other";
    let mut conn = database(&[(author, None), (other, None)]).await;
    let fresh = QuoteComposerSettings {
        allow_quotes: true,
        notice_dismissed: false,
    };
    assert_eq!(
        publication::quote_composer_settings(&mut conn, author)
            .await
            .unwrap(),
        fresh
    );
    let home = publish_input(&mut conn, author, input("first home", Visibility::Home))
        .await
        .unwrap();
    let public = publish_input(&mut conn, other, input("first public", Visibility::Public))
        .await
        .unwrap();
    assert!(home.allow_quotes && public.allow_quotes);

    let mut opt_out = input("opt out", Visibility::Home);
    opt_out["allow_quotes"] = json!(false);
    let saved = publish_input(&mut conn, author, opt_out.clone())
        .await
        .unwrap();
    assert!(!saved.allow_quotes);
    assert!(
        !publish_input(&mut conn, author, input("next public", Visibility::Public))
            .await
            .unwrap()
            .allow_quotes
    );

    for (name, visibility) in [
        ("followers", Visibility::Followers),
        ("direct", Visibility::Specified),
    ] {
        let mut hidden = input(name, visibility);
        hidden["allow_quotes"] = json!(true);
        if visibility == Visibility::Specified {
            hidden["recipient_handles"] = json!([other]);
        }
        let restricted = publish_input(&mut conn, author, hidden).await.unwrap();
        assert!(!restricted.allow_quotes);
        let mut impossible = input("quote restricted original", Visibility::Home);
        impossible["quote_id"] = json!(restricted.id);
        assert!(publish_input(&mut conn, author, impossible).await.is_err());
    }
    let mut rejected = input("missing quoted note", Visibility::Home);
    rejected["quote_id"] = json!("no_such_quote");
    rejected["allow_quotes"] = json!(true);
    assert!(publish_input(&mut conn, author, rejected).await.is_err());
    assert_eq!(
        publication::quote_composer_settings(&mut conn, author)
            .await
            .unwrap(),
        QuoteComposerSettings {
            allow_quotes: false,
            notice_dismissed: false
        }
    );

    publication::dismiss_quote_notice(&mut conn, author)
        .await
        .unwrap();
    publication::dismiss_quote_notice(&mut conn, author)
        .await
        .unwrap();
    assert_eq!(
        publication::quote_composer_settings(&mut conn, author)
            .await
            .unwrap(),
        QuoteComposerSettings {
            allow_quotes: false,
            notice_dismissed: true
        }
    );
    assert_eq!(
        publication::quote_composer_settings(&mut conn, other)
            .await
            .unwrap(),
        fresh
    );
    assert!(
        read_thread(&mut conn, &home.id, Some(author))
            .await
            .unwrap()
            .note
            .allow_quotes
    );

    let mut opt_in = input("opt back in", Visibility::Public);
    opt_in["allow_quotes"] = json!(true);
    assert!(
        publish_input(&mut conn, author, opt_in)
            .await
            .unwrap()
            .allow_quotes
    );
    let replay = publish_input(&mut conn, author, opt_out).await.unwrap();
    assert_eq!(replay.id, saved.id);
    assert!(!replay.allow_quotes);
    assert_eq!(
        publication::quote_composer_settings(&mut conn, author)
            .await
            .unwrap(),
        QuoteComposerSettings {
            allow_quotes: true,
            notice_dismissed: true
        }
    );
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn home_quote_permission_is_owned_and_context_only() {
    let author = "quote_home_author";
    let other = "quote_home_other";
    let mut conn = database(&[(author, None), (other, None)]).await;
    let mut original_input = input("unlisted original", Visibility::Home);
    original_input["allow_quotes"] = json!(false);
    let original = publish_input(&mut conn, author, original_input)
        .await
        .unwrap();
    let mut quote_input = input("without permission", Visibility::Home);
    quote_input["quote_id"] = json!(original.id);
    let fallback = publish_input(&mut conn, other, quote_input.clone())
        .await
        .unwrap();
    assert!(!fallback.has_renote);
    assert!(fallback
        .text
        .contains(&format!("/notes/{}", original.public_id)));

    let mut owner_quoted = input("self quote", Visibility::Home);
    owner_quoted["quote_id"] = json!(original.id);
    assert_eq!(
        publish_input(&mut conn, author, owner_quoted)
            .await
            .unwrap()
            .renote
            .unwrap()
            .id,
        original.id
    );
    let edit_permission = |user_id, revision| {
        let original = &original;
        async move |conn: &mut AsyncPgConnection| {
            revisions::edit_locked(
                conn,
                user_id,
                &original.id,
                revisions::EditData {
                    expected_revision: revision,
                    body: &original.text,
                    cw: None,
                    allow_quotes: Some(true),
                    execution: None,
                },
            )
            .await
        }
    };
    assert!(conn.transaction(edit_permission(other, 0)).await.is_err());
    conn.transaction(edit_permission(author, 0)).await.unwrap();
    let edited = read_thread(&mut conn, &original.public_id, None)
        .await
        .unwrap()
        .note;
    assert_eq!(
        (edited.id, edited.visibility, edited.allow_quotes),
        (original.id.clone(), Visibility::Home, true)
    );
    assert!(
        !publication::quote_composer_settings(&mut conn, author)
            .await
            .unwrap()
            .allow_quotes
    );
    assert!(conn.transaction(edit_permission(author, 0)).await.is_err());

    quote_input["request_id"] = json!("home quote now allowed");
    let home_quote = publish_input(&mut conn, other, quote_input.clone())
        .await
        .unwrap();
    assert_eq!(home_quote.renote.unwrap().id, original.id);
    quote_input["request_id"] = json!("public quote now allowed");
    quote_input["visibility"] = json!(Visibility::Public);
    let public_quote = publish_input(&mut conn, other, quote_input).await.unwrap();
    let guest = read_thread(&mut conn, &public_quote.public_id, None)
        .await
        .unwrap()
        .note;
    assert_eq!(guest.renote.unwrap().id, original.id);

    let local = page(&mut conn, local_notes(other, None), None, Some(other))
        .await
        .unwrap();
    assert!(!local.items.iter().any(|note| note.id == original.id));
    let local_quote = local
        .items
        .iter()
        .find(|note| note.id == public_quote.id)
        .unwrap();
    assert_eq!(local_quote.renote.as_ref().unwrap().id, original.id);

    assert!(!global::event_candidate(&mut conn, &original.id)
        .await
        .unwrap());
    assert!(!global::event_candidate(&mut conn, &home_quote.id)
        .await
        .unwrap());
    let global = page_global(&mut conn, other, None, None).await.unwrap();
    assert!(!global.items.iter().any(|note| note.id == original.id));
    let quote = global
        .items
        .iter()
        .find(|note| note.id == public_quote.id)
        .unwrap();
    assert_eq!(quote.renote.as_ref().unwrap().id, original.id);
    assert!(quote.renote_target.is_none());

    diesel::insert_into(blocks::table)
        .values((blocks::blocker_id.eq(author), blocks::blocked_id.eq(other)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(read_thread(&mut conn, &public_quote.public_id, None)
        .await
        .unwrap()
        .note
        .renote
        .is_none());
    diesel::delete(
        blocks::table
            .filter(blocks::blocker_id.eq(author))
            .filter(blocks::blocked_id.eq(other)),
    )
    .execute(&mut conn)
    .await
    .unwrap();
    diesel::update(notes::table.find(&original.id))
        .set(notes::deleted_at.eq(diesel::dsl::now))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(read_thread(&mut conn, &public_quote.public_id, None)
        .await
        .unwrap()
        .note
        .renote
        .is_none());
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn published_quotes_stop_after_one_visible_original() {
    let outer = "quote_chain_outer";
    let inner = "quote_chain_inner";
    let viewer = Some(outer);
    let mut conn = database(&[(outer, None), (inner, None)]).await;
    diesel::insert_into(custom_emojis::table)
        .values((
            custom_emojis::name.eq("quote_cat"),
            custom_emojis::mime_type.eq("image/png"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let c = publish(
        &mut conn,
        outer,
        "chain-c",
        "only after navigation".into(),
        None,
    )
    .await;
    diesel::update(notes::table.find(&c))
        .set(notes::visibility.eq("home"))
        .execute(&mut conn)
        .await
        .unwrap();
    let url = "https://github.com/yaml/yamlscript";
    let text = format!(
        "日本語の段落 :quote_cat:\n\n{} [source]({url})",
        "あ".repeat(240)
    );
    let b = publish(&mut conn, inner, "chain-b", text, Some(&c)).await;
    let a = publish(
        &mut conn,
        outer,
        "chain-a",
        "Quoted conversation".into(),
        Some(&b),
    )
    .await;
    let current = read_thread(&mut conn, &a, viewer).await.unwrap();
    let wire = serde_json::to_string(&current).unwrap();
    assert!(
        !wire.contains(&c)
            && !wire.contains(&note_path_id(&c))
            && !wire.contains("only after navigation")
    );

    let preview = current.note.renote.unwrap();
    assert_eq!(preview.id, b);
    assert!(preview.has_nested_quote);
    let body = preview.html.unwrap();
    assert_eq!(body.link_urls(), [url]);
    assert!(preview
        .excerpt_emojis
        .iter()
        .any(|emoji| emoji.name == "quote_cat"));
    assert!(!preview.remote_emojis);
    let next = read_thread(&mut conn, &b, viewer)
        .await
        .unwrap()
        .note
        .renote
        .unwrap();
    assert_eq!(next.id, c);
    assert!(!next.has_nested_quote);

    let boost = renote_local(
        &mut conn,
        outer,
        &b,
        Visibility::Public,
        "renote-local:chain-boost",
        None,
    )
    .await
    .unwrap();
    let query = visible_notes(viewer).filter(notes::id.eq_any([a.clone(), boost.clone()]));
    let mixed = page(&mut conn, query, None, viewer).await.unwrap().items;
    let share = mixed.iter().find(|note| note.id == boost).unwrap();
    assert_eq!(share.renote_target.as_ref().unwrap().id, b);
    assert!(share.renote.as_ref().unwrap().html.is_none());
    assert_eq!(
        mixed
            .iter()
            .find(|note| note.id == a)
            .unwrap()
            .renote
            .as_ref()
            .unwrap()
            .html
            .as_ref(),
        Some(&body)
    );

    crate::server::polls::create(
        &mut conn,
        &b,
        &PollDraft {
            choices: vec!["hidden poll A".into(), "hidden poll B".into()],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    diesel::update(notes::table.find(&b))
        .set(notes::cw.eq("content warning"))
        .execute(&mut conn)
        .await
        .unwrap();
    let cw = read_thread(&mut conn, &a, viewer)
        .await
        .unwrap()
        .note
        .renote
        .unwrap();
    assert_eq!(cw.excerpt, "content warning");
    assert!(cw.html.is_none() && cw.title.is_none() && !cw.poll && !cw.has_nested_quote);
    assert!(cw.excerpt_emojis.is_empty() && !cw.remote_emojis);

    // The target author could still read their own followers-only note; that
    // does not make it eligible for a public quote preview.
    diesel::update(notes::table.find(&b))
        .set(notes::visibility.eq("followers"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(read_thread(&mut conn, &a, Some(inner))
        .await
        .unwrap()
        .note
        .renote
        .is_none());
    diesel::update(notes::table.find(&b))
        .set(notes::visibility.eq("public"))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(blocks::table)
        .values((blocks::blocker_id.eq(inner), blocks::blocked_id.eq(outer)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(read_thread(&mut conn, &a, None)
        .await
        .unwrap()
        .note
        .renote
        .is_none());
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL and FEDERATION_ENABLED=true"]
async fn long_remote_note_keeps_its_local_quote_and_reply_previews() {
    let writer = "quote_html_writer";
    let peer = "quote_html_peer";
    let b = "quote_html_b";
    let mut conn = database(&[(writer, None), (peer, Some("peer.example"))]).await;
    diesel::insert_into(federation_actors::table)
        .values((
            federation_actors::account_id.eq(peer),
            federation_actors::actor_uri.eq("https://peer.example/users/peer"),
            federation_actors::inbox_uri.eq("https://peer.example/inbox"),
            federation_actors::raw_json.eq(json!({})),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    // The plain renderer includes image alt text and link footnotes; the safe
    // rich body drops this non-emoji image, exposing an emoji outside the plain prefix.
    let continuation = format!("<p>{}</p>", "다음 문장. ".repeat(90)).repeat(10);
    let html = format!("<p><a href='/yaml/yamlscript'>リポジトリ</a></p><p><img src='/ignored' alt='{}'>日本語の段落 :quote_cat:<script>bad script</script></p>{continuation}<!--{}-->", "x".repeat(300), "x".repeat(100_000));
    let fallback = crate::models::note_html::text::note(&html).unwrap();
    let prefix: String = fallback.chars().take(280).collect();
    assert!(!prefix.contains(':') && fallback.contains(":quote_cat:"));
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(b),
            notes::author_id.eq(peer),
            notes::audience_id.eq(peer),
            notes::text.eq(&fallback),
            notes::visibility.eq("public"),
            notes::request_id.eq(b),
            notes::is_mfm.eq(false),
            notes::local_author.eq(false),
        ))
        .execute(&mut conn)
        .await
        .unwrap();

    let raw = json!({
        "content": html,
        "tag": [{"type":"Emoji", "name":":quote_cat:", "id":"https://peer.example/emojis/quote_cat",
            "icon":{"type":"Image", "url":"https://cdn.example/cat.png"}}]
    });
    diesel::insert_into(federation_objects::table)
        .values((
            federation_objects::note_id.eq(b),
            federation_objects::actor_id.eq(peer),
            federation_objects::object_uri.eq("https://peer.example/notes/b"),
            federation_objects::raw_json.eq(&raw),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    let a = publish(
        &mut conn,
        writer,
        "remote-quote-a",
        "Shared remote link".into(),
        Some(b),
    )
    .await;
    let preview = read_thread(&mut conn, &a, Some(writer))
        .await
        .unwrap()
        .note
        .renote
        .unwrap();
    assert_eq!(preview.id, b);
    assert!(preview.remote_emojis && preview.excerpt_emojis.is_empty());
    let body = preview.html.unwrap();
    assert_eq!(body.link_urls(), ["https://peer.example/yaml/yamlscript"]);
    let [HtmlBlock::Paragraph { children: link }, HtmlBlock::Paragraph { children: text }, ..] =
        body.blocks.as_slice()
    else {
        panic!("missing original paragraphs: {body:?}")
    };
    assert!(
        matches!(&link[..], [HtmlInline::Link { children, .. }] if children == &[HtmlInline::Text("リポジトリ".into())])
    );
    assert_eq!(
        text,
        &[
            HtmlInline::Text("日本語の段落 ".into()),
            HtmlInline::Emoji {
                name: "quote_cat".into()
            }
        ]
    );

    let mut reply = input("reply to the long remote note", Visibility::Home);
    reply["reply_to"] = json!(b);
    let reply = publish_input(&mut conn, writer, reply).await.unwrap();
    let parent = read_thread(&mut conn, &reply.id, Some(writer))
        .await
        .unwrap()
        .note
        .reply_parent
        .unwrap();
    assert_eq!(parent.id, b);
    assert_eq!(
        parent.body,
        ReplyParentBody::Text(fallback.chars().take(REPLY_EXCERPT_CHARS).collect())
    );

    let mut plain = raw;
    plain["mediaType"] = json!("text/plain");
    diesel::update(federation_objects::table.filter(federation_objects::note_id.eq(b)))
        .set(federation_objects::raw_json.eq(plain))
        .execute(&mut conn)
        .await
        .unwrap();
    let preview = read_thread(&mut conn, &a, Some(writer))
        .await
        .unwrap()
        .note
        .renote
        .unwrap();
    assert!(preview.html.is_none());
    assert_eq!(preview.excerpt, prefix);
}
