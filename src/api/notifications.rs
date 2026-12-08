use crate::models::notifications::NotificationPage;
#[cfg(feature = "server")]
use crate::server::auth::request::{Member, MemberMutation};
use dioxus::prelude::*;

#[get("/api/notifications?before", member: Member)]
pub async fn notifications(before: Option<String>) -> Result<NotificationPage, ServerFnError> {
    crate::server::notifications::notifications(&member.user().id, before).await
}

#[post("/api/notifications/read", member: MemberMutation)]
pub async fn read_notifications() -> Result<(), ServerFnError> {
    crate::server::notifications::write::read_notifications_as(member.into_user()).await
}
