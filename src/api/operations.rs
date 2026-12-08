use crate::contracts::operations::{Limits, Status};
use crate::extensions::OperationsPoint;
#[cfg(feature = "server")]
use crate::server::auth::request::{Admin, AdminMutation};
use dioxus::prelude::*;

#[get("/api/admin/operations/status?id&digest&point", _: Admin)]
pub async fn status(
    id: String,
    digest: String,
    point: OperationsPoint,
) -> Result<Status, ServerFnError> {
    use crate::server::operations;
    operations::status(&id, &digest, point).await
}

#[post("/api/admin/operations/capacity", _: AdminMutation)]
pub async fn configure(
    id: String,
    digest: String,
    limits: Option<Limits>,
) -> Result<(), ServerFnError> {
    use crate::server::operations;
    operations::configure(&id, &digest, limits).await
}
