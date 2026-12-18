use super::{
    accounts::UserRow,
    auth, db,
    schema::{
        accounts, blocks, federation_actors, federation_local_keys,
        misskey_note_recipients as recipients, notes,
    },
    sql::{federation_contact_allowed, federation_has_rule, lower},
};
use crate::models::mentions::MAX_DIRECT_RECIPIENTS;
use diesel::{
    dsl::{exists, not},
    prelude::*,
    sql_types::Bool,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::BTreeSet;

#[derive(Queryable)]
pub(super) struct Account {
    pub id: String,
    pub local: bool,
}

pub(super) async fn participants(
    conn: &mut AsyncPgConnection,
    parent: &str,
) -> QueryResult<Vec<String>> {
    notes::table
        .filter(notes::id.eq(parent))
        .select(notes::author_id)
        .union(
            recipients::table
                .filter(recipients::note_id.eq(parent))
                .select(recipients::account_id),
        )
        .load::<String>(conn)
        .await
}

pub(super) fn normalize_handles(handles: &mut Vec<String>) {
    if handles.is_empty() {
        return;
    }
    let origin = super::federation::origin();
    let authority = origin
        .split_once("://")
        .map(|(_, host)| host)
        .unwrap_or_default();
    for handle in handles.iter_mut() {
        let canonical = handle.trim().trim_start_matches('@').to_ascii_lowercase();
        *handle = match canonical.split_once('@') {
            Some((user, host)) if host.eq_ignore_ascii_case(authority) => user.to_owned(),
            _ => canonical,
        };
    }
    handles.sort_unstable();
    handles.dedup();
}

pub(super) async fn resolve_handles(
    handles: &mut [String],
    sender: &UserRow,
) -> Result<(), ServerFnError> {
    use super::schema::accounts;

    for handle in handles {
        if !nyatilake_mfm::is_valid_acct(handle) {
            return Err(auth::error(400, "올바른 수신자 주소를 입력해 주세요."));
        }
        let Some((name, host)) = handle.split_once('@') else {
            continue;
        };

        let mut conn = db::connection().await?;
        let known = diesel::select(diesel::dsl::exists(
            accounts::table
                .filter(lower(accounts::username).eq(name))
                .filter(lower(accounts::host.assume_not_null()).eq(host)),
        ))
        .get_result::<bool>(&mut conn)
        .await
        .map_err(db::internal)?;

        if known {
            continue;
        }

        let allowed = diesel::select(federation_contact_allowed(host, true))
            .get_result::<bool>(&mut conn)
            .await
            .map_err(db::internal)?;
        drop(conn);
        if !allowed {
            return Err(auth::error(403, "지정한 수신자에게 보낼 수 없습니다."));
        }
        *handle = super::federation::actor::resolve_remote_actor_as(handle.clone(), sender.clone())
            .await?
            .handle()
            .to_ascii_lowercase();
    }
    Ok(())
}

pub(super) async fn select(
    conn: &mut AsyncPgConnection,
    author: &str,
    handles: &[String],
    parent: Option<&str>,
) -> Result<Vec<String>, ServerFnError> {
    select_scoped(conn, author, handles, RecipientScope::Direct { parent }).await
}

pub(super) async fn select_reply(
    conn: &mut AsyncPgConnection,
    author: &str,
    handles: &[String],
    audience: Option<&str>,
) -> Result<Vec<String>, ServerFnError> {
    select_scoped(
        conn,
        author,
        handles,
        RecipientScope::Reply {
            followers_of: audience,
        },
    )
    .await
}

enum RecipientScope<'a> {
    Direct { parent: Option<&'a str> },
    Reply { followers_of: Option<&'a str> },
}

async fn select_scoped(
    conn: &mut AsyncPgConnection,
    author: &str,
    handles: &[String],
    scope: RecipientScope<'_>,
) -> Result<Vec<String>, ServerFnError> {
    let members = match scope {
        RecipientScope::Direct {
            parent: Some(parent),
        } => Some(participants(conn, parent).await.map_err(db::internal)?),
        _ => None,
    };

    let selected: BTreeSet<_> = handles
        .iter()
        .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
        .collect();

    if selected.len() > MAX_DIRECT_RECIPIENTS
        || selected
            .iter()
            .any(|h| h.is_empty() || h.len() > nyatilake_mfm::MAX_ACCT_BYTES)
    {
        return Err(auth::error(
            400,
            format!(
                "수신자는 정확한 계정 주소로 {MAX_DIRECT_RECIPIENTS}명까지 지정할 수 있습니다."
            ),
        ));
    }

    let ids: Vec<String> = if selected.is_empty() {
        if matches!(scope, RecipientScope::Direct { parent: None }) {
            vec![author.to_owned()]
        } else {
            members
                .iter()
                .flatten()
                .filter(|id| id.as_str() != author)
                .cloned()
                .collect()
        }
    } else {
        let handles: Vec<_> = selected.into_iter().collect();
        let usernames = handles.iter().map(|handle| {
            handle
                .split_once('@')
                .map_or(handle.as_str(), |(username, _)| username)
        });
        let username = lower(accounts::username);
        let remote_handle = username
            .concat("@")
            .concat(lower(accounts::host.assume_not_null()));
        let rows = accounts::table
            .filter(username.eq_any(usernames))
            .filter(
                accounts::host
                    .is_null()
                    .and(username.eq_any(&handles))
                    .or(accounts::host
                        .is_not_null()
                        .and(remote_handle.eq_any(&handles))),
            )
            .select((
                accounts::id,
                diesel::dsl::case_when(accounts::host.is_null(), username).otherwise(remote_handle),
            ))
            .load::<(String, String)>(conn)
            .await
            .map_err(db::internal)?;
        let distinct: BTreeSet<_> = rows.iter().map(|(_, handle)| handle).collect();
        if rows.len() != handles.len() || distinct.len() != handles.len() {
            return Err(auth::error(400, "지정한 수신자에게 보낼 수 없습니다."));
        }
        rows.into_iter().map(|(id, _)| id).collect()
    };

    if (matches!(scope, RecipientScope::Direct { .. }) && ids.is_empty())
        || ids.len() > MAX_DIRECT_RECIPIENTS
    {
        return Err(auth::error(
            400,
            format!("다이렉트 글을 받을 계정을 1~{MAX_DIRECT_RECIPIENTS}명 멘션해 주세요."),
        ));
    }

    if members
        .as_ref()
        .is_some_and(|members| ids.iter().any(|id| !members.contains(id)))
    {
        return Err(auth::error(
            403,
            "원래 수신 범위 안에서만 보낼 수 있습니다.",
        ));
    }

    if ids.is_empty() {
        return Ok(ids);
    }
    if let RecipientScope::Reply {
        followers_of: Some(audience),
    } = scope
    {
        let members = crate::server::schema::follows::table
            .filter(crate::server::schema::follows::followee_id.eq(audience))
            .select(crate::server::schema::follows::follower_id);
        let outside = accounts::table
            .filter(accounts::id.eq_any(&ids))
            .filter(accounts::id.ne(audience))
            .filter(accounts::id.ne_all(members))
            .select(accounts::id);
        if diesel::select(exists(outside))
            .get_result::<bool>(conn)
            .await
            .map_err(db::internal)?
        {
            return Err(auth::error(
                403,
                "원래 수신 범위 안에서만 보낼 수 있습니다.",
            ));
        }
    }
    let reject_remote = (!super::config().federation_enabled)
        .into_sql::<Bool>()
        .or(not(federation_contact_allowed(accounts::host, true)));
    let ineligible = accounts::table
        .filter(accounts::id.eq_any(&ids))
        .filter(
            accounts::is_suspended
                .or(accounts::host.is_not_null().and(reject_remote))
                .or(blocked_by_either(author)),
        )
        .select(accounts::id);
    let denied = diesel::select(exists(ineligible))
        .get_result::<bool>(conn)
        .await
        .map_err(db::internal)?;
    if denied {
        return Err(auth::error(403, "지정한 수신자에게 보낼 수 없습니다."));
    }
    Ok(ids)
}

#[diesel::dsl::auto_type]
fn blocked_by_either<'a>(author: &'a str) -> _ {
    exists(
        blocks::table
            .filter(
                blocks::blocker_id
                    .eq(accounts::id)
                    .and(blocks::blocked_id.eq(author))
                    .or(blocks::blocker_id
                        .eq(author)
                        .and(blocks::blocked_id.eq(accounts::id))),
            )
            .select(blocks::blocker_id),
    )
}

pub(super) async fn addressed_accounts(
    conn: &mut AsyncPgConnection,
    addresses: &[String],
    author: &str,
) -> QueryResult<Vec<Account>> {
    let base = super::federation::origin();
    let local_ids = addresses
        .iter()
        .filter_map(|uri| uri.strip_prefix(&base)?.strip_prefix("/ap/actors/"));
    let imported_ids = addresses
        .iter()
        .filter_map(|uri| uri.strip_prefix(&base)?.strip_prefix("/users/"));
    let local = diesel::alias!(accounts as addressed_local);
    let local_id = local.field(accounts::id);
    let imported = federation_local_keys::table
        .filter(federation_local_keys::account_id.eq(local_id))
        .filter(federation_local_keys::misskey_id.is_not_null())
        .select(federation_local_keys::account_id);
    let native_accounts = local
        .filter(local_id.eq_any(local_ids))
        .filter(local.field(accounts::host).is_null())
        .filter(not(exists(imported)))
        .select(local_id);
    let legacy_accounts = federation_local_keys::table
        .filter(federation_local_keys::misskey_id.eq_any(imported_ids))
        .select(federation_local_keys::account_id);
    let remote_accounts = federation_actors::table
        .filter(federation_actors::actor_uri.eq_any(addresses))
        .select(federation_actors::account_id);

    accounts::table
        .filter(
            accounts::id.eq_any(
                remote_accounts
                    .union_all(native_accounts)
                    .union_all(legacy_accounts),
            ),
        )
        .filter(accounts::id.ne(author))
        .filter(not(accounts::is_suspended))
        .filter(not(federation_has_rule(accounts::host, "blocked")))
        .filter(not(blocked_by_either(author)))
        .select((accounts::id, accounts::host.is_null()))
        .load(conn)
        .await
}

pub(super) async fn store(
    conn: &mut AsyncPgConnection,
    note: &str,
    ids: &[String],
) -> QueryResult<()> {
    let rows = ids
        .iter()
        .map(|id| (recipients::note_id.eq(note), recipients::account_id.eq(id)))
        .collect::<Vec<_>>();
    diesel::insert_into(recipients::table)
        .values(rows)
        .on_conflict_do_nothing()
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use diesel_async::{AsyncConnection, SimpleAsyncConnection};

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn recipient_batches_respect_parent_and_block_boundaries() {
        crate::server::CONFIG.get_or_init(|| {
            crate::server::config::Config::parse_from(["test", "--federation-enabled"])
        });
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        #[expect(clippy::disallowed_methods, reason = "one static fixture row set for the recipient matrix")]
        conn.batch_execute(
            "INSERT INTO accounts(id,username,display_name,password_hash,host) VALUES
                ('direct_sender','sender','Sender','!',NULL),
                ('direct_native','native','Native','!',NULL),
                ('direct_import','legacy','Imported','!',NULL),
                ('direct_peer','peer','Peer','!','peer.example');
             INSERT INTO federation_local_keys(account_id,public_key,private_key,misskey_id,misskey_key_suffix)
                VALUES ('direct_import','unused','unused','legacy-id','#main-key');
             INSERT INTO federation_actors(account_id,actor_uri,inbox_uri,public_key_id,public_key,raw_json)
                VALUES ('direct_peer','https://peer.example/u/peer','https://peer.example/inbox','unused','unused','{}');
             INSERT INTO notes(id,author_id,audience_id,text,visibility,request_id,local_author)
                VALUES ('direct_parent','direct_sender','direct_sender','','specified','direct_parent',true);
             INSERT INTO misskey_note_recipients(note_id,account_id) VALUES
                ('direct_parent','direct_native'), ('direct_parent','direct_peer');",
        )
        .await
        .unwrap();

        let origin = crate::server::federation::origin();
        let addresses = [
            format!("{origin}/ap/actors/direct_native"),
            format!("{origin}/users/legacy-id"),
            "https://peer.example/u/peer".into(),
        ];
        let addressed = addressed_accounts(&mut conn, &addresses, "direct_sender")
            .await
            .unwrap();
        assert_eq!(
            addressed
                .iter()
                .map(|a| (a.id.as_str(), a.local))
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                ("direct_native", true),
                ("direct_import", true),
                ("direct_peer", false)
            ]),
        );
        let handles = ["@NATIVE".into(), "peer@peer.example".into()];
        let mut selected = select(&mut conn, "direct_sender", &handles, Some("direct_parent"))
            .await
            .unwrap();
        selected.sort_unstable();
        assert_eq!(selected, ["direct_native", "direct_peer"]);
        let err = select(
            &mut conn,
            "direct_sender",
            &["legacy".into()],
            Some("direct_parent"),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ServerFnError::ServerError { code: 403, .. }));

        assert!(
            select_reply(&mut conn, "direct_sender", &[], Some("direct_sender"))
                .await
                .unwrap()
                .is_empty()
        );
        let err = select_reply(
            &mut conn,
            "direct_native",
            &["legacy".into()],
            Some("direct_sender"),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ServerFnError::ServerError { code: 403, .. }));
        assert_eq!(
            select_reply(&mut conn, "direct_sender", &["legacy".into()], None)
                .await
                .unwrap(),
            ["direct_import"],
        );
        assert_eq!(
            select_reply(
                &mut conn,
                "direct_native",
                &["sender".into()],
                Some("direct_sender")
            )
            .await
            .unwrap(),
            ["direct_sender"],
        );

        diesel::insert_into(blocks::table)
            .values((
                blocks::blocker_id.eq("direct_peer"),
                blocks::blocked_id.eq("direct_sender"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let err = select(&mut conn, "direct_sender", &handles, Some("direct_parent"))
            .await
            .unwrap_err();
        assert!(matches!(err, ServerFnError::ServerError { code: 403, .. }));
        let addressed = addressed_accounts(&mut conn, &addresses, "direct_sender")
            .await
            .unwrap();
        assert_eq!(
            addressed
                .iter()
                .map(|a| a.id.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["direct_native", "direct_import"]),
        );
    }
}
