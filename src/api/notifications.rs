use crate::models::notifications::NotificationPage;
#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation};
use dioxus::prelude::*;

#[get("/api/notifications?before", member: Member)]
pub async fn notifications(before: Option<String>) -> Result<NotificationPage, ServerFnError> {
    crate::server::notifications::notifications(&member.user().id, before).await
}

#[get("/api/notifications/unread?viewer_id", member: Member)]
pub async fn unread_notifications(viewer_id: String) -> Result<bool, ServerFnError> {
    if member.user().id != viewer_id {
        return Err(crate::server::auth::error(401, "로그인이 필요합니다."));
    }
    crate::server::notifications::unread_notifications(&member.user().id).await
}

#[post("/api/notifications/read", member: MemberMutation)]
pub async fn read_notifications() -> Result<(), ServerFnError> {
    crate::server::notifications::write::read_notifications_as(member.into_user()).await
}
