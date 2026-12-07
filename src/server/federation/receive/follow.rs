use super::{live, FederatedActor};
use crate::server::{
    federation::{identity, inbox, origin, outgoing, policy},
    notifications, relationships,
    schema::{
        accounts, blocks, federation_follows, federation_local_keys, federation_receipts, follows,
    },
};
use anyhow::{anyhow, ensure, Context};
use diesel::{
    dsl::{exists, not},
    prelude::*,
    sql_types::{Bool, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde_json::{json, Value};
use url::Url;
use uuid::Uuid;

async fn local_id(conn: &mut AsyncPgConnection, uri: &str) -> anyhow::Result<String> {
    let base = origin();
    if let Some(old) = identity::path_id(uri, &base, "/users/") {
        return Ok(identity::imported_user(conn, old)
            .await?
            .context("not a migrated local actor")?
            .0);
    }
    let id = identity::path_id(uri, &base, "/ap/actors/").context("not a local actor")?;
    let local = accounts::table
        .find(id)
        .filter(accounts::host.is_null())
        .filter(accounts::is_suspended.eq(false))
        .filter(diesel::dsl::not(diesel::dsl::exists(
            federation_local_keys::table
                .filter(federation_local_keys::account_id.eq(id))
                .filter(federation_local_keys::misskey_id.is_not_null()),
        )))
        .select(accounts::id)
        .first::<String>(conn)
        .await?;
    Ok(local)
}

pub(super) fn misskey_pair_undo(actor: &Url, activity: &Value) -> bool {
    let Some(object) = activity
        .get("object")
        .filter(|v| v["type"] == "Follow" && v["actor"].as_str() == Some(actor.as_str()))
    else {
        return false;
    };
    let Some(id) = object["id"].as_str() else {
        return false;
    };
    let origin = actor.origin().ascii_serialization();
    let Some(follower) = identity::path_id(actor.as_str(), &origin, "/users/") else {
        return false;
    };
    activity["type"] == "Undo"
        && identity::path_id(id, &origin, &format!("/follows/{follower}/")).is_some()
}

async fn check_pair(conn: &mut AsyncPgConnection, first: &str, second: &str) -> anyhow::Result<()> {
    let accounts = accounts::table
        .filter(accounts::id.eq_any(vec![first, second]))
        .filter(accounts::is_suspended.eq(false))
        .select(accounts::id)
        .order(accounts::id)
        .for_update()
        .load::<String>(conn)
        .await?;
    ensure!(accounts.len() == 2, "account unavailable");
    let blocked = diesel::select(diesel::dsl::exists(
        blocks::table.filter(
            blocks::blocker_id
                .eq(first)
                .and(blocks::blocked_id.eq(second))
                .or(blocks::blocker_id
                    .eq(second)
                    .and(blocks::blocked_id.eq(first))),
        ),
    ))
    .get_result::<bool>(conn)
    .await?;
    ensure!(!blocked, "follow denied");
    Ok(())
}

pub(super) async fn follow(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    activity: &Value,
    id: &str,
    object: &str,
) -> anyhow::Result<()> {
    let target = local_id(conn, object).await?;
    check_pair(conn, &actor.account_id, &target).await?;
    let locked = crate::server::relationships::follow_approval_required(conn, &target).await?
        || policy::silenced(conn, &actor.uri).await?;
    if locked
        && !diesel::select(diesel::dsl::exists(
            crate::server::schema::follows::table.find((&actor.account_id, &target)),
        ))
        .get_result::<bool>(conn)
        .await?
    {
        #[expect(
            clippy::disallowed_methods,
            reason = "Diesel cannot SET request_id=DEFAULT in a guarded conflict update; only a different pending activity rotates the request ID"
        )]
        let inserted = diesel::sql_query("INSERT INTO federation_follows(follower_id,followee_id,follow_uri,state) VALUES($1,$2,$3,'pending') ON CONFLICT (follower_id,followee_id) DO UPDATE SET follow_uri=EXCLUDED.follow_uri,request_id=DEFAULT WHERE federation_follows.state='pending' AND federation_follows.follow_uri IS DISTINCT FROM EXCLUDED.follow_uri")
            .bind::<Text,_>(&actor.account_id).bind::<Text,_>(&target).bind::<Text,_>(id).execute(conn).await?;
        if inserted > 0 {
            live(
                conn,
                "follow.request",
                &target,
                json!({"actor_id": actor.account_id,"target_id":target}),
            )
            .await?;
        }
        return Ok(());
    }

    let changed = diesel::insert_into(federation_follows::table)
        .values((
            federation_follows::follower_id.eq(&actor.account_id),
            federation_follows::followee_id.eq(&target),
            federation_follows::follow_uri.eq(id),
            federation_follows::state.eq("accepted"),
        ))
        .on_conflict((
            federation_follows::follower_id,
            federation_follows::followee_id,
        ))
        .do_update()
        .set((
            federation_follows::state.eq("accepted"),
            federation_follows::follow_uri.eq(id),
        ))
        .execute(conn)
        .await?;
    if changed == 0 {
        anyhow::bail!("duplicate follow with new activity id");
    }
    let inserted = diesel::insert_into(follows::table)
        .values((
            follows::follower_id.eq(&actor.account_id),
            follows::followee_id.eq(&target),
        ))
        .on_conflict((follows::follower_id, follows::followee_id))
        .do_nothing()
        .execute(conn)
        .await?;
    if inserted > 0 {
        notifications::write::notify(conn, &target, &actor.account_id, "follow", None, "")
            .await
            .map_err(|_| anyhow!(inbox::Retryable))?;
    }

    let accept_id = format!("{}/ap/activities/{}", origin(), Uuid::now_v7());
    let local_actor = identity::actor(conn, &target).await?.uri;
    let response = json!({"@context":"https://www.w3.org/ns/activitystreams","id":accept_id,"type":"Accept","actor":local_actor,"object":activity});
    outgoing::delivery(conn, &accept_id, &target, actor.inbox.as_str(), response)
        .await
        .map_err(|_| anyhow!(inbox::Retryable))?;
    live(
        conn,
        "follow.changed",
        &target,
        json!({"actor_id":actor.account_id,"target_id":target,"following":true}),
    )
    .await
}

