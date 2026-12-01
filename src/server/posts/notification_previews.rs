use super::{db, emojis, visible_notes};
use crate::{
    models::{is_emoji_name, note_path_id, HtmlBlock, NotificationBody, NotificationNote},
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
    let authors: Vec<_> = subjects.iter().map(|subject| subject.author_id.as_str()).collect();
    let local_authors: HashSet<String> = accounts::table
        .filter(accounts::id.eq_any(authors))
        .filter(accounts::host.is_null())
        .select(accounts::id)
        .load::<String>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();

    let candidates: Vec<_> = subjects.iter().map(Subject::emoji_names).collect();
    let mut local_names: Vec<_> = subjects.iter().zip(&candidates)
        .filter(|(subject, _)| local_authors.contains(&subject.author_id))
        .flat_map(|(_, names)| names.iter().map(String::as_str))
        .collect();
    local_names.sort_unstable();
    local_names.dedup();
    let local_icons = emojis::matching_names(conn, &local_names)
        .await.map_err(db::internal)?.into_iter().collect::<HashSet<_>>();

    let remote_ids: Vec<_> = subjects.iter().zip(&candidates)
        .filter(|(subject, names)| subject.cw.is_none() && (!subject.is_mfm || !names.is_empty()))
        .filter(|(subject, _)| !local_authors.contains(&subject.author_id))
        .map(|(subject, _)| subject.id.as_str())
        .collect();
    let mut remote = emojis::body::by_note(conn, &remote_ids).await.map_err(db::internal)?;

    Ok(subjects.into_iter().zip(candidates).map(|(subject, names)| {
        let source = remote.remove(&subject.id);
        let local = local_authors.contains(&subject.author_id);
        subject.project(local, source, &local_icons, names)
    }).collect())
}

impl Subject {
    fn emoji_names(&self) -> Vec<String> {
        if self.cw.is_some() || !self.is_mfm || !self.text.contains(':') {
            return Vec::new();
        }
        nyatilake_mfm::custom_emoji_names(&nyatilake_mfm::parse(&self.text))
            .into_iter().filter(|name| is_emoji_name(name)).map(str::to_owned).collect()
    }

    fn project(
        self,
        local: bool,
        source: Option<emojis::body::Resolved>,
        local_icons: &HashSet<String>,
        mut names: Vec<String>,
    ) -> (String, NotificationNote) {
        let public_id = self.misskey_id.unwrap_or_else(|| note_path_id(&self.id));
        let body = if let Some(title) = self.cw {
            NotificationBody::Warning(title)
        } else if self.is_mfm {
            names.retain(|name| if local { local_icons.contains(name) } else {
                source.as_ref().is_some_and(|source| source.names.contains(name))
            });
            NotificationBody::Mfm { text: self.text, emojis: names }
        } else {
            plain_or_html_body(self.text, source)
        };
        (self.id, NotificationNote { public_id, remote: !local, body })
    }
}

