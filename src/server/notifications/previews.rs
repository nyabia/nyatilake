use crate::server::{db, emojis, note_access::visible_notes};
use crate::{
    models::{
        emoji::is_emoji_name,
        note_html::{text::LEGACY_STRIKE, HtmlBlock},
        note_id::note_path_id,
        notifications::{NotificationBody, NotificationNote},
    },
    server::schema::{accounts, notes},
};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::{BTreeMap, HashSet};

#[derive(Queryable, Selectable)]
#[diesel(table_name = notes)]
struct Subject {
    id: String,
    misskey_id: Option<String>,
    author_id: String,
    text: String,
    is_mfm: bool,
    cw: Option<String>,
}

pub(super) async fn batch(
    conn: &mut AsyncPgConnection,
    ids: &[&str],
    viewer: &str,
) -> Result<BTreeMap<String, NotificationNote>, ServerFnError> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let subjects = visible_notes(Some(viewer))
        .filter(notes::id.eq_any(ids))
        .select(Subject::as_select())
        .load::<Subject>(conn)
        .await
        .map_err(db::internal)?;
    let authors: Vec<_> = subjects
        .iter()
        .map(|subject| subject.author_id.as_str())
        .collect();
    let author_display = accounts::table
        .filter(accounts::id.eq_any(authors))
        .select((
            accounts::id,
            accounts::host.is_null(),
            accounts::extension_properties,
        ))
        .load::<(String, bool, serde_json::Value)>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .map(|(id, local, props)| {
            (
                id,
                (
                    local,
                    crate::server::federation::properties::public_projection(&props),
                ),
            )
        })
        .collect::<std::collections::HashMap<_, _>>();

    let candidates: Vec<_> = subjects.iter().map(Subject::emoji_names).collect();
    let mut local_names: Vec<_> = subjects
        .iter()
        .zip(&candidates)
        .filter(|(subject, _)| author_display[&subject.author_id].0)
        .flat_map(|(_, names)| names.iter().map(String::as_str))
        .collect();
    local_names.sort_unstable();
    local_names.dedup();
    let local_icons = emojis::matching_names(conn, &local_names)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect::<HashSet<_>>();

    let remote_ids: Vec<_> = subjects
        .iter()
        .zip(&candidates)
        .filter(|(subject, names)| match &subject.cw {
            Some(cw) => cw.contains(LEGACY_STRIKE),
            None => !subject.is_mfm || !names.is_empty(),
        })
        .filter(|(subject, _)| !author_display[&subject.author_id].0)
        .map(|(subject, _)| subject.id.as_str())
        .collect();
    let mut remote = emojis::body::by_note(conn, &remote_ids)
        .await
        .map_err(db::internal)?;

    Ok(subjects
        .into_iter()
        .zip(candidates)
        .map(|(subject, names)| {
            let source = remote.remove(&subject.id);
            let (local, properties) = &author_display[&subject.author_id];
            subject.project(*local, properties.clone(), source, &local_icons, names)
        })
        .collect())
}

impl Subject {
    fn emoji_names(&self) -> Vec<String> {
        if self.cw.is_some() || !self.is_mfm || !self.text.contains(':') {
            return Vec::new();
        }
        nyatilake_mfm::custom_emoji_names(&nyatilake_mfm::parse(&self.text))
            .into_iter()
            .filter(|name| is_emoji_name(name))
            .map(str::to_owned)
            .collect()
    }

    fn project(
        self,
        local: bool,
        extension_properties: BTreeMap<String, serde_json::Value>,
        source: Option<emojis::body::Resolved>,
        local_icons: &HashSet<String>,
        mut names: Vec<String>,
    ) -> (String, NotificationNote) {
        let public_id = self.misskey_id.unwrap_or_else(|| note_path_id(&self.id));
        let body = if let Some(title) = self.cw {
            NotificationBody::Warning(
                source
                    .and_then(|body| body.restored_warning)
                    .unwrap_or(title),
            )
        } else if self.is_mfm {
            names.retain(|name| {
                if local {
                    local_icons.contains(name)
                } else {
                    source
                        .as_ref()
                        .is_some_and(|source| source.names.contains(name))
                }
            });
            NotificationBody::Mfm {
                text: self.text,
                emojis: names,
            }
        } else {
            plain_or_html_body(self.text, source)
        };
        (
            self.id,
            NotificationNote {
                public_id,
                remote: !local,
                extension_properties,
                body,
            },
        )
    }
}

