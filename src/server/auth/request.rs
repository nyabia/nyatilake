use super::{
    ensure_local_actor, error, login_required, require_same_origin, session_hash_from_headers,
    user_from_session_hash, UserRow,
};
use dioxus::{
    fullstack::FullstackContext,
    prelude::ServerFnError,
    server::axum::{
        extract::FromRequestParts,
        http::{header, request::Parts, HeaderValue, StatusCode},
        response::{IntoResponse, Response},
        Json,
    },
};
use std::{convert::Infallible, sync::Arc};
use tokio::sync::OnceCell;

pub(crate) struct Public;
pub(crate) struct SameOrigin(());
pub(crate) struct OptionalViewer(Option<Arc<Identity>>);
pub(crate) struct Session<const MUTATION: bool, const ADMIN: bool>(Arc<Identity>);
pub(crate) type Member = Session<false, false>;
pub(crate) type MemberMutation = Session<true, false>;
pub(crate) type Admin = Session<false, true>;
pub(crate) type AdminMutation = Session<true, true>;

struct Identity {
    user: UserRow,
    session_hash: String,
}

type SessionLookup = Arc<OnceCell<Result<Option<Arc<Identity>>, ServerFnError>>>;

impl<const MUTATION: bool, const ADMIN: bool> Session<MUTATION, ADMIN> {
    pub(crate) fn user(&self) -> &UserRow {
        &self.0.user
    }

    pub(crate) fn into_user(self) -> UserRow {
        match Arc::try_unwrap(self.0) {
            Ok(identity) => identity.user,
            Err(identity) => identity.user.clone(),
        }
    }

    pub(in crate::server) fn session_hash(&self) -> &str {
        &self.0.session_hash
    }
}

impl OptionalViewer {
    pub(crate) fn user(&self) -> Option<&UserRow> {
        self.0.as_ref().map(|identity| &identity.user)
    }

    pub(crate) fn id(&self) -> Option<&str> {
        self.user().map(|user| user.id.as_str())
    }
}

impl FromRequestParts<FullstackContext> for Public {
    type Rejection = Infallible;

    async fn from_request_parts(_: &mut Parts, _: &FullstackContext) -> Result<Self, Infallible> {
        Ok(Self)
    }
}

impl FromRequestParts<FullstackContext> for SameOrigin {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        ctx: &FullstackContext,
    ) -> Result<Self, AuthRejection> {
        private_response(ctx);
        require_same_origin(&parts.headers)?;
        Ok(Self(()))
    }
}

impl FromRequestParts<FullstackContext> for OptionalViewer {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        ctx: &FullstackContext,
    ) -> Result<Self, AuthRejection> {
        if parts.headers.contains_key(header::COOKIE) {
            private_response(ctx);
        }
        Ok(Self(session(ctx).await?))
    }
}

impl<const MUTATION: bool, const ADMIN: bool> FromRequestParts<FullstackContext>
    for Session<MUTATION, ADMIN>
{
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        ctx: &FullstackContext,
    ) -> Result<Self, AuthRejection> {
        private_response(ctx);
        if MUTATION {
            require_same_origin(&parts.headers)?;
        }
        let identity = session(ctx).await?.ok_or_else(login_required)?;
        ensure_local_actor(&identity.user)?;
        if ADMIN && !identity.user.is_admin {
            return Err(error(403, "관리자만 이용할 수 있습니다.").into());
        }
        Ok(Self(identity))
    }
}

pub(crate) async fn current_viewer() -> Result<OptionalViewer, ServerFnError> {
    let ctx =
        FullstackContext::current().ok_or_else(|| error(500, "요청 문맥을 확인할 수 없습니다."))?;
    if ctx.parts_mut().headers.contains_key(header::COOKIE) {
        private_response(&ctx);
    }
    Ok(OptionalViewer(session(&ctx).await?))
}

async fn session(ctx: &FullstackContext) -> Result<Option<Arc<Identity>>, ServerFnError> {
    let (lookup, session_hash) = {
        let mut parts = ctx.parts_mut();
        if let Some(lookup) = parts.extensions.get::<SessionLookup>() {
            if let Some(result) = lookup.get() {
                return result.clone();
            }
        }
        let Some(hash) = session_hash_from_headers(&parts.headers) else {
            return Ok(None);
        };
        (
            parts
                .extensions
                .get_or_insert_default::<SessionLookup>()
                .clone(),
            hash,
        )
    };
    lookup
        .get_or_init(|| async move {
            Ok(user_from_session_hash(&session_hash)
                .await?
                .map(|user| Arc::new(Identity { user, session_hash })))
        })
        .await
        .clone()
}

pub(super) fn private_response(ctx: &FullstackContext) {
    ctx.add_response_header(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
}

pub(crate) struct AuthRejection(ServerFnError);

impl From<ServerFnError> for AuthRejection {
    fn from(error: ServerFnError) -> Self {
        Self(error)
    }
}

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        // Extractor failures bypass Dioxus's normal ServerFnError encoder.
        let status = match &self.0 {
            ServerFnError::ServerError { code, .. } => {
                StatusCode::from_u16(*code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let body = serde_json::json!({
            "code": status.as_u16(),
            "message": self.0.to_string(),
            "data": self.0,
        });
        (status, Json(body)).into_response()
    }
}

#[cfg(test)]
mod tests;
