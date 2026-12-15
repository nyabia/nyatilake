use crate::models::notifications::NotificationPage;
#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation};
use dioxus::prelude::*;

#[get("/api/notifications?before&through&viewer_id", member: Member)]
pub async fn notifications(
    before: Option<String>,
    through: Option<String>,
    viewer_id: Option<String>,
) -> Result<NotificationPage, ServerFnError> {
    check_viewer(&member.user().id, viewer_id.as_deref())?;
    crate::server::notifications::notifications(&member.user().id, before, through).await
}

#[get("/api/notifications/unread?viewer_id", member: Member)]
pub async fn unread_notifications(viewer_id: String) -> Result<bool, ServerFnError> {
    check_viewer(&member.user().id, Some(&viewer_id))?;
    crate::server::notifications::unread_notifications(&member.user().id).await
}

#[post("/api/notifications/read", member: MemberMutation)]
pub async fn read_notifications(viewer_id: Option<String>) -> Result<(), ServerFnError> {
    check_viewer(&member.user().id, viewer_id.as_deref())?;
    crate::server::notifications::write::read_notifications_as(member.into_user()).await
}

#[cfg(feature = "server")]
fn check_viewer(actual: &str, expected: Option<&str>) -> Result<(), ServerFnError> {
    if expected.is_some_and(|id| id != actual) {
        return Err(crate::server::auth::error(401, "로그인이 필요합니다."));
    }
    Ok(())
}
