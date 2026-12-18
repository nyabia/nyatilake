use super::{hydration::hydrate, share};
use crate::models::{
    feed::FeedPage,
    note::{Note, NoteThread, MAX_NOTE_LOOKUP_IDS, MAX_THREAD_REPLY_DEPTH},
    note_id::{note_db_id, note_path_id},
};
use crate::server::{
    auth, db,
    feeds::{page, PAGE_SIZE},
    note_access::visible_notes,
    note_row::NoteRow,
    schema::{federation_objects, federation_pending_replies, mutes, note_redrafts, notes},
};
use diesel::{
    pg::Pg,
    prelude::*,
    query_builder::{AstPass, Query, QueryFragment, QueryId},
    result::QueryResult,
    sql_types::{BigInt, Integer, Jsonb, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

const MAX_NOTE_LOOKUP_ID_BYTES: usize = 64;

diesel::table! {
    misskey_reply_references (note_id) {
        note_id -> Text,
    }
}

diesel::define_sql_function! {
    fn federation_reply_uri(object: Jsonb) -> Nullable<Text>;
}

pub async fn lookup_notes_as(
    ids: Vec<String>,
    viewer: Option<&str>,
) -> Result<Vec<Note>, ServerFnError> {
    if ids.len() > MAX_NOTE_LOOKUP_IDS || ids.iter().any(|id| id.len() > MAX_NOTE_LOOKUP_ID_BYTES) {
        return Err(auth::error(400, "한 번에 조회할 글이 너무 많습니다."));
    }
    let mut conn = db::connection().await?;
    let rows = visible_notes(viewer)
        .filter(notes::id.eq_any(ids))
        .select(NoteRow::as_select())
        .load::<NoteRow>(&mut conn)
        .await
        .map_err(db::internal)?;
    hydrate(&mut conn, rows, viewer).await
}

pub(in crate::server) fn note_ids_for_path(
    id: &str,
) -> notes::BoxedQuery<'static, Pg, diesel::sql_types::Text> {
    notes::table
        .filter(
            notes::id
                .eq(note_db_id(id))
                .or(notes::misskey_id.eq(id.to_owned())),
        )
        // Choose the identity before checking visibility. A hidden imported id
        // must not fall through to a different note with a colliding short id.
        .order(notes::misskey_id.eq(id.to_owned()).desc().nulls_last())
        .limit(1)
        .select(notes::id)
        .into_boxed()
}

/// A redraft receipt is only a web redirect, and only to its immediate, still
/// readable public/home replacement. It never joins two ActivityPub identities.
pub(in crate::server) async fn redraft_destination(
    id: &str,
    viewer: Option<&str>,
) -> Result<Option<String>, ServerFnError> {
    let mut conn = db::connection().await?;
    let open = ["public", "home"];
    let source = diesel::alias!(notes as redraft_source);
    let replacement = note_redrafts::table
        .inner_join(source.on(source.field(notes::id).eq(note_redrafts::source_id)))
        .filter(source.field(notes::id).eq_any(note_ids_for_path(id)))
        .filter(source.field(notes::deleted_at).is_not_null())
        .filter(source.field(notes::local_author))
        .filter(source.field(notes::visibility).eq_any(open))
        .select(note_redrafts::replacement_id);

    let target = visible_notes(viewer)
        .filter(notes::id.nullable().eq_any(replacement))
        .filter(notes::visibility.eq_any(open))
        .select((notes::id, notes::misskey_id))
        .first::<(String, Option<String>)>(&mut conn)
        .await
        .optional()
        .map_err(db::internal)?;
    Ok(target.map(|(id, imported)| imported.unwrap_or_else(|| note_path_id(&id))))
}

pub(super) async fn note_for_url(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    id: &str,
) -> Result<NoteRow, ServerFnError> {
    visible_notes(viewer)
        .filter(notes::id.eq_any(note_ids_for_path(id)))
        .select(NoteRow::as_select())
        .first(conn)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))
}

