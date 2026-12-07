use super::*;
use crate::server::federation::context;
use crate::server::schema::{blocks, federation_deliveries as jobs};
use clap::Parser;
use diesel_async::AsyncConnection;

const LOCAL: &str = "quote_handshake_writer";
const PEER: &str = "quote_handshake_mastodon";
const ACTOR: &str = "https://quote-peer.example/users/masto";
const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
const REMOTE_NOTE: &str = "https://quote-peer.example/users/masto/statuses/1";
const REMOTE_QUOTE: &str = "https://quote-peer.example/users/masto/statuses/2";
const STAMP: &str = "https://quote-peer.example/quote_authorizations/123";

async fn fixture() -> (AsyncPgConnection, FederatedActor) {
    crate::server::CONFIG.get_or_init(|| {
        crate::server::config::Config::parse_from([
            "test",
            "--public-url",
            "https://quote-local.example",
            "--federation-enabled",
        ])
    });
    let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    db::migrate(url.clone(), None).await.unwrap();
    let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
    conn.begin_test_transaction().await.unwrap();
    diesel::insert_into(accounts::table)
        .values(
            [(LOCAL, None), (PEER, Some("quote-peer.example"))].map(|(id, host)| {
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
    let actor = FederatedActor {
        account_id: PEER.into(),
        uri: ACTOR.parse().unwrap(),
        inbox: format!("{ACTOR}/inbox").parse().unwrap(),
        followers: Some(format!("{ACTOR}/followers").parse().unwrap()),
    };
    diesel::insert_into(actors::table)
        .values((
            actors::account_id.eq(PEER),
            actors::actor_uri.eq(ACTOR),
            actors::inbox_uri.eq(actor.inbox.as_str()),
            actors::followers_uri.eq(actor.followers.as_ref().unwrap().as_str()),
            actors::raw_json.eq(json!({})),
        ))
        .execute(&mut conn)
        .await
        .unwrap();
    (conn, actor)
}

async fn note(conn: &mut AsyncPgConnection, id: &str, author: &str, original: Option<&str>) {
    diesel::insert_into(notes::table)
        .values((
            notes::id.eq(id),
            notes::author_id.eq(author),
            notes::audience_id.eq(author),
            notes::visibility.eq("home"),
            notes::renote_of.eq(original),
            notes::text.eq("my words"),
            notes::request_id.eq(id),
            notes::allow_quotes.eq(true),
            notes::local_author.eq(author == LOCAL),
        ))
        .execute(conn)
        .await
        .unwrap();
}

async fn deliveries(conn: &mut AsyncPgConnection, kind: &str) -> Vec<Value> {
    jobs::table
        .filter(jobs::actor_id.eq(LOCAL))
        .filter(jobs::activity.retrieve_as_text("type").eq(kind))
        .order(jobs::id)
        .select(jobs::activity)
        .load(conn)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL, HTTPS PUBLIC_URL and FEDERATION_ENABLED=true"]
async fn mastodon_inline_home_request_issues_bound_stamp_before_create() {
    let (mut conn, actor) = fixture().await;
    note(&mut conn, "hs_incoming", LOCAL, None).await;
    let original = identity::object_uri(&mut conn, "hs_incoming")
        .await
        .unwrap();
    let id = "https://quote-peer.example/activities/request/2";
    let request = json!({"@context":[AS,{"QuoteRequest":REQUEST,"quote":{"@id":"https://w3id.org/fep/044f#quote","@type":"@id"}}],
        "type":"QuoteRequest","id":id,"actor":ACTOR,"object":original,
        "instrument":{"type":"Note","id":REMOTE_QUOTE,"attributedTo":ACTOR,"to":[format!("{ACTOR}/followers")],"cc":[PUBLIC],"content":"comment","quote":original}});
    let request = context::parse(&serde_json::to_vec(&request).unwrap()).unwrap();
    for (field, value) in [
        (
            "attributedTo",
            json!("https://quote-peer.example/users/someone"),
        ),
        ("id", json!("https://other.example/1")),
        ("quote", json!("https://other.example/2")),
        ("cc", json!([])),
    ] {
        let mut invalid = request.clone();
        invalid["instrument"][field] = value;
        let err = incoming(
            &mut conn,
            &actor,
            &invalid,
            &original,
            Resolution::default(),
        )
        .await
        .unwrap_err();
        assert!(err.downcast_ref::<Missing>().is_none());
    }
    assert!(identity::resolve_note(&mut conn, REMOTE_QUOTE)
        .await
        .unwrap()
        .is_none());
    let mut uri_only = request.clone();
    uri_only["instrument"] = json!(REMOTE_QUOTE);
    let missing = incoming(
        &mut conn,
        &actor,
        &uri_only,
        &original,
        Resolution::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        missing.downcast_ref::<Missing>().unwrap().kind(),
        ReferenceKind::QuoteInstrument
    );
    incoming(
        &mut conn,
        &actor,
        &request,
        &original,
        Resolution::default(),
    )
    .await
    .unwrap();
    let quote = identity::resolve_note(&mut conn, REMOTE_QUOTE)
        .await
        .unwrap()
        .unwrap();
    assert!(notes::table
        .find(&quote)
        .select(notes::reference_only)
        .first::<bool>(&mut conn)
        .await
        .unwrap());
    let accept = deliveries(&mut conn, "Accept").await.pop().unwrap();
    let accept = context::parse(&serde_json::to_vec(&accept).unwrap()).unwrap();
    assert_eq!(accept["object"]["id"], id);
    assert_eq!(accept["object"]["actor"], ACTOR);
    assert_eq!(accept["object"]["instrument"], REMOTE_QUOTE);
    assert_eq!(accept["object"]["object"], original);
    let proof = quotes::read_authorization(&mut conn, &quote)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(proof["id"], accept["result"]);
    assert_eq!(
        proof["attributedTo"],
        identity::actor(&mut conn, LOCAL).await.unwrap().uri
    );
    assert_eq!(proof["interactingObject"], REMOTE_QUOTE);
    assert_eq!(proof["interactionTarget"], original);
    assert!(may_deliver(&mut conn, LOCAL, actor.inbox.as_str(), &accept)
        .await
        .unwrap());
    assert!(
        !may_deliver(&mut conn, LOCAL, "https://unrelated.example/inbox", &accept)
            .await
            .unwrap()
    );
    receive::create_note(
        &mut conn,
        &actor,
        &request["instrument"],
        &request["instrument"],
        receive::NoteSource::Delivery(Resolution::default()),
    )
    .await
    .unwrap();
    assert!(!notes::table
        .find(&quote)
        .select(notes::reference_only)
        .first::<bool>(&mut conn)
        .await
        .unwrap());
    diesel::update(notes::table.find("hs_incoming"))
        .set(notes::allow_quotes.eq(false))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(quotes::read_authorization(&mut conn, &quote)
        .await
        .unwrap()
        .is_none());
    assert!(
        !may_deliver(&mut conn, LOCAL, actor.inbox.as_str(), &accept)
            .await
            .unwrap()
    );
    incoming(
        &mut conn,
        &actor,
        &uri_only,
        &original,
        Resolution::default(),
    )
    .await
    .unwrap();
    let reject = deliveries(&mut conn, "Reject").await.pop().unwrap();
    assert!(reject.get("result").is_none() && reject["object"]["id"] == id);
    diesel::insert_into(blocks::table)
        .values((blocks::blocker_id.eq(LOCAL), blocks::blocked_id.eq(PEER)))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(incoming(
        &mut conn,
        &actor,
        &request,
        &original,
        Resolution::default()
    )
    .await
    .is_err());
}

#[tokio::test]
#[ignore = "requires isolated NYATILAKE_TEST_DATABASE_URL, HTTPS PUBLIC_URL and FEDERATION_ENABLED=true"]
async fn outgoing_home_request_validates_stamp_updates_previous_audience_and_honors_withdrawal() {
    let (mut conn, actor) = fixture().await;
    note(&mut conn, "hs_remote", PEER, None).await;
    diesel::insert_into(objects::table).values((objects::object_uri.eq(REMOTE_NOTE),objects::actor_id.eq(PEER),objects::note_id.eq("hs_remote"),
        objects::raw_json.eq(json!({"type":"Note","id":REMOTE_NOTE,"attributedTo":ACTOR,"to":[format!("{ACTOR}/followers")],"cc":[PUBLIC],
            "interactionPolicy":{"canQuote":{"automaticApproval":[PUBLIC]}}})),
    )).execute(&mut conn).await.unwrap();
    let quote = "hs_outgoing";
    note(&mut conn, quote, LOCAL, Some("hs_remote")).await;
    outgoing::enqueue_note_created(&mut conn, quote)
        .await
        .unwrap();
    outgoing::enqueue_note_created(&mut conn, quote)
        .await
        .unwrap();
    let queued = deliveries(&mut conn, "QuoteRequest").await;
    let [request] = queued.as_slice() else {
        panic!("missing or duplicate QuoteRequest")
    };
    let request = context::parse(&serde_json::to_vec(request).unwrap()).unwrap();
    let instrument = &request["instrument"];
    assert_eq!(request["object"], REMOTE_NOTE);
    assert_eq!(instrument["quote"], REMOTE_NOTE);
    assert!(instrument.get("quoteAuthorization").is_none());
    assert!(
        !instrument["to"]
            .as_array()
            .unwrap()
            .contains(&json!(PUBLIC))
            && instrument["cc"]
                .as_array()
                .unwrap()
                .contains(&json!(PUBLIC))
    );
    assert!(
        may_deliver(&mut conn, LOCAL, actor.inbox.as_str(), &request)
            .await
            .unwrap()
    );
    let uri = request["id"].as_str().unwrap();
    let accept = json!({"@context":[AS,{"QuoteRequest":REQUEST}],"type":"Accept","actor":ACTOR,"id":format!("{ACTOR}#accepts/quote_requests/1"),
        "object":{"id":uri,"type":"QuoteRequest","actor":request["actor"],"object":REMOTE_NOTE,"instrument":instrument["id"]},"result":STAMP});
    let accept = context::parse(&serde_json::to_vec(&accept).unwrap()).unwrap();
    let err = response(&mut conn, &actor, &accept, uri, Resolution::default())
        .await
        .unwrap_err();
    assert_eq!(err.downcast_ref::<Missing>().unwrap().uri().as_str(), STAMP);
    let stamp = json!({"@context":AS,"id":STAMP,"type":"QuoteAuthorization","attributedTo":ACTOR,"interactingObject":instrument["id"],"interactionTarget":REMOTE_NOTE});
    for field in [
        "attributedTo",
        "interactingObject",
        "interactionTarget",
        "id",
    ] {
        let mut bad = stamp.clone();
        bad[field] = json!("https://quote-peer.example/wrong");
        assert!(response(
            &mut conn,
            &actor,
            &accept,
            uri,
            Resolution {
                authorization: Some(&bad),
                ..Default::default()
            }
        )
        .await
        .is_err());
    }
    let mut wrong = accept.clone();
    wrong["object"]["instrument"] = json!(REMOTE_NOTE);
    assert!(
        response(&mut conn, &actor, &wrong, uri, Resolution::default())
            .await
            .unwrap_err()
            .downcast_ref::<Missing>()
            .is_none()
    );
    wrong = accept.clone();
    wrong["result"] = json!("https://third-party.example/stamp");
    assert!(
        response(&mut conn, &actor, &wrong, uri, Resolution::default())
            .await
            .unwrap_err()
            .downcast_ref::<Missing>()
            .is_none()
    );
    assert!(approval(&mut conn, quote, "hs_remote")
        .await
        .unwrap()
        .is_none());
    for _ in 0..2 {
        response(
            &mut conn,
            &actor,
            &accept,
            uri,
            Resolution {
                authorization: Some(&stamp),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }
    let updates = deliveries(&mut conn, "Update").await;
    let [update] = updates.as_slice() else {
        panic!("expected one approved Update")
    };
    assert_eq!(update["object"]["quoteAuthorization"], STAMP);
    assert_eq!(update["object"]["_misskey_quote"], REMOTE_NOTE);
    assert!(
        !may_deliver(&mut conn, LOCAL, actor.inbox.as_str(), &request)
            .await
            .unwrap()
    );
    let mut foreign = actor.clone();
    foreign.account_id = LOCAL.into();
    assert!(!withdraw(&mut conn, &foreign, STAMP).await.unwrap());
    assert!(withdraw(&mut conn, &actor, STAMP).await.unwrap());
    response(&mut conn, &actor, &accept, uri, Resolution::default())
        .await
        .unwrap();
    assert!(approval(&mut conn, quote, "hs_remote")
        .await
        .unwrap()
        .is_none());
    let saved = notes::table
        .find(quote)
        .select((notes::renote_of, notes::text))
        .first::<(Option<String>, String)>(&mut conn)
        .await
        .unwrap();
    assert_eq!(saved, (None, "my words".into()));
}
