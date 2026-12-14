mod management;
pub(crate) use management::{detail, manage};

use super::{
    auth, db,
    schema::{accounts, signup_invitations as invites},
};
use crate::models::membership::{
    AdminMember, AdminMemberPage, CreatedSignupInvitation, MemberFilter, SignupInvitation,
    SignupInvitationPage, MEMBER_SEARCH_LIMIT,
};
use crate::server::auth::request::{Admin, AdminMutation};
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use uuid::Uuid;

const PAGE_SIZE: usize = 30;

pub async fn members(
    _admin: Admin,
    after: Option<String>,
    q: Option<String>,
    filter: Option<MemberFilter>,
) -> Result<AdminMemberPage, ServerFnError> {
    let term = q
        .as_deref()
        .unwrap_or_default()
        .trim()
        .trim_start_matches('@');
    if term.chars().count() > MEMBER_SEARCH_LIMIT {
        return Err(auth::error(400, "검색어가 너무 깁니다."));
    }
    let mut conn = db::connection().await?;
    members_page(&mut conn, after, term, filter, None).await
}

async fn members_page(
    conn: &mut AsyncPgConnection,
    after: Option<String>,
    term: &str,
    filter: Option<MemberFilter>,
    id: Option<&str>,
) -> Result<AdminMemberPage, ServerFnError> {
    if after.as_deref().is_some_and(|name| {
        !(1..=128).contains(&name.len())
            || !name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_')
            })
    }) {
        return Err(auth::error(400, "목록 주소가 올바르지 않습니다."));
    }

    let mut query = accounts::table
        .filter(accounts::host.is_null())
        .filter(accounts::withdrawn_at.is_null())
        .order(accounts::username.asc())
        .limit((PAGE_SIZE + 1) as i64)
        .select((
            accounts::id,
            accounts::username,
            accounts::display_name,
            accounts::is_admin,
            accounts::is_bot,
            accounts::is_suspended,
            accounts::created_at,
        ))
        .into_boxed();

    if let Some(after) = after {
        query = query.filter(accounts::username.gt(after));
    }

    if let Some(id) = id {
        query = query.filter(accounts::id.eq(id));
    }
    if !term.is_empty() {
        use super::sql::{lower, strpos};
        query = query.filter(
            strpos(lower(accounts::username), lower(term))
                .gt(0)
                .or(strpos(lower(accounts::display_name), lower(term)).gt(0)),
        );
    }
    query = match filter {
        None => query,
        Some(MemberFilter::Admins) => query.filter(accounts::is_admin),
        Some(MemberFilter::Bots) => query.filter(accounts::is_bot),
        Some(MemberFilter::Suspended) => query.filter(accounts::is_suspended),
    };

    let mut members = query
        .load::<AdminMember>(conn)
        .await
        .map_err(db::internal)?;
    let has_more = members.len() > PAGE_SIZE;
    members.truncate(PAGE_SIZE);

    let next_cursor = members
        .last()
        .filter(|_| has_more)
        .map(|item| item.username.clone());

    Ok(AdminMemberPage {
        members,
        next_cursor,
    })
}

pub async fn invitations(
    _admin: Admin,
    before: Option<String>,
) -> Result<SignupInvitationPage, ServerFnError> {
    let mut query = invites::table
        .order(invites::id.desc())
        .limit((PAGE_SIZE + 1) as i64)
        .select((
            invites::id,
            invites::max_uses,
            invites::used_count,
            invites::revoked,
            invites::created_at,
        ))
        .into_boxed();

    if let Some(before) = before {
        let before = parse_id(&before)?;
        query = query.filter(invites::id.lt(before));
    }

    let mut conn = db::connection().await?;
    let rows = query
        .load::<(String, i32, i32, bool, DateTime<Utc>)>(&mut conn)
        .await
        .map_err(db::internal)?;

    let has_more = rows.len() > PAGE_SIZE;
    let invitations: Vec<_> = rows
        .into_iter()
        .take(PAGE_SIZE)
        .map(
            |(id, max_uses, used_count, revoked, created_at)| SignupInvitation {
                id,
                max_uses,
                used_count,
                revoked,
                created_at,
            },
        )
        .collect();

    let next_cursor = invitations
        .last()
        .filter(|_| has_more)
        .map(|item| item.id.clone());

    Ok(SignupInvitationPage {
        invitations,
        next_cursor,
    })
}

fn parse_id(id: &str) -> Result<String, ServerFnError> {
    Uuid::parse_str(id)
        .map(|id| id.to_string())
        .map_err(|_| auth::error(400, "올바르지 않은 초대 링크 식별자입니다."))
}

