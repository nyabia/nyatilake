use crate::models::notifications::NotificationPage;
use dioxus::prelude::*;

#[get("/api/notifications?before")]
pub async fn notifications(before: Option<String>) -> Result<NotificationPage, ServerFnError> {
    crate::server::notifications::notifications(before).await
}

#[post("/api/notifications/read")]
pub async fn read_notifications() -> Result<(), ServerFnError> {
    crate::server::notifications::write::read_notifications().await
}