pub async fn thread_as(
    id: String,
    viewer: Option<&str>,
    expanded: bool,
) -> Result<NoteThread, ServerFnError> {
    let mut conn = db::connection().await?;
    conn.build_transaction()
        .read_only()
        .repeatable_read()
        .run::<_, db::TransactionError, _>(async |conn| {
            Ok(read_thread_with_replies(conn, &id, viewer, expanded).await?)
        })
        .await
        .map_err(|err| err.0)
}
#[derive(QueryableByName)]
struct AncestorId {
    #[diesel(sql_type = Text)]
    id: String,
}

async fn ancestors(
    conn: &mut AsyncPgConnection,
    content: &Note,
    viewer: Option<&str>,
) -> Result<Vec<Note>, ServerFnError> {
    let Some(parent) = content.reply_to.as_deref() else {
        return Ok(Vec::new());
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "Diesel has no recursive CTE builder; the walk is bounded before permission-filtered hydration"
    )]
    let ids = diesel::sql_query(
        "WITH RECURSIVE chain AS (
            SELECT id, reply_to, ARRAY[$2::text, id::text] AS path, 1::bigint AS depth
            FROM notes WHERE id = $1 AND id <> $2
            UNION ALL
            SELECT n.id, n.reply_to, chain.path || n.id::text, chain.depth + 1
            FROM chain JOIN notes n ON n.id = chain.reply_to
            WHERE chain.depth < $3 AND NOT (n.id::text = ANY(chain.path))
        )
        SELECT id FROM chain ORDER BY depth",
    )
    .bind::<Text, _>(parent)
    .bind::<Text, _>(&content.id)
    .bind::<BigInt, _>(PAGE_SIZE)
    .load::<AncestorId>(conn)
    .await
    .map_err(db::internal)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut query = visible_notes(viewer)
        .filter(notes::id.eq_any(ids.iter().map(|row| row.id.clone()).collect::<Vec<_>>()));
    if let Some(viewer) = viewer {
        query = query.filter(
            notes::author_id.ne_all(
                mutes::table
                    .filter(mutes::muter_id.eq(viewer.to_owned()))
                    .select(mutes::muted_id),
            ),
        );
    }
    let rows = query
        .select(NoteRow::as_select())
        .load::<NoteRow>(conn)
        .await
        .map_err(db::internal)?;
    let mut rows: std::collections::HashMap<_, _> =
        rows.into_iter().map(|row| (row.id.clone(), row)).collect();
    let mut ordered = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(row) = rows.remove(&id.id) else {
            break;
        };
        ordered.push(row);
    }
    ordered.reverse();
    hydrate(conn, ordered, viewer).await
}

async fn earlier_context_unavailable(
    conn: &mut AsyncPgConnection,
    oldest: &Note,
) -> Result<bool, ServerFnError> {
    use diesel::dsl::exists;
    let id = &oldest.id;
    diesel::select(
        exists(notes::table.find(id).filter(notes::reply_to.is_not_null()))
            .or(exists(federation_pending_replies::table.find(id)))
            .or(exists(misskey_reply_references::table.find(id)))
            .or(exists(
                federation_objects::table
                    .filter(federation_objects::note_id.eq(id))
                    .filter(federation_reply_uri(federation_objects::raw_json).is_not_null()),
            )),
    )
    .get_result(conn)
    .await
    .map_err(db::internal)
}

#[cfg(test)]
pub(super) async fn read_thread(
    conn: &mut AsyncPgConnection,
    id: &str,
    viewer: Option<&str>,
) -> Result<NoteThread, ServerFnError> {
    read_thread_with_replies(conn, id, viewer, false).await
}

async fn read_thread_with_replies(
    conn: &mut AsyncPgConnection,
    id: &str,
    viewer: Option<&str>,
    expanded: bool,
) -> Result<NoteThread, ServerFnError> {
    let row = note_for_url(conn, viewer, id).await?;
    let note = hydrate(conn, vec![row], viewer)
        .await?
        .pop()
        .ok_or_else(|| auth::error(404, "글을 찾을 수 없습니다."))?;
    let content = note.renote_target.as_deref().unwrap_or(&note);
    let ancestors = ancestors(conn, content, viewer).await?;
    let earlier_context_unavailable = if ancestors.len() < PAGE_SIZE as usize
        && !content.pure_renote
    {
        earlier_context_unavailable(conn, ancestors.as_slice().first().unwrap_or(content)).await?
    } else {
        false
    };
    let replies = if content.pure_renote {
        FeedPage {
            items: Vec::new(),
            next_cursor: None,
        }
    } else if expanded {
        descendant_page(conn, &content.id, None, viewer).await?
    } else {
        page(
            conn,
            visible_notes(viewer).filter(notes::reply_to.eq(content.id.clone())),
            None,
            viewer,
        )
        .await?
    };
    Ok(NoteThread {
        share: share::note(&note, viewer),
        ancestors,
        earlier_context_unavailable,
        note,
        replies,
    })
}

