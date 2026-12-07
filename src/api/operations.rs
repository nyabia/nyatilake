use crate::contracts::operations::{Limits, Status};
use crate::extensions::OperationsPoint;
use dioxus::prelude::*;

#[get("/api/admin/operations/status?id&digest&point")]
pub async fn status(
    id: String,
    digest: String,
    point: OperationsPoint,
) -> Result<Status, ServerFnError> {
    use crate::server::{auth, operations};
    if !auth::require_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    operations::status(&id, &digest, point).await
}

#[post("/api/admin/operations/capacity")]
pub async fn configure(
    id: String,
    digest: String,
    limits: Option<Limits>,
) -> Result<(), ServerFnError> {
    use crate::server::{auth, operations};
    if !auth::mutation_user().await?.is_admin {
        return Err(auth::error(403, "관리자만 이용할 수 있습니다."));
    }
    operations::configure(&id, &digest, limits).await
}