fn plain_or_html_body(mut text: String, source: Option<emojis::body::Resolved>) -> NotificationBody {
    let mut emojis = Vec::new();
    if let Some(source) = source {
        if let Some(mut body) = source.body {
            // An unresolved quote's URL is not a notification preview of its target.
            body.blocks.retain(|block| !matches!(block, HtmlBlock::Source { .. }));
            return NotificationBody::Html(body);
        }
        if let Some((plain, _)) = text.rsplit_once("\n\n").filter(|(_, tail)| nyatilake_mfm::is_safe_url(tail)) {
            text.truncate(plain.len());
        }
        emojis = source.html_emojis;
    }

    if let Some((end, _)) = text.char_indices().nth(280) {
        text.truncate(end);
    }
    emojis.retain(|emoji| text.get(emoji.start..).is_some_and(|suffix| suffix.starts_with(&emoji.token())));
    NotificationBody::Plain { text, emojis }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{HtmlBody, HtmlInline};

    fn subject(text: &str, is_mfm: bool, cw: Option<&str>) -> Subject {
        Subject {
            id: "note".into(), misskey_id: None, author_id: "author".into(),
            text: text.into(), is_mfm, cw: cw.map(str::to_owned),
        }
    }

    #[test]
    fn warned_notification_never_serializes_body() {
        let subject = subject("$[spin :secret:]", true, Some("<b>스포일러</b>"));
        let names = subject.emoji_names();
        let (_, preview) = subject.project(true, None, &HashSet::new(), names);
        let value = serde_json::to_value(preview).unwrap();
        assert_eq!(value["body"], serde_json::json!({"warning": "<b>스포일러</b>"}));
        assert!(!value.to_string().contains("secret"));
    }

    #[test]
    fn mfm_preview_preserves_syntax_and_only_resolves_allowed_names() {
        let text = "$[tada **:cat:**] `:code:` :unknown:";
        let local = HashSet::from(["cat".into(), "code".into()]);
        let subject = subject(text, true, None);
        let names = subject.emoji_names();
        let (_, preview) = subject.project(true, None, &local, names);
        assert_eq!(preview.body, NotificationBody::Mfm { text: text.into(), emojis: vec!["cat".into()] });
    }

    #[test]
    fn html_preview_preserves_the_typed_body_but_not_an_unresolved_quote_url() {
        let paragraph = HtmlBlock::Paragraph { children: vec![HtmlInline::Bold(vec![HtmlInline::Emoji { name: "nyan".into() }])] };
        let source = emojis::body::Resolved {
            names: HashSet::from(["nyan".into()]), html_emojis: Vec::new(),
            body: Some(HtmlBody { blocks: vec![paragraph.clone(), HtmlBlock::Source { url: "https://peer.example/hidden".into() }] }),
            mfm_mention_urls: Default::default(), mfm_mention_aliases: Default::default(),
        };
        let (_, preview) = subject("flattened", false, None).project(false, Some(source), &HashSet::new(), Vec::new());
        assert!(preview.remote);
        assert_eq!(preview.body, NotificationBody::Html(HtmlBody { blocks: vec![paragraph] }));
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn preview_page_deduplicates_visible_targets_and_excludes_hidden_targets() {
        use super::super::{hydrate_notifications, NoticeRow};
        use crate::server::schema::blocks;
        use chrono::Utc;
        use clap::Parser;
        use diesel_async::AsyncConnection;

        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        diesel::insert_into(accounts::table)
            .values(["np_reader", "np_actor", "np_blocked"].map(|id| (
                accounts::id.eq(id), accounts::username.eq(id),
                accounts::display_name.eq(id), accounts::password_hash.eq("!"),
            )))
            .execute(&mut conn).await.unwrap();
        diesel::insert_into(blocks::table)
            .values((blocks::blocker_id.eq("np_reader"), blocks::blocked_id.eq("np_blocked")))
            .execute(&mut conn).await.unwrap();
        diesel::insert_into(notes::table)
            .values([
                ("np_public", "np_reader", "public", "$[tada **공개**]", None),
                ("np_warned", "np_actor", "public", "CW_BODY", Some("스포일러")),
                ("np_private", "np_actor", "specified", "PRIVATE_BODY", None),
                ("np_blocked_note", "np_blocked", "public", "BLOCKED_BODY", None),
            ].map(|(id, author, visibility, text, cw)| (
                notes::id.eq(id), notes::author_id.eq(author), notes::audience_id.eq(author),
                notes::visibility.eq(visibility), notes::text.eq(text), notes::cw.eq(cw), notes::request_id.eq(id),
            )))
            .execute(&mut conn).await.unwrap();

        let rows = [
            ("reaction", "np_public", "❤️"),
            ("renote", "np_public", ""),
            ("reply", "np_warned", ""),
            ("mention", "np_private", ""),
            ("quote", "np_blocked_note", ""),
        ].into_iter().enumerate().map(|(index, (kind, id, detail))| NoticeRow {
            id: index.to_string(), actor_id: "np_actor".into(), kind: kind.into(),
            note_id: Some(id.into()), detail: detail.into(), created_at: Utc::now(), read_at: None,
        }).collect();
        let page = hydrate_notifications(&mut conn, rows, "np_reader", None).await.unwrap();
        assert_eq!(page.items.iter().map(|item| item.kind.as_str()).collect::<Vec<_>>(), ["reaction", "renote", "reply"]);
        assert_eq!(page.items[0].reaction.as_deref(), Some("❤️"));
        assert_eq!(page.notes.keys().map(String::as_str).collect::<Vec<_>>(), ["np_public", "np_warned"]);
        assert!(matches!(&page.notes["np_public"].body, NotificationBody::Mfm { text, .. } if text == "$[tada **공개**]"));
        assert_eq!(page.notes["np_warned"].body, NotificationBody::Warning("스포일러".into()));
    }
}