pub async fn replies(
    id: String,
    before: Option<String>,
    viewer: Option<&str>,
    expanded: bool,
) -> Result<FeedPage, ServerFnError> {
    let mut conn = db::connection().await?;
    conn.build_transaction()
        .read_only()
        .repeatable_read()
        .run::<_, db::TransactionError, _>(async |conn| {
            Ok(read_replies_with_context(conn, &id, before, viewer, expanded).await?)
        })
        .await
        .map_err(|err| err.0)
}

#[cfg(test)]
pub(super) async fn read_replies(
    conn: &mut AsyncPgConnection,
    id: &str,
    before: Option<String>,
    viewer: Option<&str>,
) -> Result<FeedPage, ServerFnError> {
    read_replies_with_context(conn, id, before, viewer, false).await
}

async fn read_replies_with_context(
    conn: &mut AsyncPgConnection,
    id: &str,
    before: Option<String>,
    viewer: Option<&str>,
    expanded: bool,
) -> Result<FeedPage, ServerFnError> {
    let row = note_for_url(conn, viewer, id).await?;
    let id = if row.pure_renote {
        let note = hydrate(conn, vec![row], viewer).await?.pop();
        let Some(target) = note.and_then(|note| note.renote_target) else {
            return Ok(FeedPage {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        target.id
    } else {
        row.id
    };
    if expanded {
        descendant_page(conn, &id, before, viewer).await
    } else {
        page(
            conn,
            visible_notes(viewer).filter(notes::reply_to.eq(id)),
            before,
            viewer,
        )
        .await
    }
}

// Each recursive step selects the next visible child or sibling. Unlike
// collecting the whole subtree before LIMIT, work is bounded by page and depth.
const MAX_REPLY_DEPTH: i32 = MAX_THREAD_REPLY_DEPTH as i32;

#[derive(QueryId)]
struct ReplyPageIds<Q> {
    eligible: Q,
    root: String,
    cursor: String,
    limit: i64,
}

impl<Q> Query for ReplyPageIds<Q> {
    type SqlType = Text;
}

impl<Q: QueryFragment<Pg>> QueryFragment<Pg> for ReplyPageIds<Q> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> QueryResult<()> {
        out.push_sql("WITH RECURSIVE eligible AS NOT MATERIALIZED (");
        self.eligible.walk_ast(out.reborrow())?;
        out.push_sql("), args(root, cursor, max_depth, page_size) AS (VALUES (");
        out.push_bind_param::<Text, _>(&self.root)?;
        out.push_sql("::text, ");
        out.push_bind_param::<Text, _>(&self.cursor)?;
        out.push_sql("::text, ");
        out.push_bind_param::<Integer, _>(&MAX_REPLY_DEPTH)?;
        out.push_sql(" + 1, ");
        out.push_bind_param::<BigInt, _>(&self.limit)?;
        out.push_sql(
            ")), ancestors(id, parent, path) AS (
            SELECT e.id, e.reply_to, ARRAY[e.id] FROM eligible e, args WHERE e.id = args.cursor
            UNION ALL
            SELECT e.id, e.reply_to, ARRAY[e.id] || a.path
              FROM ancestors a JOIN eligible e ON e.id = a.parent CROSS JOIN args
              WHERE a.id <> args.root AND cardinality(a.path) < args.max_depth
                 AND NOT (e.id = ANY(a.path))
        ), walk(path, ordinal) AS (
            SELECT a.path, 0::bigint FROM ancestors a, args WHERE a.id = args.root
            UNION ALL
            SELECT branch.path, w.ordinal + 1 FROM walk w CROSS JOIN args
            CROSS JOIN LATERAL (
                SELECT w.path[1:pos] || child.id AS path
                FROM generate_subscripts(w.path, 1) AS pos
                CROSS JOIN LATERAL (
                    SELECT e.id FROM eligible e WHERE e.reply_to = w.path[pos]
                        AND (pos = cardinality(w.path) OR e.id < w.path[pos+1])
                        AND NOT (e.id = ANY(w.path[1:pos]))
                        AND pos < args.max_depth
                    ORDER BY e.id DESC LIMIT 1
                ) child
                ORDER BY pos DESC LIMIT 1
            ) branch
            WHERE w.ordinal < args.page_size
        )
        SELECT path[cardinality(path)] FROM walk WHERE ordinal > 0 ORDER BY ordinal",
        );
        Ok(())
    }
}

async fn descendant_page(
    conn: &mut AsyncPgConnection,
    root: &str,
    before: Option<String>,
    viewer: Option<&str>,
) -> Result<FeedPage, ServerFnError> {
    if before
        .as_ref()
        .is_some_and(|cursor| cursor.len() > MAX_NOTE_LOOKUP_ID_BYTES)
    {
        return Err(auth::error(400, "페이지 위치가 올바르지 않습니다."));
    }
    let mut eligible = visible_notes(viewer);
    if let Some(viewer) = viewer {
        eligible = eligible.filter(
            notes::id.eq(root.to_owned()).or(notes::author_id.ne_all(
                mutes::table
                    .filter(mutes::muter_id.eq(viewer.to_owned()))
                    .select(mutes::muted_id),
            )),
        );
    }
    let mut ids = ReplyPageIds {
        eligible: eligible.select((notes::id, notes::reply_to)),
        root: root.to_owned(),
        cursor: before.unwrap_or_else(|| root.to_owned()),
        limit: PAGE_SIZE + 1,
    }
    .load::<String>(conn)
    .await
    .map_err(db::internal)?;

    let has_more = ids.len() > PAGE_SIZE as usize;
    ids.truncate(PAGE_SIZE as usize);
    let next_cursor = has_more.then(|| ids.last().cloned()).flatten();
    let rows = visible_notes(viewer)
        .filter(notes::id.eq_any(&ids))
        .select(NoteRow::as_select())
        .load::<NoteRow>(conn)
        .await
        .map_err(db::internal)?;
    let mut rows: std::collections::HashMap<_, _> =
        rows.into_iter().map(|row| (row.id.clone(), row)).collect();

    // Traversal and hydration share the API's repeatable-read snapshot.
    if rows.len() != ids.len() {
        return Ok(FeedPage {
            items: Vec::new(),
            next_cursor: None,
        });
    }
    let ordered = ids.iter().filter_map(|id| rows.remove(id)).collect();
    Ok(FeedPage {
        items: hydrate(conn, ordered, viewer).await?,
        next_cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::schema::{accounts, misskey_note_recipients};
    use clap::Parser;
    use diesel_async::AsyncConnection;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn thread_context_reports_missing_without_disclosing_hidden_parents() {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let author = "gap_remote_author";
        let recipient = "gap_local_recipient";
        diesel::insert_into(accounts::table)
            .values(
                [(author, Some("gap.example")), (recipient, None)].map(|(id, host)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(id),
                        accounts::display_name.eq(id),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(host),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        let parent = "gap_hidden_parent";
        let child = "gap_visible_reply";
        let parent_uri = "https://gap.example/notes/parent";
        diesel::insert_into(notes::table)
            .values(
                [(parent, "followers"), (child, "public")].map(|(id, scope)| {
                    (
                        notes::id.eq(id),
                        notes::author_id.eq(author),
                        notes::audience_id.eq(author),
                        notes::request_id.eq(id),
                        notes::text.eq(id),
                        notes::local_author.eq(false),
                        notes::visibility.eq(scope),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_pending_replies::table)
            .values((
                federation_pending_replies::note_id.eq(child),
                federation_pending_replies::parent_uri.eq(parent_uri),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let waiting = read_thread(&mut conn, child, Some(recipient))
            .await
            .unwrap();
        assert!(waiting.earlier_context_unavailable);
        assert!(waiting.ancestors.is_empty());
        assert!(!serde_json::to_string(&waiting)
            .unwrap()
            .contains(parent_uri));

        diesel::delete(federation_pending_replies::table.find(child))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(notes::table.find(child))
            .set(notes::reply_to.eq(parent))
            .execute(&mut conn)
            .await
            .unwrap();
        let denied = read_thread(&mut conn, child, Some(recipient))
            .await
            .unwrap();
        assert!(denied.earlier_context_unavailable);
        assert!(!serde_json::to_string(&denied).unwrap().contains(parent));

        diesel::insert_into(misskey_note_recipients::table)
            .values((
                misskey_note_recipients::note_id.eq(parent),
                misskey_note_recipients::account_id.eq(recipient),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let visible = read_thread(&mut conn, child, Some(recipient))
            .await
            .unwrap();
        assert!(!visible.earlier_context_unavailable);
        assert_eq!(
            visible
                .ancestors
                .as_slice()
                .first()
                .map(|note| note.id.as_str()),
            Some(parent)
        );
        let parent_thread = read_thread(&mut conn, parent, Some(recipient))
            .await
            .unwrap();
        assert_eq!(
            parent_thread
                .replies
                .items
                .as_slice()
                .first()
                .map(|note| note.id.as_str()),
            Some(child)
        );
        assert!(read_thread(&mut conn, parent, None).await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn expanded_thread_pages_keep_branches_and_stop_at_unreadable_parent() {
        use diesel_async::SimpleAsyncConnection;
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        #[expect(clippy::disallowed_methods, reason = "static conversation fixture for privacy and cursor regression")]
        conn.batch_execute(
            "INSERT INTO accounts(id,username,display_name,password_hash) VALUES
                ('thread_author','thread_author','Author','!'),
                ('thread_hidden','thread_hidden','Hidden','!'),
                ('thread_reader','thread_reader','Reader','!');
             INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,reply_to) VALUES
                ('thread_root','thread_author','thread_author','root','public','root',NULL),
                ('thread_z','thread_author','thread_author','newer branch','public','z','thread_root'),
                ('thread_a','thread_author','thread_author','older branch','public','a','thread_root'),
                ('thread_private','thread_hidden','thread_hidden','private','specified','p','thread_z'),
                ('thread_hidden_child','thread_author','thread_author','child of private','public','h','thread_private');
             INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,reply_to)
               SELECT 'thread_chain_' || lpad(n::text,3,'0'), 'thread_author','thread_author',
                      'continued', 'public', 'chain_' || n,
                      CASE WHEN n=1 THEN 'thread_z' ELSE 'thread_chain_' || lpad((n-1)::text,3,'0') END
               FROM generate_series(1,48) AS n;",
        )
        .await.unwrap();

        let viewer = Some("thread_reader");
        let mut page = read_thread_with_replies(&mut conn, "thread_root", viewer, true)
            .await
            .unwrap()
            .replies;
        assert_eq!(page.items.len(), PAGE_SIZE as usize);
        let mut collected = Vec::new();
        loop {
            collected.extend(page.items.iter().map(|note| note.id.clone()));
            let Some(cursor) = page.next_cursor else {
                break;
            };
            page = read_replies_with_context(&mut conn, "thread_root", Some(cursor), viewer, true)
                .await
                .unwrap();
        }
        let expected: Vec<_> = std::iter::once("thread_z".to_owned())
            .chain((1..=48).map(|n| format!("thread_chain_{n:03}")))
            .chain(std::iter::once("thread_a".to_owned()))
            .collect();
        assert_eq!(collected, expected);
        let denied = read_replies_with_context(
            &mut conn,
            "thread_root",
            Some("thread_hidden_child".into()),
            viewer,
            true,
        )
        .await
        .unwrap();
        assert!(denied.items.is_empty());
        let direct = read_replies(&mut conn, "thread_root", None, viewer)
            .await
            .unwrap();
        assert_eq!(
            direct
                .items
                .iter()
                .map(|note| note.id.as_str())
                .collect::<Vec<_>>(),
            ["thread_z", "thread_a"]
        );
    }
}
