use super::*;
use diesel::{sql_types::Bool, QueryDsl, QueryableByName};
use diesel_async::AsyncConnection;

const PEER: &str = "retired.example:8443";
const ZERO: PeerCounts = PeerCounts {
    accounts: 0,
    notes: 0,
    media: 0,
    follows: 0,
    pending: 0,
};

async fn isolated() -> AsyncPgConnection {
    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    let url = url::Url::parse(&database).unwrap();
    assert!(
        matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            && url.path().contains("_test")
    );
    db::migrate(database.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    conn.batch_execute("INSERT INTO accounts(id,username,host,display_name,password_hash) VALUES
        ('ret-peer','retpeer','RETIRED.example.:8443','Peer','!'), ('ret-local','retlocal',NULL,'Local','!'),
        ('ret-neighbor','retneighbor','retired.example','Other port','!'), ('ret-sub','retsub','sub.retired.example:8443','Subdomain','!');
        INSERT INTO federation_retired_peers(authority) VALUES ('retired.example:8443');
        INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id) VALUES
            ('ret-root','ret-peer','ret-peer','original','public','1'), ('ret-neighbor-note','ret-neighbor','ret-neighbor','other domain','public','1');").await.unwrap();
    conn
}

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

async fn check(conn: &mut AsyncPgConnection, query: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "Assert database postconditions across the surviving references"
    )]
    let result = diesel::sql_query(query)
        .get_result::<Check>(conn)
        .await
        .unwrap();
    assert!(result.ok, "{query}");
}