pub(super) async fn accept(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    follow_uri: &str,
) -> anyhow::Result<()> {
    let request = federation_follows::table
        .inner_join(accounts::table.on(accounts::id.eq(federation_follows::follower_id)))
        .filter(federation_follows::follow_uri.eq(follow_uri))
        .filter(federation_follows::followee_id.eq(&actor.account_id))
        .filter(federation_follows::state.eq("pending"))
        .filter(accounts::host.is_null())
        .select(federation_follows::follower_id)
        .first::<String>(conn)
        .await
        .optional()?;
    let Some(follower_id) = request else {
        return Ok(());
    };
    check_pair(conn, &follower_id, &actor.account_id).await?;
    let changed = diesel::update(federation_follows::table)
        .filter(federation_follows::follow_uri.eq(follow_uri))
        .filter(federation_follows::followee_id.eq(&actor.account_id))
        .filter(federation_follows::state.eq("pending"))
        .set(federation_follows::state.eq("accepted"))
        .execute(conn)
        .await?;
    ensure!(changed == 1, "follow no longer pending");
    federation_follows::table
        .filter(federation_follows::follower_id.eq(&follower_id))
        .filter(federation_follows::followee_id.eq(&actor.account_id))
        .select((
            federation_follows::follower_id,
            federation_follows::followee_id,
            federation_follows::with_replies,
        ))
        .insert_into(follows::table)
        .into_columns((
            follows::follower_id,
            follows::followee_id,
            follows::with_replies,
        ))
        .on_conflict((follows::follower_id, follows::followee_id))
        .do_nothing()
        .execute(conn)
        .await?;
    notifications::write::welcome_follower(conn, &follower_id, &actor.account_id)
        .await
        .map_err(|_| anyhow!(inbox::Retryable))?;
    live(
        conn,
        "follow.changed",
        &follower_id,
        json!({"actor_id":follower_id,"target_id":actor.account_id,"following":true}),
    )
    .await
}

