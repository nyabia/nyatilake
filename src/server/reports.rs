use crate::models::reports::{
    Report, ReportAccount, ReportAction, ReportDetail, ReportPage, MAX_REPORT_REASON_CHARS,
};
use crate::server::auth::request::{Admin, AdminMutation, MemberMutation};
use crate::server::{
    auth,
    db::{self, TransactionError},
    note_access,
    schema::{accounts, notes},
};
use chrono::{DateTime, Duration, Utc};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::HashMap;

diesel::table! {
    abuse_reports (id) {
        id -> BigInt, reporter_id -> Text, target_account_id -> Text, note_id -> Nullable<Text>,
        reason -> Text, status -> Text, created_at -> Timestamptz,
    }
}
diesel::table! {
    abuse_report_actions (id) {
        id -> BigInt, report_id -> BigInt, actor_id -> Text, action -> Text, created_at -> Timestamptz,
    }
}

const PAGE_SIZE: usize = 30;
const DAILY_REPORT_LIMIT: i64 = 10;
#[derive(Queryable, Selectable)]
#[diesel(table_name = abuse_reports)]
struct ReportRow {
    id: i64,
    reporter_id: String,
    target_account_id: String,
    note_id: Option<String>,
    reason: String,
    status: String,
    created_at: DateTime<Utc>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = accounts)]
struct AccountRow {
    id: String,
    username: String,
    host: Option<String>,
}

async fn project_reports(
    conn: &mut AsyncPgConnection,
    rows: Vec<ReportRow>,
) -> Result<Vec<Report>, ServerFnError> {
    let ids: Vec<_> = rows
        .iter()
        .flat_map(|row| [&row.reporter_id, &row.target_account_id])
        .collect();
    let accounts = accounts::table
        .filter(accounts::id.eq_any(ids))
        .select(AccountRow::as_select())
        .load::<AccountRow>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .map(|row| {
            let account = ReportAccount {
                id: row.id,
                username: row.username,
                host: row.host,
            };
            (account.id.clone(), account)
        })
        .collect::<HashMap<_, _>>();
    Ok(rows
        .into_iter()
        .map(|row| Report {
            id: row.id,
            reporter: accounts.get(&row.reporter_id).cloned(),
            target: accounts.get(&row.target_account_id).cloned(),
            reporter_id: row.reporter_id,
            target_account_id: row.target_account_id,
            note_id: row.note_id,
            reason: row.reason,
            status: row.status,
            created_at: row.created_at,
        })
        .collect())
}

