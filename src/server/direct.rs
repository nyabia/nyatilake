use super::{auth, db, schema::misskey_note_recipients as recipients};
use diesel::{
    prelude::*,
    sql_types::{Array, Bool, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::BTreeSet;

#[derive(QueryableByName)]
pub(super) struct Account {
    #[diesel(sql_type=Text)]
    pub id: String,
    #[diesel(sql_type=Bool)]
    pub local: bool,
}

pub(super) async fn participants(
    conn: &mut AsyncPgConnection,
    parent: &str,
) -> QueryResult<Vec<String>> {
    #[derive(QueryableByName)]
    struct Member {
        #[diesel(sql_type=Text)]
        id: String,
    }
    Ok(diesel::sql_query("SELECT author_id AS id FROM notes WHERE id=$1 UNION SELECT account_id FROM misskey_note_recipients WHERE note_id=$1")
        .bind::<Text,_>(parent).load::<Member>(conn).await?.into_iter().map(|m|m.id).collect())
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
    sender: &db::UserRow,
) -> Result<(), ServerFnError> {
    use super::schema::accounts;

    for handle in handles {
        if handle.is_empty() || handle.len() > 320 {
            return Err(auth::error(400, "올바른 수신자 주소를 입력해 주세요."));
        }
        let Some((name, host)) = handle.split_once('@') else {
            continue;
        };

        let mut conn = db::connection().await?;
        let known = diesel::select(diesel::dsl::exists(
            accounts::table
                .filter(accounts::username.eq(name))
                .filter(accounts::host.eq(host)),
        ))
        .get_result::<bool>(&mut conn)
        .await
        .map_err(db::internal)?;

        if known {
            continue;
        }

        let allowed = diesel::select(
            diesel::dsl::sql::<Bool>("federation_contact_allowed(")
                .bind::<Text, _>(host)
                .sql(",true)"),
        )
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
    let members = if let Some(parent) = parent {
        participants(conn, parent).await.map_err(db::internal)?
    } else {
        vec![]
    };

    let selected: BTreeSet<_> = handles
        .iter()
        .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
        .collect();

    if selected.len() > 32 || selected.iter().any(|h| h.is_empty() || h.len() > 320) {
        return Err(auth::error(
            400,
            "수신자는 정확한 계정 주소로 32명까지 지정할 수 있습니다.",
        ));
    }

    let ids = if selected.is_empty() {
        members
            .iter()
            .filter(|id| id.as_str() != author)
            .cloned()
            .collect()
    } else {
        let handles: Vec<_> = selected.into_iter().collect();
        let rows=diesel::sql_query("SELECT a.id,a.host IS NULL AS local FROM unnest($1::text[]) h JOIN accounts a ON a.username=split_part(h,'@',1) AND (a.host IS NULL AND h=a.username OR h=a.username||'@'||a.host) WHERE NOT a.is_suspended AND a.id<>$2 AND (a.host IS NULL OR federation_contact_allowed(a.host,true))")
            .bind::<Array<Text>,_>(&handles).bind::<Text,_>(author).load::<Account>(conn).await.map_err(db::internal)?;
        if rows.len() != handles.len() {
            return Err(auth::error(400, "지정한 수신자에게 보낼 수 없습니다."));
        }
        rows.into_iter().map(|a| a.id).collect::<Vec<_>>()
    };

    if ids.is_empty() || ids.len() > 32 {
        return Err(auth::error(
            400,
            "다이렉트 글을 받을 계정을 1~32명 멘션해 주세요.",
        ));
    }

    if parent.is_some() && ids.iter().any(|id| !members.contains(id)) {
        return Err(auth::error(
            403,
            "원래 수신 범위 안에서만 보낼 수 있습니다.",
        ));
    }

    #[derive(QueryableByName)]
    struct Eligible {
        #[diesel(sql_type=Bool)]
        allowed: bool,
    }
    let check=diesel::sql_query("SELECT NOT EXISTS(SELECT FROM accounts a WHERE a.id=ANY($1) AND
        (a.is_suspended OR a.host IS NOT NULL AND (NOT $3 OR NOT federation_contact_allowed(a.host,true))
         OR EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id))))) AS allowed")
        .bind::<Array<Text>,_>(&ids).bind::<Text,_>(author).bind::<Bool,_>(super::config().federation_enabled)
        .get_result::<Eligible>(conn).await.map_err(db::internal)?;
    if !check.allowed {
        return Err(auth::error(403, "지정한 수신자에게 보낼 수 없습니다."));
    }
    Ok(ids)
}

pub(super) async fn addressed_accounts(
    conn: &mut AsyncPgConnection,
    addresses: &[String],
    author: &str,
) -> QueryResult<Vec<Account>> {
    let base = super::federation::origin();
    diesel::sql_query("WITH addressed AS (
        SELECT f.account_id AS id FROM federation_actors f WHERE f.actor_uri=ANY($1)
        UNION SELECT a.id FROM unnest($1::text[]) u JOIN accounts a ON a.id=substr(u,length($3)+12) AND u=$3||'/ap/actors/'||a.id
            WHERE a.host IS NULL AND NOT EXISTS(SELECT FROM federation_local_keys k WHERE k.account_id=a.id AND k.misskey_id IS NOT NULL)
        UNION SELECT k.account_id FROM unnest($1::text[]) u JOIN federation_local_keys k ON k.misskey_id=substr(u,length($3)+8) AND u=$3||'/users/'||k.misskey_id)
        SELECT a.id,a.host IS NULL AS local FROM addressed JOIN accounts a USING(id)
        WHERE a.id<>$2 AND NOT a.is_suspended AND NOT federation_has_rule(a.host,'blocked') AND NOT EXISTS(SELECT FROM blocks WHERE (blocker_id,blocked_id) IN ((a.id,$2),($2,a.id)))")
        .bind::<Array<Text>,_>(addresses).bind::<Text,_>(author).bind::<Text,_>(&base).load(conn).await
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
