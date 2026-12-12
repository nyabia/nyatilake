use crate::models::reports::{ReportDetail, ReportPage};
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation, MemberMutation};
use dioxus::prelude::*;

#[post("/api/reports", member: MemberMutation)]
pub async fn submit_report(
    target_account_id: Option<String>,
    note_id: Option<String>,
    reason: String,
) -> Result<(), ServerFnError> {
    crate::server::reports::submit(member, target_account_id, note_id, reason).await
}

#[get("/api/admin/reports?status&before", admin: Admin)]
pub async fn list_reports(
    status: String,
    before: Option<i64>,
) -> Result<ReportPage, ServerFnError> {
    crate::server::reports::list(admin, status, before).await
}

#[get("/api/admin/reports/{id}", admin: Admin)]
pub async fn report_detail(id: i64) -> Result<ReportDetail, ServerFnError> {
    crate::server::reports::detail(admin, id).await
}

#[post("/api/admin/reports/{id}", admin: AdminMutation)]
pub async fn handle_report(id: i64, status: String) -> Result<(), ServerFnError> {
    crate::server::reports::handle(admin, id, status).await
}