pub async fn submit(
    member: MemberMutation,
    target: Option<String>,
    note: Option<String>,
    reason: String,
) -> Result<(), ServerFnError> {
    let reason = reason.trim().to_owned();
    if reason.is_empty()
        || reason.chars().count() > MAX_REPORT_REASON_CHARS
        || target.is_some() == note.is_some()
    {
        return Err(auth::error(400, "신고 대상과 사유를 확인해 주세요."));
    }
    if target
        .as_ref()
        .or(note.as_ref())
        .is_some_and(|id| id.is_empty() || id.len() > 256)
    {
        return Err(auth::error(400, "신고 대상을 확인해 주세요."));
    }
    let user = member.into_user();
    auth::ensure_local_actor(&user)?;
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), TransactionError, _>(async move |conn| {
            accounts::table
                .find(&user.id)
                .filter(accounts::host.is_null())
                .filter(accounts::is_suspended.eq(false))
                .for_update()
                .select(accounts::id)
                .first::<String>(conn)
                .await
                .optional()
                .map_err(db::internal)?
                .ok_or_else(|| auth::error(403, "계정을 사용할 수 없습니다."))?;
            let target_id = if let Some(id) = &note {
                let author = notes::table
                    .find(id)
                    .for_update()
                    .select(notes::author_id)
                    .first::<String>(conn)
                    .await
                    .optional()
                    .map_err(db::internal)?
                    .ok_or_else(|| auth::error(404, "글을 찾을 수 없거나 볼 수 없습니다."))?;
                if !note_access::can_view_note_with(conn, Some(&user.id), id).await? {
                    return Err(auth::error(404, "글을 찾을 수 없거나 볼 수 없습니다.").into());
                }
                author
            } else {
                let id = target.as_ref().expect("exactly one target");
                accounts::table
                    .find(id)
                    .filter(note_access::profile_media_visible(Some(&user.id)))
                    .for_update()
                    .select(accounts::id)
                    .first::<String>(conn)
                    .await
                    .optional()
                    .map_err(db::internal)?
                    .ok_or_else(|| auth::error(404, "계정을 찾을 수 없거나 볼 수 없습니다."))?
            };
            if target_id == user.id {
                return Err(auth::error(400, "자신을 신고할 수 없습니다.").into());
            }
            let mut duplicates = abuse_reports::table
                .filter(abuse_reports::reporter_id.eq(&user.id))
                .filter(abuse_reports::status.eq("open"))
                .into_boxed();
            duplicates = if let Some(id) = &note {
                duplicates.filter(abuse_reports::note_id.eq(id))
            } else {
                duplicates
                    .filter(abuse_reports::note_id.is_null())
                    .filter(abuse_reports::target_account_id.eq(&target_id))
            };
            if diesel::select(diesel::dsl::exists(duplicates))
                .get_result::<bool>(conn)
                .await
                .map_err(db::internal)?
            {
                return Err(auth::error(409, "이미 접수한 신고입니다.").into());
            }
            let count = abuse_reports::table
                .filter(abuse_reports::reporter_id.eq(&user.id))
                .filter(abuse_reports::created_at.ge(Utc::now() - Duration::days(1)))
                .count()
                .get_result::<i64>(conn)
                .await
                .map_err(db::internal)?;
            if count >= DAILY_REPORT_LIMIT {
                return Err(auth::error(
                    429,
                    "신고 횟수 제한에 도달했습니다. 나중에 다시 시도해 주세요.",
                )
                .into());
            }
            diesel::insert_into(abuse_reports::table)
                .values((
                    abuse_reports::reporter_id.eq(&user.id),
                    abuse_reports::target_account_id.eq(target_id),
                    abuse_reports::note_id.eq(note),
                    abuse_reports::reason.eq(reason),
                ))
                .execute(conn)
                .await
                .map_err(db::internal)?;
            Ok(())
        })
        .await
        .map_err(|error| error.0)
}

pub async fn list(
    _admin: Admin,
    status: String,
    before: Option<i64>,
) -> Result<ReportPage, ServerFnError> {
    if !matches!(status.as_str(), "open" | "resolved" | "dismissed" | "all")
        || before.is_some_and(|id| id <= 0)
    {
        return Err(auth::error(400, "목록 조건이 올바르지 않습니다."));
    }
    let mut conn = db::connection().await?;
    let mut query = abuse_reports::table
        .order(abuse_reports::id.desc())
        .limit((PAGE_SIZE + 1) as i64)
        .into_boxed();
    if status != "all" {
        query = query.filter(abuse_reports::status.eq(status));
    }
    if let Some(id) = before {
        query = query.filter(abuse_reports::id.lt(id));
    }
    let rows = query
        .select(ReportRow::as_select())
        .load::<ReportRow>(&mut conn)
        .await
        .map_err(db::internal)?;
    let more = rows.len() > PAGE_SIZE;
    let items = project_reports(&mut conn, rows.into_iter().take(PAGE_SIZE).collect()).await?;
    let next_cursor = items.last().filter(|_| more).map(|item| item.id);
    Ok(ReportPage { items, next_cursor })
}

pub async fn detail(admin: Admin, id: i64) -> Result<ReportDetail, ServerFnError> {
    let mut conn = db::connection().await?;
    let row = abuse_reports::table
        .find(id)
        .select(ReportRow::as_select())
        .first::<ReportRow>(&mut conn)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "신고를 찾을 수 없습니다."))?;
    let report = project_reports(&mut conn, vec![row]).await?.remove(0);
    let readable_note = if let Some(id) = &report.note_id {
        note_access::can_view_note_with(&mut conn, Some(&admin.user().id), id).await?
    } else {
        false
    };
    let actions = abuse_report_actions::table
        .filter(abuse_report_actions::report_id.eq(id))
        .order(abuse_report_actions::id.asc())
        .select((
            abuse_report_actions::actor_id,
            abuse_report_actions::action,
            abuse_report_actions::created_at,
        ))
        .load::<(String, String, DateTime<Utc>)>(&mut conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .map(|(actor_id, action, created_at)| ReportAction {
            actor_id,
            action,
            created_at,
        })
        .collect();
    Ok(ReportDetail {
        report,
        actions,
        readable_note,
    })
}

