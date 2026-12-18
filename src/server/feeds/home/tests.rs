use super::*;
use crate::server::schema::blocks;
use diesel_async::{AsyncConnection, SimpleAsyncConnection};

async fn pad_global_window(conn: &mut AsyncPgConnection, prefix: &str) {
    diesel::insert_into(notes::table)
        .values(
            (1..=GLOBAL_WINDOW)
                .map(|i| {
                    (
                        notes::id.eq(format!("{prefix}{i}")),
                        notes::author_id.eq("outside"),
                        notes::audience_id.eq("outside"),
                        notes::text.eq(""),
                        notes::visibility.eq("public"),
                        notes::request_id.eq(format!("{prefix}{i}")),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(conn)
        .await
        .unwrap();
}

async fn page_ids(
    conn: &mut AsyncPgConnection,
    before: Option<&str>,
    ceiling: Option<&str>,
) -> Vec<String> {
    let mut expected = home_notes("reader");
    if let Some(before) = before {
        expected = expected.filter(notes::id.lt(before.to_owned()));
    }
    if let Some(ceiling) = ceiling {
        expected = expected.filter(notes::id.le(ceiling.to_owned()));
    }
    let expected = expected
        .select(notes::id)
        .order(notes::id.desc())
        .limit(PAGE_SIZE + 1)
        .load::<String>(conn)
        .await
        .unwrap();
    let actual: Vec<_> = rows(conn, "reader", before, ceiling)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(actual, expected);
    actual
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn sparse_pages_find_older_visible_notes_across_the_window() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    crate::server::db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    #[expect(clippy::disallowed_methods, reason = "one static fixture: generate_series and LATERAL windows have no DSL form")]
    conn.batch_execute("
        INSERT INTO accounts (id,username,display_name,password_hash)
        SELECT name,name,name,'!' FROM unnest(ARRAY['reader','followed','outside','muted']) name;
        INSERT INTO follows (follower_id,followee_id,with_replies)
        VALUES ('reader','followed',false),('reader','muted',true);
        INSERT INTO mutes (muter_id,muted_id) VALUES ('reader','muted');
        INSERT INTO notes (id,author_id,audience_id,text,visibility,request_id)
        SELECT lpad(n::text,3,'0'), author, author, '',
               CASE WHEN n IN (21,25,155,301,302) THEN 'specified' ELSE 'public' END, n::text
        FROM generate_series(1,302) n
        CROSS JOIN LATERAL (SELECT CASE WHEN n=302 THEN 'reader' WHEN n=300 OR n BETWEEN 28 AND 154 OR n BETWEEN 156 AND 174 THEN 'muted'
                                        WHEN n<=27 THEN 'followed' ELSE 'outside' END) a(author);
        INSERT INTO misskey_note_recipients (account_id,note_id) VALUES ('reader','025'),('reader','155'),('reader','301'),('reader','302');
        INSERT INTO accounts(id,username,display_name,password_hash,host) VALUES('archive','archive','Archive','!','town.example');
        INSERT INTO follows(follower_id,followee_id) VALUES('reader','archive');
        INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,reference_only)
        VALUES('303','archive','archive','','public','first',true),('150-cached','archive','archive','','public','older',true);
        UPDATE notes SET deleted_at=now() WHERE id='023';
        UPDATE notes SET reply_to='299' WHERE id='026';
        UPDATE notes SET reply_to='302' WHERE id='024';
    ").await.unwrap();

    pad_global_window(&mut conn, "270-").await;
    let first = page_ids(&mut conn, None, None).await;
    assert_eq!(
        &first[..7],
        &["302", "301", "155", "027", "025", "024", "022"]
    );
    assert_eq!(first.len(), (PAGE_SIZE + 1) as usize);
    let second = page_ids(
        &mut conn,
        Some(&first[PAGE_SIZE as usize - 1]),
        Some(&first[0]),
    )
    .await;
    assert_eq!(second[0], first[PAGE_SIZE as usize]);
    let clipped = page_ids(&mut conn, Some("301"), Some("024")).await;
    assert_eq!(clipped[0], "024");
    assert!(page_ids(&mut conn, Some("001"), None).await.is_empty());

    diesel::delete(
        follows::table
            .filter(follows::follower_id.eq("reader"))
            .filter(follows::followee_id.eq("followed")),
    )
    .execute(&mut conn)
    .await
    .unwrap();
    diesel::insert_into(blocks::table)
        .values((
            blocks::blocker_id.eq("outside"),
            blocks::blocked_id.eq("reader"),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(page_ids(&mut conn, None, None).await, &["302", "025"]);

    #[expect(
        clippy::disallowed_methods,
        reason = "one static fixture: generate_series and LATERAL windows have no DSL form"
    )]
    conn.batch_execute(
        "
        INSERT INTO accounts(id,username,display_name,password_hash)
        SELECT name,name,name,'!' FROM generate_series(1,150) i,
             LATERAL (SELECT 'home_author_' || i AS name) a;
        INSERT INTO follows(follower_id,followee_id)
        SELECT 'reader','home_author_' || i FROM generate_series(1,150) i;
        INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id)
        SELECT id,author,author,'',scope,id FROM generate_series(1,150) i,
             LATERAL (SELECT 'home_author_' || i AS author) a,
             LATERAL (VALUES ('v' || lpad((151-i)::text,3,'0'),'public'),
                             ('y' || lpad(i::text,3,'0'),'specified')) p(id,scope);
    ",
    )
    .await
    .unwrap();
    pad_global_window(&mut conn, "z").await;
    let hidden_first = page_ids(&mut conn, None, None).await;
    assert_eq!(hidden_first.as_slice().first().unwrap(), "v150");
    assert_eq!(hidden_first.last().unwrap(), "v130");
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
async fn renote_original_moderation_preserves_dense_and_sparse_cursors() {
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    crate::server::db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();

    #[expect(
        clippy::disallowed_methods,
        reason = "static fixture exercises original-author moderation and both cursor paths"
    )]
    conn.batch_execute("
        INSERT INTO accounts (id,username,display_name,password_hash)
        SELECT name,name,name,'!' FROM unnest(ARRAY['reader','followed','outside','muted_original',
            'blocking_original','blocked_original','suspended_original','renote_muted']) name;
        UPDATE accounts SET is_suspended=true WHERE id='suspended_original';
        INSERT INTO accounts(id,username,display_name,password_hash,host)
        VALUES('domain_original','domain_original','Domain','!','sub.blocked.example');
        INSERT INTO federation_domain_rules(rule,host) VALUES('blocked','blocked.example');
        INSERT INTO follows (follower_id,followee_id)
        VALUES ('reader','followed'),('reader','renote_muted');
        INSERT INTO mutes(muter_id,muted_id) VALUES('reader','muted_original');
        INSERT INTO blocks(blocker_id,blocked_id)
        VALUES('reader','blocked_original'),('blocking_original','reader');
        INSERT INTO renote_mutes(muter_id,muted_id) VALUES('reader','renote_muted');

        INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,local_author,deleted_at)
        SELECT id,author,author,'','public',id,author <> 'domain_original',deleted_at
        FROM (VALUES ('original0','outside',NULL::timestamptz),('original1','muted_original',NULL),
            ('original2','blocked_original',NULL),('original3','blocking_original',NULL),
            ('original4','domain_original',NULL),('original5','suspended_original',NULL),
            ('original6','outside',now())) fixture(id,author,deleted_at);

        INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,local_author,renote_of,pure_renote)
        SELECT 'z'||i,'followed','followed','','public','renote'||i,true,'original'||i,true
        FROM generate_series(0,6) i;
        INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,local_author,renote_of,pure_renote)
        VALUES ('z7','followed','followed','quote','public','quote',true,'original6',false),
            ('z8','renote_muted','renote_muted','','public','muted-renote',true,'original0',true),
            ('z9','followed','followed','','public','normal',true,NULL,false);
        INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,local_author)
        SELECT 'p'||lpad(i::text,3,'0'),'followed','followed','','public','plain'||i,true
        FROM generate_series(1,30) i;
    ").await.unwrap();

    let expected: Vec<String> = ["z9", "z7", "z0"]
        .into_iter()
        .map(str::to_owned)
        .chain((1..=30).rev().map(|i| format!("p{i:03}")))
        .collect();

    for sparse in [false, true] {
        if sparse {
            pad_global_window(&mut conn, "zz").await;
            pad_global_window(&mut conn, "p013-").await;
        }
        let first = page_ids(&mut conn, None, None).await;
        assert_eq!(first, expected[..(PAGE_SIZE + 1) as usize]);
        let next = page_ids(
            &mut conn,
            Some(&first[PAGE_SIZE as usize - 1]),
            Some(&first[0]),
        )
        .await;
        assert_eq!(next, expected[PAGE_SIZE as usize..]);
    }
}