#[tokio::test]
#[ignore = "requires isolated loopback NYATILAKE_TEST_DATABASE_URL"]
async fn retirement_purge_preserves_cross_peer_notes_and_private_audiences() {
    let mut conn = isolated().await;
    conn.batch_execute("INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,reply_to,renote_of,pure_renote) VALUES
        ('ret-private','ret-peer','ret-peer','private original','followers','2',NULL,NULL,false),
        ('ret-reply','ret-local','ret-peer','private reply','followers','a','ret-private',NULL,false),
        ('ret-quote','ret-local','ret-local','quote text','public','b',NULL,'ret-root',false),
        ('ret-other-reply','ret-neighbor','ret-neighbor','other reply','public','two','ret-root',NULL,false),
        ('ret-share','ret-sub','ret-sub','','public','a',NULL,'ret-root',true);
        UPDATE notes SET reply_recipient_ids = ARRAY['ret-peer','ret-neighbor'] WHERE id='ret-reply';
        INSERT INTO misskey_note_recipients VALUES ('ret-reply','ret-neighbor');
        INSERT INTO federation_quote_grants VALUES ('ret-quote','ret-root');
        INSERT INTO follows(follower_id,followee_id) VALUES ('ret-local','ret-peer'), ('ret-sub','ret-local');
        INSERT INTO federation_follows(follower_id,followee_id,state) VALUES ('ret-local','ret-peer','accepted'), ('ret-peer','ret-neighbor','pending');
        INSERT INTO federation_objects(object_uri,note_id,actor_id,raw_json) VALUES
            ('https://retired.example:8443/old','ret-root','ret-peer','{}'),
            ('https://retired.example/kept','ret-neighbor-note','ret-neighbor','{}');
        INSERT INTO federation_object_recipients VALUES ('ret-root','ret-local','https://local.example/inbox'),
            ('ret-quote','ret-peer','https://retired.example:8443/inbox');
        INSERT INTO federation_local_reactions(note_id,account_id,activity_uri,emoji) VALUES ('ret-root','ret-local','locallike','ok');
        INSERT INTO federation_reactions(note_id,actor_id,activity_uri) VALUES ('ret-quote','ret-peer','remotelike');
        INSERT INTO federation_receipts(activity_uri,actor_id,digest) VALUES ('https://retired.example:8443/create','ret-peer','sum');
        INSERT INTO reactions(note_id,account_id,emoji) VALUES ('ret-root','ret-neighbor','ok'), ('ret-quote','ret-peer','ok'), ('ret-neighbor-note','ret-local','ok');
        INSERT INTO notifications(id,account_id,actor_id,kind,note_id) VALUES ('ret-notif','ret-local','ret-peer','reaction','ret-quote');
        INSERT INTO federation_deliveries(id,activity_uri,actor_id,inbox_uri,activity,failed_at) VALUES
            ('ret-job','a','ret-local','https://RETIRED.example.:8443/inbox','{}',NULL),
            ('ret-old-job','b','ret-local','https://retired.example:8443/inbox','{}',now()),
            ('ret-other-job','b','ret-local','https://retired.example/inbox','{}',NULL);
        INSERT INTO federation_parent_lookups(parent_uri,child_id) VALUES ('https://retired.example:8443/missing','ret-other-reply'), ('https://other.example/missing','ret-root');
        INSERT INTO federation_pending_replies(note_id,parent_uri) VALUES ('ret-neighbor-note','https://other.example/missing');").await.unwrap();
    assert_eq!(
        preview(&mut conn, PEER).await.unwrap(),
        PeerCounts {
            accounts: 1,
            notes: 2,
            media: 0,
            follows: 2,
            pending: 1
        }
    );
    purge(&mut conn, PEER).await.unwrap();
    assert_eq!(preview(&mut conn, PEER).await.unwrap(), ZERO);
    check(&mut conn, "SELECT EXISTS (SELECT FROM notes WHERE id='ret-reply' AND text='private reply' AND reply_to IS NULL AND deleted_at IS NULL AND visibility='specified' AND audience_id='ret-local' AND reply_recipient_ids IS NULL)
        AND EXISTS (SELECT FROM misskey_note_recipients WHERE note_id='ret-reply' AND account_id='ret-neighbor')
        AND NOT federation_reply_member((SELECT n FROM notes n WHERE id='ret-reply'), 'ret-sub') AS ok").await;
    check(&mut conn, "SELECT EXISTS (SELECT FROM notes WHERE id='ret-quote' AND text='quote text' AND deleted_at IS NULL AND renote_of IS NULL)
        AND EXISTS (SELECT FROM notes WHERE id='ret-other-reply' AND text='other reply' AND reply_to IS NULL AND deleted_at IS NULL)
        AND EXISTS (SELECT FROM notes WHERE id='ret-share' AND deleted_at IS NOT NULL)
        AND EXISTS (SELECT FROM reactions WHERE note_id='ret-neighbor-note' AND account_id='ret-local')
        AND EXISTS (SELECT FROM federation_objects WHERE note_id='ret-neighbor-note' AND actor_id='ret-neighbor' AND object_uri='https://retired.example/kept')
        AND NOT EXISTS (SELECT FROM federation_objects WHERE note_id='ret-root')
        AND EXISTS (SELECT FROM federation_deliveries WHERE id='ret-other-job')
        AND EXISTS (SELECT FROM federation_parent_lookups WHERE parent_uri='https://other.example/missing' AND child_id='ret-neighbor-note')
        AND NOT EXISTS (SELECT FROM federation_parent_lookups WHERE parent_uri='https://retired.example:8443/missing')
        AND NOT EXISTS (SELECT FROM federation_deliveries WHERE id='ret-job')
        AND EXISTS (SELECT FROM federation_deliveries WHERE id='ret-old-job' AND failed_at IS NOT NULL)
        AND EXISTS (SELECT FROM federation_retired_peers WHERE authority='retired.example:8443') AS ok").await;
}

#[tokio::test]
#[ignore = "requires isolated loopback NYATILAKE_TEST_DATABASE_URL"]
async fn retirement_purge_reclaims_only_unshared_attributed_media() {
    let mut conn = isolated().await;
    conn.batch_execute("INSERT INTO remote_attachments(id,note_id,position,source_url,alt) VALUES ('ret-attach','ret-root',1,'https://cdn.example/a','alt');
        INSERT INTO media(id,owner_id,storage_key,preview_storage_key,mime_type,size_bytes,note_id) VALUES
            ('ret-native','ret-peer','attachments/ret-gone','attachments/ret-preview','image/webp',20,'ret-root'),
            ('ret-local-media','ret-local','attachments/ret-local','attachments/ret-preview','image/webp',20,'ret-neighbor-note'),
            ('ret-shared-media','ret-peer','attachments/ret-keep',NULL,'image/webp',20,NULL);
        UPDATE accounts SET avatar_media_id='ret-shared-media' WHERE id='ret-local';
        INSERT INTO federation_site_profiles(host,icon_source) VALUES ('retired.example:8443','https://cdn.example/logo'), ('retired.example','https://cdn.example/logo');
        INSERT INTO misskey_media_files(old_id,owner_id) VALUES ('ret-shared-legacy','ret-peer'),('ret-only-legacy','ret-peer');
        INSERT INTO misskey_note_attachments(note_id,position,file_id) VALUES ('ret-neighbor-note',1,'ret-shared-legacy'),('ret-root',1,'ret-only-legacy');
        INSERT INTO remote_cache(id,storage_key,mime,size_bytes,refresh_after) VALUES
            (retirement_cache_id('attachments/ret-attach','https://cdn.example/a'),'remote-cache/ret-legacy','image/webp',4,now()),
            ('ret-old-source','remote-cache/ret-old-source','image/webp',4,now()),
            (retirement_cache_id('site-icons','https://cdn.example/logo'),'remote-cache/ret-shared','image/webp',4,now()),
            ('ret-opaque','remote-cache/ret-opaque','image/webp',4,now());
        UPDATE remote_cache SET preview_storage_key = storage_key || '-preview', preview_size_bytes = 2
            WHERE id IN ('ret-old-source','ret-opaque');
        INSERT INTO remote_cache_peers VALUES ('ret-old-source','retired.example:8443'), (retirement_cache_id('site-icons','https://cdn.example/logo'),'retired.example:8443');").await.unwrap();
    let id =
        crate::server::remote_cache::public_id("attachments/ret-attach", "https://cdn.example/a");
    let found = diesel::select(diesel::dsl::exists(
        crate::server::schema::remote_cache::table.find(id),
    ))
    .get_result::<bool>(&mut conn)
    .await
    .unwrap();
    assert!(found);
    assert_eq!(preview(&mut conn, PEER).await.unwrap().media, 3);
    purge(&mut conn, PEER).await.unwrap();
    check(&mut conn, "SELECT (SELECT count(*) FROM emoji_object_cleanup WHERE storage_key IN ('remote-cache/ret-old-source','remote-cache/ret-old-source-preview','remote-cache/ret-legacy','attachments/ret-gone'))=4
        AND NOT EXISTS (SELECT FROM emoji_object_cleanup WHERE storage_key IN ('remote-cache/ret-opaque','remote-cache/ret-opaque-preview','remote-cache/ret-shared','attachments/ret-keep','attachments/ret-local','attachments/ret-preview'))
        AND EXISTS (SELECT FROM media WHERE id='ret-shared-media' AND owner_id='ret-local')
        AND EXISTS (SELECT FROM accounts WHERE id='ret-local' AND avatar_media_id='ret-shared-media')
        AND EXISTS (SELECT FROM remote_cache WHERE storage_key='remote-cache/ret-shared')
        AND EXISTS (SELECT FROM remote_cache WHERE id='ret-opaque')
        AND EXISTS (SELECT FROM misskey_note_attachments WHERE file_id='ret-shared-legacy')
        AND NOT EXISTS (SELECT FROM misskey_media_files WHERE old_id='ret-only-legacy') AS ok").await;
}