pub async fn handle(admin: AdminMutation, id: i64, status: String) -> Result<(), ServerFnError> {
    if !matches!(status.as_str(), "resolved" | "dismissed") {
        return Err(auth::error(400, "처리 상태가 올바르지 않습니다."));
    }
    let actor = admin.user().id.clone();
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), TransactionError, _>(async move |conn| {
            accounts::table
                .find(&actor)
                .filter(accounts::host.is_null())
                .filter(accounts::is_admin.eq(true))
                .filter(accounts::is_suspended.eq(false))
                .for_update()
                .select(accounts::id)
                .first::<String>(conn)
                .await
                .optional()
                .map_err(db::internal)?
                .ok_or_else(|| auth::error(403, "관리 권한이 없습니다."))?;
            let current = abuse_reports::table
                .find(id)
                .for_update()
                .select(abuse_reports::status)
                .first::<String>(conn)
                .await
                .optional()
                .map_err(db::internal)?
                .ok_or_else(|| auth::error(404, "신고를 찾을 수 없습니다."))?;
            if current != "open" {
                return Err(auth::error(409, "이미 처리된 신고입니다.").into());
            }
            diesel::update(abuse_reports::table.find(id))
                .set(abuse_reports::status.eq(&status))
                .execute(conn)
                .await
                .map_err(db::internal)?;
            diesel::insert_into(abuse_report_actions::table)
                .values((
                    abuse_report_actions::report_id.eq(id),
                    abuse_report_actions::actor_id.eq(actor),
                    abuse_report_actions::action.eq(status),
                ))
                .execute(conn)
                .await
                .map_err(db::internal)?;
            Ok(())
        })
        .await
        .map_err(|error| error.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel_async::AsyncPgConnection;
    use uuid::Uuid;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn open_reports_are_unique_and_private_notes_remain_private() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let suffix = &Uuid::new_v4().simple().to_string()[..12];
        let reporter = format!("reporter_{suffix}");
        let author = format!("author_{suffix}");
        let staff = format!("staff_{suffix}");
        for id in [&reporter, &author, &staff] {
            diesel::insert_into(accounts::table)
                .values((
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq(id),
                    accounts::password_hash.eq("test"),
                ))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        let note = format!("note_{suffix}");
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq(&note),
                notes::author_id.eq(&author),
                notes::audience_id.eq(&author),
                notes::text.eq("private"),
                notes::visibility.eq("followers"),
                notes::request_id.eq("report-test"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        assert!(
            !note_access::can_view_note_with(&mut conn, Some(&staff), &note)
                .await
                .unwrap()
        );
        assert!(
            note_access::can_view_note_with(&mut conn, Some(&author), &note)
                .await
                .unwrap()
        );

        let values = (
            abuse_reports::reporter_id.eq(&reporter),
            abuse_reports::target_account_id.eq(&author),
            abuse_reports::note_id.eq(Some(&note)),
            abuse_reports::reason.eq("test"),
        );
        assert_eq!(
            diesel::insert_into(abuse_reports::table)
                .values(&values)
                .on_conflict_do_nothing()
                .execute(&mut conn)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            diesel::insert_into(abuse_reports::table)
                .values(&values)
                .on_conflict_do_nothing()
                .execute(&mut conn)
                .await
                .unwrap(),
            0
        );
        diesel::update(abuse_reports::table.filter(abuse_reports::reporter_id.eq(&reporter)))
            .set(abuse_reports::status.eq("dismissed"))
            .execute(&mut conn)
            .await
            .unwrap();
        assert_eq!(
            diesel::insert_into(abuse_reports::table)
                .values(&values)
                .on_conflict_do_nothing()
                .execute(&mut conn)
                .await
                .unwrap(),
            1
        );
    }
}
