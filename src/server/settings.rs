use super::{
    auth, db,
    schema::{accounts, media, site_settings},
};
use crate::models::{Account, AccountMediaQuota, DisplayMode, UpdateSettings, UserSettings};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub async fn effective_quota(
    conn: &mut diesel_async::AsyncPgConnection,
    user: &db::UserRow,
) -> Result<Option<i64>, ServerFnError> {
    if user.media_quota_unlimited || user.media_quota_bytes.is_some() {
        return Ok(user.media_quota_bytes);
    }
    site_settings::table
        .find(true)
        .select(site_settings::default_media_quota_bytes)
        .for_share()
        .first(conn)
        .await
        .map_err(db::internal)
}

pub async fn used_bytes(
    conn: &mut diesel_async::AsyncPgConnection,
    owner_id: &str,
) -> Result<i64, ServerFnError> {
    media::table
        .filter(media::owner_id.eq(owner_id))
        .select(diesel::dsl::sql::<diesel::sql_types::BigInt>(
            "COALESCE(SUM(size_bytes), 0)::bigint",
        ))
        .first(conn)
        .await
        .map_err(db::internal)
}

async fn for_user(user: db::UserRow) -> Result<UserSettings, ServerFnError> {
    let mut conn = db::connection().await?;
    let quota = effective_quota(&mut conn, &user).await?;
    let used = used_bytes(&mut conn, &user.id).await?;
    let follow_locked = super::relationships::follow_approval_required(&mut conn, &user.id)
        .await
        .map_err(db::internal)?;
    Ok(UserSettings {
        follow_locked,
        federation_enabled: super::config().federation_enabled,
        account: user.account(false),
        display_mode: user.display_mode(),
        media_used_bytes: used,
        media_quota_bytes: quota,
        max_upload_bytes: super::config().upload_limit_bytes,
    })
}

pub async fn get() -> Result<UserSettings, ServerFnError> {
    for_user(auth::require_user().await?).await
}

pub async fn update(input: UpdateSettings) -> Result<UserSettings, ServerFnError> {
    update_as(input, auth::mutation_user().await?).await
}

pub async fn update_as(
    input: UpdateSettings,
    user: db::UserRow,
) -> Result<UserSettings, ServerFnError> {
    let user = update_fields(
        user,
        Some((&input.display_name, &input.bio)),
        Some(input.display_mode),
    )
    .await?;
    for_user(user).await
}

pub async fn update_profile(display_name: String, bio: String) -> Result<Account, ServerFnError> {
    let user = auth::mutation_user().await?;
    Ok(update_fields(user, Some((&display_name, &bio)), None)
        .await?
        .account(false))
}

pub async fn update_display(display_mode: DisplayMode) -> Result<DisplayMode, ServerFnError> {
    let user = auth::mutation_user().await?;
    Ok(update_fields(user, None, Some(display_mode))
        .await?
        .display_mode())
}

async fn update_fields(
    user: db::UserRow,
    profile: Option<(&str, &str)>,
    display_mode: Option<DisplayMode>,
) -> Result<db::UserRow, ServerFnError> {
    auth::ensure_local_actor(&user)?;
    let profile = profile.map(|(name, bio)| (name.trim(), bio));
    if profile.is_some_and(|(name, bio)| {
        name.is_empty() || name.chars().count() > 50 || bio.chars().count() > 500
    }) {
        return Err(auth::error(
            400,
            "표시 이름은 1~50자, 소개는 500자까지 작성할 수 있습니다.",
        ));
    }

    let mut conn = db::connection().await?;
    let mode = display_mode.map(|mode| match mode {
        DisplayMode::Single => "single",
        DisplayMode::Deck => "deck",
    });

    (*conn)
        .transaction::<db::UserRow, db::TransactionError, _>(async |conn| {
            super::posts::ensure_outbox_budget(conn).await?;

            let previous_profile = if profile.is_some() {
                Some(
                    accounts::table
                        .find(&user.id)
                        .select((accounts::display_name, accounts::bio))
                        .for_update()
                        .first::<(String, String)>(conn)
                        .await
                        .map_err(db::internal)?,
                )
            } else {
                None
            };

            let updated = diesel::update(accounts::table.find(&user.id))
                .set((
                    profile.map(|(name, _)| accounts::display_name.eq(name)),
                    profile.map(|(_, bio)| accounts::bio.eq(bio)),
                    mode.map(|mode| accounts::display_mode.eq(mode)),
                ))
                .returning(db::UserRow::as_returning())
                .get_result::<db::UserRow>(conn)
                .await
                .map_err(db::internal)?;

            if previous_profile
                .is_some_and(|(name, bio)| name != updated.display_name || bio != updated.bio)
            {
                super::federation::outgoing::enqueue_actor_updated(conn, &user.id).await?;
            }

            super::posts::emit_event(
                conn,
                "settings.updated",
                &user.id,
                1,
                serde_json::json!({"account_id":user.id}),
            )
            .await?;

            Ok(updated)
        })
        .await
        .map_err(|e| e.0)
}

pub async fn set_quota(username: String, quota: AccountMediaQuota) -> Result<(), ServerFnError> {
    let user = auth::mutation_user().await?;
    if !user.is_admin {
        return Err(auth::error(
            403,
            "관리자만 누적 용량 한도를 변경할 수 있습니다.",
        ));
    }

    let bytes = match quota {
        AccountMediaQuota::Bytes(n) if n >= 0 => Some(n),
        AccountMediaQuota::Bytes(_) => {
            return Err(auth::error(400, "용량 한도는 0 이상이어야 합니다."));
        }
        AccountMediaQuota::Inherit | AccountMediaQuota::Unlimited => None,
    };

    let mut conn = db::connection().await?;
    let changed = diesel::update(
        accounts::table
            .filter(accounts::host.is_null())
            .filter(accounts::username.eq(username.trim().to_ascii_lowercase())),
    )
    .set((
        accounts::media_quota_bytes.eq(bytes),
        accounts::media_quota_unlimited.eq(quota == AccountMediaQuota::Unlimited),
    ))
    .execute(&mut conn)
    .await
    .map_err(db::internal)?;

    if changed == 0 {
        return Err(auth::error(404, "사용자를 찾을 수 없습니다."));
    }
    Ok(())
}