pub(super) async fn reject(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    follow_uri: &str,
) -> anyhow::Result<()> {
    use crate::server::schema::{accounts, federation_follows as requests, follows};
    let filter = || {
        requests::table
            .filter(requests::follow_uri.eq(follow_uri))
            .filter(requests::followee_id.eq(&actor.account_id))
    };
    let Some(follower) = filter()
        .select(requests::follower_id)
        .first::<String>(conn)
        .await
        .optional()?
    else {
        return Ok(());
    };

    let local = accounts::table
        .find(&follower)
        .select(accounts::host.is_null())
        .first::<bool>(conn)
        .await?;
    ensure!(local, "request must originate locally");
    relationships::follows::lock_relationship(conn, &follower, &actor.account_id)
        .await
        .map_err(|_| anyhow!(inbox::Retryable))?;
    if diesel::delete(filter()).execute(conn).await? == 0 {
        return Ok(());
    }
    let affected = diesel::delete(follows::table.find((&follower, &actor.account_id)))
        .execute(conn)
        .await?;
    live(
        conn,
        if affected > 0 {
            "follow.changed"
        } else {
            "follow.request"
        },
        &follower,
        json!({"actor_id":follower,"target_id":actor.account_id}),
    )
    .await
}

pub(super) async fn undo(
    conn: &mut AsyncPgConnection,
    actor: &FederatedActor,
    undone: &str,
    target: Option<&str>,
    pair_undo: bool,
) -> anyhow::Result<()> {
    let followee = match target {
        Some(uri) => Some(local_id(conn, uri).await?),
        None => None,
    };
    let row = revoke_follow_request(
        conn,
        &actor.account_id,
        undone,
        followee.as_deref(),
        pair_undo,
    )
    .await?;
    if row.is_none() && pair_undo {
        return Ok(());
    }
    let followee = row.context("unknown activity to undo")?;
    diesel::delete(follows::table.find((&actor.account_id, &followee)))
        .execute(conn)
        .await?;
    live(
        conn,
        "follow.changed",
        &followee,
        json!({"actor_id":actor.account_id,"target_id":followee,"following":false}),
    )
    .await
}

async fn revoke_follow_request(
    conn: &mut AsyncPgConnection,
    follower: &str,
    undone: &str,
    followee: Option<&str>,
    pair_undo: bool,
) -> QueryResult<Option<String>> {
    use federation_follows as f;

    let known = diesel::alias!(f as known_follow);
    let known_follow = known.filter(known.field(f::follow_uri).eq(undone));
    let known_receipt = federation_receipts::table.find(undone);
    let followee = followee.into_sql::<Nullable<Text>>();
    let same_target = f::followee_id.nullable().eq(followee);
    let exact = f::follow_uri
        .eq(undone)
        .and(followee.is_null().or(same_target));
    let legacy = same_target
        .and(
            f::follow_uri
                .is_null()
                .and(f::state.eq("accepted"))
                .or(pair_undo.into_sql::<Bool>()),
        )
        .and(not(exists(known_follow)))
        .and(not(exists(known_receipt)));
    diesel::delete(
        f::table
            .filter(f::follower_id.eq(follower))
            .filter(exact.or(legacy)),
    )
    .returning(f::followee_id)
    .get_result(conn)
    .await
    .optional()
}

#[cfg(test)]
mod follow_tests {
    use super::*;
    use crate::server::db;
    use diesel_async::AsyncConnection;