fn plain_or_html_body(
    mut text: String,
    source: Option<emojis::body::Resolved>,
) -> NotificationBody {
    let mut emojis = Vec::new();
    if let Some(source) = source {
        if let Some(mut body) = source.body {
            // An unresolved quote's URL is not a notification preview of its target.
            body.blocks
                .retain(|block| !matches!(block, HtmlBlock::Source { .. }));
            return NotificationBody::Html(body);
        }
        if let Some(restored) = source.restored_text {
            text = restored;
        }
        if let Some((plain, _)) = text
            .rsplit_once("\n\n")
            .filter(|(_, tail)| nyatilake_mfm::is_safe_url(tail))
        {
            text.truncate(plain.len());
        }
        emojis = source.html_emojis;
    }

    if let Some((end, _)) = text.char_indices().nth(280) {
        text.truncate(end);
    }
    emojis.retain(|emoji| {
        text.get(emoji.start..)
            .is_some_and(|suffix| suffix.starts_with(&emoji.token()))
    });
    NotificationBody::Plain { text, emojis }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::note_html::{HtmlBody, HtmlInline};

    fn subject(text: &str, is_mfm: bool, cw: Option<&str>) -> Subject {
        Subject {
            id: "note".into(),
            misskey_id: None,
            author_id: "author".into(),
            text: text.into(),
            is_mfm,
            cw: cw.map(str::to_owned),
        }
    }

    #[test]
    fn warned_notification_never_serializes_body() {
        let subject = subject("$[spin :secret:]", true, Some("<b>스포일러</b>"));
        let names = subject.emoji_names();
        let (_, preview) = subject.project(true, BTreeMap::new(), None, &HashSet::new(), names);
        let value = serde_json::to_value(preview).unwrap();
        assert_eq!(
            value["body"],
            serde_json::json!({"warning": "<b>스포일러</b>"})
        );
        assert!(!value.to_string().contains("secret"));
    }

    #[test]
    fn mfm_preview_preserves_syntax_and_only_resolves_allowed_names() {
        let text = "$[tada **:cat:**] `:code:` :unknown:";
        let local = HashSet::from(["cat".into(), "code".into()]);
        let subject = subject(text, true, None);
        let names = subject.emoji_names();
        let (_, preview) = subject.project(true, BTreeMap::new(), None, &local, names);
        assert_eq!(
            preview.body,
            NotificationBody::Mfm {
                text: text.into(),
                emojis: vec!["cat".into()]
            }
        );
    }

    #[test]
    fn html_preview_preserves_the_typed_body_but_not_an_unresolved_quote_url() {
        let paragraph = HtmlBlock::Paragraph {
            children: vec![HtmlInline::Bold(vec![HtmlInline::Emoji {
                name: "nyan".into(),
            }])],
        };
        let source = emojis::body::Resolved {
            restored_text: None,
            restored_warning: None,
            names: HashSet::from(["nyan".into()]),
            html_emojis: Vec::new(),
            body: Some(HtmlBody {
                blocks: vec![
                    paragraph.clone(),
                    HtmlBlock::Source {
                        url: "https://peer.example/hidden".into(),
                    },
                ],
            }),
            mfm_mention_urls: Default::default(),
            mfm_mention_aliases: Default::default(),
        };
        let (_, preview) = subject("flattened", false, None).project(
            false,
            BTreeMap::new(),
            Some(source),
            &HashSet::new(),
            Vec::new(),
        );
        assert!(preview.remote);
        assert_eq!(
            preview.body,
            NotificationBody::Html(HtmlBody {
                blocks: vec![paragraph]
            })
        );
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn mixed_notification_page_hydrates_visible_full_notes_and_legacy_previews() {
        use super::super::{hydrate_notifications, unread_for, visible_notifications, NoticeRow};
        use crate::models::notifications::NotificationPage;
        use crate::server::schema::{blocks, mutes, notifications as notices};
        use chrono::Utc;
        use clap::Parser;
        use diesel_async::AsyncConnection;

        async fn visible_rows(conn: &mut AsyncPgConnection) -> Vec<NoticeRow> {
            visible_notifications("np_reader")
                .order(notices::id.asc())
                .select(NoticeRow::as_select())
                .load(conn)
                .await
                .unwrap()
        }

        async fn page(conn: &mut AsyncPgConnection) -> NotificationPage {
            let rows = visible_rows(conn).await;
            hydrate_notifications(conn, rows, "np_reader", None)
                .await
                .unwrap()
        }

        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        diesel::insert_into(accounts::table)
            .values(
                ["np_reader", "np_actor", "np_blocked", "np_muted"].map(|id| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(id),
                        accounts::password_hash.eq("!"),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        let cat = "https://misskey-hub.net/ns#isCat";
        let properties = serde_json::json!({(cat): true});
        diesel::update(accounts::table.find("np_reader"))
            .set(accounts::extension_properties.eq(&properties))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(blocks::table)
            .values((
                blocks::blocker_id.eq("np_reader"),
                blocks::blocked_id.eq("np_blocked"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(mutes::table)
            .values((
                mutes::muter_id.eq("np_reader"),
                mutes::muted_id.eq("np_muted"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let reply_body = "CW_BODY\n".repeat(60);
        diesel::insert_into(notes::table)
            .values(
                [
                    ("np_public", "np_reader", "public", "$[tada **공개**]", None),
                    ("np_quote_source", "np_reader", "home", "SOURCE_ONLY", None),
                    ("np_quoted", "np_actor", "public", "Quoting comment", None),
                    (
                        "np_quote_only",
                        "np_actor",
                        "public",
                        "Another quotation",
                        None,
                    ),
                    (
                        "np_warned",
                        "np_actor",
                        "public",
                        reply_body.as_str(),
                        Some("스포일러"),
                    ),
                    ("np_private", "np_actor", "specified", "PRIVATE_BODY", None),
                    (
                        "np_blocked_note",
                        "np_blocked",
                        "public",
                        "BLOCKED_BODY",
                        None,
                    ),
                    (
                        "np_deleted_note",
                        "np_actor",
                        "public",
                        "DELETED_BODY",
                        None,
                    ),
                    ("np_muted_note", "np_muted", "public", "MUTED_BODY", None),
                ]
                .map(|(id, author, visibility, text, cw)| {
                    (
                        notes::id.eq(id),
                        notes::author_id.eq(author),
                        notes::audience_id.eq(author),
                        notes::visibility.eq(visibility),
                        notes::text.eq(text.to_owned()),
                        notes::cw.eq(cw),
                        notes::request_id.eq(id),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(notes::table.filter(notes::id.eq_any(["np_warned", "np_quoted"])))
            .set(notes::reply_to.eq("np_public"))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(notes::table.filter(notes::id.eq_any([
            "np_quoted",
            "np_quote_only",
            "np_private",
            "np_blocked_note",
            "np_deleted_note",
            "np_muted_note",
        ])))
        .set(notes::renote_of.eq("np_quote_source"))
        .execute(&mut conn)
        .await
        .unwrap();
        diesel::update(notes::table.find("np_deleted_note"))
            .set(notes::deleted_at.eq(Utc::now()))
            .execute(&mut conn)
            .await
            .unwrap();

        let rows = [
            ("np_actor", "reaction", "np_public", "❤️"),
            ("np_actor", "renote", "np_public", ""),
            ("np_actor", "reply", "np_warned", ""),
            ("np_actor", "reply", "np_quoted", ""),
            ("np_actor", "quote", "np_quoted", ""),
            ("np_actor", "quote", "np_quote_only", ""),
            ("np_actor", "mention", "np_quoted", ""),
            ("np_muted", "reaction", "np_quoted", "👋"),
            ("np_actor", "reaction", "np_quoted", "👍"),
            ("np_actor", "quote", "np_private", ""),
            ("np_actor", "quote", "np_blocked_note", ""),
            ("np_actor", "quote", "np_deleted_note", ""),
            ("np_muted", "quote", "np_muted_note", ""),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (actor, kind, id, detail))| {
            (
                notices::id.eq(format!("np_notice_{index:02}")),
                notices::account_id.eq("np_reader"),
                notices::actor_id.eq(actor),
                notices::kind.eq(kind),
                notices::note_id.eq(id),
                notices::detail.eq(detail),
            )
        })
        .collect::<Vec<_>>();
        diesel::insert_into(notices::table)
            .values(rows)
            .execute(&mut conn)
            .await
            .unwrap();
        let initial = page(&mut conn).await;
        assert_eq!(
            initial
                .items
                .iter()
                .map(|item| item.kind.as_str())
                .collect::<Vec<_>>(),
            ["reaction", "renote", "reply", "reply", "quote", "quote", "mention", "reaction"]
        );
        assert_eq!(initial.items[0].reaction.as_deref(), Some("❤️"));
        assert_eq!(initial.items[7].reaction.as_deref(), Some("👍"));
        assert_eq!(
            initial.notes.keys().map(String::as_str).collect::<Vec<_>>(),
            ["np_public", "np_quote_only", "np_quoted"]
        );
        assert!(
            matches!(&initial.notes["np_public"].body, NotificationBody::Mfm { text, .. } if text == "$[tada **공개**]")
        );
        assert_eq!(
            initial.notes["np_public"].extension_properties.get(cat),
            Some(&serde_json::Value::Bool(true))
        );
        assert!(!initial.items[0]
            .actor
            .extension_properties
            .contains_key(cat));
        assert_eq!(
            initial
                .reply_notes
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["np_quoted", "np_warned"]
        );
        let reply = &initial.reply_notes["np_warned"];
        assert_eq!(reply.reply_to.as_deref(), Some("np_public"));
        assert_eq!(reply.cw.as_deref(), Some("스포일러"));
        assert_eq!(reply.text, reply_body);
        assert_eq!(
            initial.notes["np_quote_only"].body,
            NotificationBody::Mfm {
                text: "Another quotation".into(),
                emojis: Vec::new(),
            }
        );
        assert_eq!(
            initial
                .quote_notes
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["np_quote_only", "np_quoted"]
        );
        let quote = &initial.quote_notes["np_quoted"];
        assert_eq!(quote, &initial.reply_notes["np_quoted"]);
        let quoted = quote.renote.as_ref().unwrap();
        assert_eq!(quoted.id, "np_quote_source");
        assert_eq!(quoted.excerpt, "SOURCE_ONLY");
        let wire = serde_json::to_string(&initial).unwrap();
        assert!(
            !["PRIVATE_BODY", "BLOCKED_BODY", "DELETED_BODY", "MUTED_BODY"]
                .into_iter()
                .any(|marker| wire.contains(marker))
        );

        // Even the original author cannot see a private quote preview.
        diesel::update(notes::table.find("np_quote_source"))
            .set(notes::visibility.eq("followers"))
            .execute(&mut conn)
            .await
            .unwrap();
        let private = page(&mut conn).await;
        assert!(private.items.iter().any(|item| item.kind == "quote"));
        assert!(private.quote_notes["np_quoted"].renote.is_none());
        assert_eq!(
            private.notes["np_quote_only"],
            initial.notes["np_quote_only"]
        );
        let wire = serde_json::to_string(&private).unwrap();
        assert!(!wire.contains("np_quote_source") && !wire.contains("SOURCE_ONLY"));

        // Simulate withdrawal after notice selection, while other events remain readable.
        let selected = visible_rows(&mut conn).await;
        diesel::update(notes::table.filter(notes::id.eq_any(["np_quoted", "np_quote_only"])))
            .set(notes::renote_of.eq(None::<&str>))
            .execute(&mut conn)
            .await
            .unwrap();
        let withdrawn = hydrate_notifications(&mut conn, selected, "np_reader", None)
            .await
            .unwrap();
        assert!(!withdrawn.items.iter().any(|item| item.kind == "quote"));
        assert!(withdrawn.quote_notes.is_empty());
        assert_eq!(withdrawn.reply_notes["np_quoted"].text, "Quoting comment");
        assert_eq!(withdrawn.notes["np_quoted"], initial.notes["np_quoted"]);
        assert!(!withdrawn.notes.contains_key("np_quote_only"));

        let oldest = &initial.items[0].id;
        diesel::update(
            notices::table
                .filter(notices::id.eq_any(initial.items.iter().skip(1).map(|item| &item.id))),
        )
        .set(notices::read_at.eq(Utc::now()))
        .execute(&mut conn)
        .await
        .unwrap();
        assert!(unread_for(&mut conn, "np_reader").await.unwrap());
        assert!(!unread_for(&mut conn, "np_actor").await.unwrap());

        diesel::update(notices::table.find(oldest))
            .set(notices::read_at.eq(Utc::now()))
            .execute(&mut conn)
            .await
            .unwrap();
        // Hidden notices for this same account are still stored unread.
        assert!(!unread_for(&mut conn, "np_reader").await.unwrap());
    }
}