pub async fn create(
    _admin: AdminMutation,
    max_uses: i32,
) -> Result<CreatedSignupInvitation, ServerFnError> {
    if max_uses <= 0 {
        return Err(auth::error(400, "사용 한도는 1 이상의 정수여야 합니다."));
    }
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let id = Uuid::now_v7().to_string();
    let mut conn = db::connection().await?;
    diesel::insert_into(invites::table)
        .values((
            invites::id.eq(&id),
            invites::token_hash.eq(auth::token_hash(&token)),
            invites::max_uses.eq(max_uses),
        ))
        .execute(&mut conn)
        .await
        .map_err(db::internal)?;
    let url = format!(
        "{}/signup#{token}",
        super::config().public_url.trim_end_matches('/')
    );
    Ok(CreatedSignupInvitation { id, url })
}

pub async fn revoke(_admin: AdminMutation, id: String) -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;
    if diesel::update(invites::table.find(parse_id(&id)?))
        .set(invites::revoked.eq(true))
        .execute(&mut conn)
        .await
        .map_err(db::internal)?
        == 0
    {
        return Err(auth::error(404, "초대 링크를 찾을 수 없습니다."));
    }
    Ok(())
}

pub async fn check(
    _origin: auth::request::SameOrigin,
    token: String,
) -> Result<bool, ServerFnError> {
    let Some(hash) = invitation_hash(&token) else {
        return Ok(false);
    };
    let mut conn = db::connection().await?;
    available(&mut conn, &hash).await.map_err(db::internal)
}

pub(super) fn invitation_hash(token: &str) -> Option<String> {
    (token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| auth::token_hash(token))
}

pub(super) async fn available(conn: &mut AsyncPgConnection, hash: &str) -> QueryResult<bool> {
    diesel::select(diesel::dsl::exists(
        invites::table
            .filter(invites::token_hash.eq(hash))
            .filter(invites::revoked.eq(false))
            .filter(invites::used_count.lt(invites::max_uses)),
    ))
    .get_result(conn)
    .await
}

pub(super) async fn consume(conn: &mut AsyncPgConnection, hash: &str) -> QueryResult<bool> {
    let count = diesel::update(
        invites::table
            .filter(invites::token_hash.eq(hash))
            .filter(invites::revoked.eq(false))
            .filter(invites::used_count.lt(invites::max_uses)),
    )
    .set(invites::used_count.eq(invites::used_count + 1))
    .execute(conn)
    .await?;
    Ok(count == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel_async::AsyncConnection;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn member_directory_accepts_legacy_cursor_and_excludes_remote_accounts() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let prefix = format!("cursor_{}_", &Uuid::new_v4().simple().to_string()[..8]);
        let legacy = format!("{prefix}29.{}", "x".repeat(90));
        let after_legacy = format!("{prefix}30");
        let mut members: Vec<String> = (0..29).map(|n| format!("{prefix}{n:02}")).collect();
        members.extend([legacy.clone(), after_legacy.clone()]);

        let mut rows: Vec<_> = members
            .iter()
            .map(|name| {
                (
                    accounts::id.eq(Uuid::now_v7().to_string()),
                    accounts::username.eq(name.clone()),
                    accounts::display_name.eq(name.clone()),
                    accounts::password_hash.eq("test-password-hash"),
                    accounts::host.eq(None::<&str>),
                )
            })
            .collect();

        rows.push((
            accounts::id.eq(Uuid::now_v7().to_string()),
            accounts::username.eq(format!("{prefix}28remote")),
            accounts::display_name.eq("Remote".to_owned()),
            accounts::password_hash.eq("!"),
            accounts::host.eq(Some("example.invalid")),
        ));

        diesel::insert_into(accounts::table)
            .values(&rows)
            .execute(&mut conn)
            .await
            .unwrap();

        let first = members_page(&mut conn, Some(prefix), "", None, None)
            .await
            .unwrap();
        assert_eq!(first.members.len(), PAGE_SIZE);
        assert_eq!(first.next_cursor.as_ref(), Some(&legacy));
        assert_eq!(
            first
                .members
                .into_iter()
                .map(|member| member.username)
                .collect::<Vec<_>>(),
            members[..30]
        );
        let second = members_page(&mut conn, first.next_cursor, "", None, None)
            .await
            .unwrap();
        assert_eq!(
            second.members.as_slice().first().unwrap().username,
            after_legacy
        );
        let exact = members_page(&mut conn, None, &legacy.to_uppercase(), None, None)
            .await
            .unwrap();
        assert_eq!(exact.members.len(), 1);
        assert_eq!(exact.members[0].username, legacy);
        let literal = members_page(&mut conn, None, "%_", None, None)
            .await
            .unwrap();
        assert!(literal.members.is_empty());
    }
}