    #[test]
    fn legacy_pair_undo_keeps_the_outer_id_opaque() {
        let actor = Url::parse("https://peer.test/users/source").unwrap();
        let pair = "https://peer.test/follows/source/target";
        let mut undo = json!({"type":"Undo","id":"https://peer.test/events/revoke?sequence=42","actor":actor.as_str(),
            "object":{"type":"Follow","id":pair,"actor":actor.as_str(),"object":"https://local.test/ap/actors/target"}});
        assert!(misskey_pair_undo(&actor, &undo));
        undo["object"]["id"] = json!("https://peer.test/follows/another/target");
        assert!(!misskey_pair_undo(&actor, &undo));
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn revoke_follow_keeps_opaque_ids_distinct_from_legacy_pair_ids() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        diesel::insert_into(accounts::table)
            .values(
                [
                    ("follower", "Follower", Some("peer.test")),
                    ("target", "Target", None),
                    ("legacy", "Legacy", None),
                    ("imported", "Imported", None),
                ]
                .iter()
                .map(|(id, name, host)| {
                    (
                        accounts::id.eq(*id),
                        accounts::username.eq(*id),
                        accounts::display_name.eq(*name),
                        accounts::password_hash.eq("!"),
                        accounts::host.eq(host.map(str::to_owned)),
                    )
                })
                .collect::<Vec<_>>(),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_follows::table)
            .values([
                (
                    federation_follows::follower_id.eq("follower"),
                    federation_follows::followee_id.eq("target"),
                    federation_follows::follow_uri
                        .eq(Some("https://peer.test/log;revision=9".to_owned())),
                    federation_follows::state.eq("accepted"),
                ),
                (
                    federation_follows::follower_id.eq("follower"),
                    federation_follows::followee_id.eq("legacy"),
                    federation_follows::follow_uri
                        .eq(Some("https://peer.test/?event=current".to_owned())),
                    federation_follows::state.eq("pending"),
                ),
                (
                    federation_follows::follower_id.eq("follower"),
                    federation_follows::followee_id.eq("imported"),
                    federation_follows::follow_uri.eq(Option::<String>::None),
                    federation_follows::state.eq("accepted"),
                ),
            ])
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_receipts::table)
            .values((
                federation_receipts::activity_uri.eq("https://peer.test/follows/follower/old"),
                federation_receipts::actor_id.eq("follower"),
                federation_receipts::digest.eq("old"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        for (id, followee, pair_undo, expected) in [
            (
                "https://peer.test/log;revision=8",
                Some("target"),
                false,
                None,
            ),
            (
                "https://peer.test/log;revision=9",
                Some("target"),
                false,
                Some("target"),
            ),
            (
                "https://peer.test/follows/follower/old",
                Some("legacy"),
                true,
                None,
            ),
            (
                "https://peer.test/follows/follower/legacy",
                Some("legacy"),
                true,
                Some("legacy"),
            ),
            (
                "https://peer.test/import?id=4",
                Some("imported"),
                false,
                Some("imported"),
            ),
        ] {
            let revoked = revoke_follow_request(&mut conn, "follower", id, followee, pair_undo)
                .await
                .unwrap();
            assert_eq!(revoked.as_deref(), expected, "{id}");
        }
    }

    #[tokio::test]
    #[ignore = "requires a disposable NYATILAKE_TEST_DATABASE_URL"]
    async fn concurrent_follow_undo_deletes_one_request_once() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut first = AsyncPgConnection::establish(&database).await.unwrap();
        let mut second = AsyncPgConnection::establish(&database).await.unwrap();
        diesel::insert_into(accounts::table)
            .values(["race_follower", "race_target"].map(|id| {
                (
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq(id),
                    accounts::password_hash.eq("!"),
                )
            }))
            .execute(&mut first)
            .await
            .unwrap();
        let uri = "https://peer.test/events/follow-race";
        diesel::insert_into(federation_follows::table)
            .values((
                federation_follows::follower_id.eq("race_follower"),
                federation_follows::followee_id.eq("race_target"),
                federation_follows::follow_uri.eq(uri),
                federation_follows::state.eq("pending"),
            ))
            .execute(&mut first)
            .await
            .unwrap();
        let (a, b) = tokio::join!(
            revoke_follow_request(&mut first, "race_follower", uri, None, false),
            revoke_follow_request(&mut second, "race_follower", uri, None, false),
        );
        let revoked = a.unwrap().into_iter().chain(b.unwrap()).collect::<Vec<_>>();
        assert_eq!(revoked, ["race_target"]);
        diesel::delete(
            accounts::table.filter(accounts::id.eq_any(["race_follower", "race_target"])),
        )
        .execute(&mut first)
        .await
        .unwrap();
    }
}
