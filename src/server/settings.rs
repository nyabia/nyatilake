pub(crate) mod deck;
pub(crate) mod profile;

use super::{
    accounts::UserRow,
    auth, db,
    schema::{account_appearance, accounts, media, site_settings},
};
use crate::models::{
    account::{Account, MAX_BIO_CHARS},
    feed::FeedKind,
    membership::AccountMediaQuota,
    note::Visibility,
    preferences::{
        Appearance, AppearanceFields, ColorTheme, DisplayMode, FontSize, Notice, UpdateSettings,
        UserSettings, ViewerSettings,
    },
};
use diesel::{prelude::*, OptionalExtension};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub async fn effective_quota(
    conn: &mut AsyncPgConnection,
    user: &UserRow,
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
    conn: &mut AsyncPgConnection,
    owner_id: &str,
) -> Result<i64, ServerFnError> {
    use diesel::sql_types::{BigInt, Nullable, Numeric};

    diesel::define_sql_function! {
        fn int8(value: Nullable<Numeric>) -> Nullable<BigInt>;
    }
    diesel::define_sql_function! {
        fn coalesce(value: Nullable<BigInt>, fallback: BigInt) -> BigInt;
    }

    media::table
        .filter(media::owner_id.eq(owner_id))
        .select(int8(diesel::dsl::sum(
            media::size_bytes + coalesce(media::preview_size_bytes, 0_i64),
        )))
        .get_result::<Option<i64>>(conn)
        .await
        .map(|bytes| bytes.unwrap_or_default())
        .map_err(db::internal)
}

pub(crate) async fn for_user(user: &UserRow) -> Result<UserSettings, ServerFnError> {
    let mut conn = db::connection().await?;
    read_user_settings(&mut conn, user).await
}

pub(crate) async fn viewer_for_user(user: &UserRow) -> Result<ViewerSettings, ServerFnError> {
    let mut conn = db::connection().await?;
    read_viewer_settings(&mut conn, user).await
}

async fn read_user_settings(
    conn: &mut AsyncPgConnection,
    user: &UserRow,
) -> Result<UserSettings, ServerFnError> {
    Ok(UserSettings {
        viewer: read_viewer_settings(conn, user).await?,
        media_used_bytes: used_bytes(conn, &user.id).await?,
        media_quota_bytes: effective_quota(conn, user).await?,
    })
}

async fn read_viewer_settings(
    conn: &mut AsyncPgConnection,
    user: &UserRow,
) -> Result<ViewerSettings, ServerFnError> {
    let follow_locked = super::relationships::follow_approval_required(conn, &user.id)
        .await
        .map_err(db::internal)?;
    let preferences = read_preferences(conn, &user.id).await?;
    let config = super::config();
    Ok(ViewerSettings {
        follow_locked,
        federation_enabled: config.federation_enabled,
        appearance: preferences.appearance,
        account: user.account(false),
        display_mode: user.display_mode(),
        mobile_primary_feed: preferences.mobile_primary_feed,
        dismissed_notices: preferences.dismissed_notices,
        max_upload_bytes: config.upload_limit_bytes,
        default_visibility: preferences.default_visibility,
    })
}

pub async fn update_as(
    input: UpdateSettings,
    user: UserRow,
) -> Result<UserSettings, ServerFnError> {
    let user = update_fields(
        user,
        Some((&input.display_name, &input.bio)),
        Some(input.display_mode),
        None,
    )
    .await?;
    for_user(&user).await
}

pub async fn update_profile(
    user: UserRow,
    display_name: String,
    bio: String,
    is_cat: Option<bool>,
) -> Result<Account, ServerFnError> {
    Ok(update_fields(
        user,
        Some((&display_name, &bio)),
        None,
        is_cat.map(profile::Edit::LegacyCat),
    )
    .await?
    .account(false))
}

pub async fn update_display(
    user: UserRow,
    display_mode: DisplayMode,
    expected_account_id: Option<&str>,
) -> Result<DisplayMode, ServerFnError> {
    auth::require_expected_account(&user.id, expected_account_id)?;
    Ok(update_fields(user, None, Some(display_mode), None)
        .await?
        .display_mode())
}

#[derive(Default)]
pub(crate) struct AccountPreferences {
    pub appearance: Appearance,
    pub default_visibility: Option<Visibility>,
    pub mobile_primary_feed: FeedKind,
    pub dismissed_notices: i16,
}

/// Read the private preferences needed to bootstrap the viewer without loading quota data.
pub(crate) async fn preferences_for(user_id: &str) -> Result<AccountPreferences, ServerFnError> {
    let mut conn = db::connection().await?;
    read_preferences(&mut conn, user_id).await
}

pub async fn dismiss_notice(
    viewer: &str,
    expected_account: &str,
    notice: Notice,
) -> Result<i16, ServerFnError> {
    auth::require_expected_account(viewer, Some(expected_account))?;
    let mut conn = db::connection().await?;
    store_dismissal(&mut conn, viewer, notice).await
}

async fn store_dismissal(
    conn: &mut AsyncPgConnection,
    account_id: &str,
    notice: Notice,
) -> Result<i16, ServerFnError> {
    use account_appearance::dismissed_notices;
    use diesel::sql_types::SmallInt;
    diesel::define_sql_function! {
        fn int2or(existing: SmallInt, additional: SmallInt) -> SmallInt;
    }

    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            super::outbox::ensure_outbox_budget(conn).await?;
            let saved = diesel::insert_into(account_appearance::table)
                .values((
                    account_appearance::account_id.eq(account_id),
                    dismissed_notices.eq(notice.bit()),
                ))
                .on_conflict(account_appearance::account_id)
                .do_update()
                .set(dismissed_notices.eq(int2or(dismissed_notices, notice.bit())))
                .returning(dismissed_notices)
                .get_result(conn)
                .await
                .map_err(db::internal)?;

            super::outbox::emit_event(
                conn,
                "settings.updated",
                account_id,
                1,
                serde_json::json!({"account_id": account_id}),
            )
            .await?;
            Ok(saved)
        })
        .await
        .map_err(|error| error.0)
}

pub async fn update_mobile_primary_feed(
    viewer: &str,
    feed: FeedKind,
    expected_account_id: Option<&str>,
) -> Result<FeedKind, ServerFnError> {
    auth::require_expected_account(viewer, expected_account_id)?;
    let mut conn = db::connection().await?;
    store_mobile_primary_feed(&mut conn, viewer, feed).await?;
    Ok(feed)
}

async fn store_mobile_primary_feed(
    conn: &mut AsyncPgConnection,
    account_id: &str,
    feed: FeedKind,
) -> Result<(), ServerFnError> {
    let stored = match feed {
        FeedKind::Home => "home",
        FeedKind::Local => "local",
        FeedKind::Social => "social",
        FeedKind::Global => "global",
    };
    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            super::outbox::ensure_outbox_budget(conn).await?;
            diesel::insert_into(account_appearance::table)
                .values((
                    account_appearance::account_id.eq(account_id),
                    account_appearance::mobile_primary_feed.eq(stored),
                ))
                .on_conflict(account_appearance::account_id)
                .do_update()
                .set(account_appearance::mobile_primary_feed.eq(stored))
                .execute(conn)
                .await
                .map_err(db::internal)?;

            super::outbox::emit_event(
                conn,
                "settings.updated",
                account_id,
                1,
                serde_json::json!({"account_id": account_id}),
            )
            .await?;
            Ok(())
        })
        .await
        .map_err(|error| error.0)
}

/// Stores only the preference column; appearance and every other preference
/// keep their committed values.
pub async fn update_default_visibility(
    user: &UserRow,
    default_visibility: Option<Visibility>,
    expected_account_id: Option<&str>,
) -> Result<UserSettings, ServerFnError> {
    auth::require_expected_account(&user.id, expected_account_id)?;
    let stored = default_visibility.map(visibility_name);

    let mut conn = db::connection().await?;
    store_default_visibility(&mut conn, &user.id, stored).await?;
    read_user_settings(&mut conn, user).await
}

async fn store_default_visibility(
    conn: &mut AsyncPgConnection,
    account_id: &str,
    stored: Option<&str>,
) -> Result<(), ServerFnError> {
    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            super::outbox::ensure_outbox_budget(conn).await?;

            diesel::insert_into(account_appearance::table)
                .values((
                    account_appearance::account_id.eq(account_id),
                    account_appearance::default_visibility.eq(stored),
                ))
                .on_conflict(account_appearance::account_id)
                .do_update()
                .set(account_appearance::default_visibility.eq(stored))
                .execute(conn)
                .await
                .map_err(db::internal)?;

            super::outbox::emit_event(
                conn,
                "settings.updated",
                account_id,
                1,
                serde_json::json!({"account_id":account_id}),
            )
            .await?;

            Ok(())
        })
        .await
        .map_err(|error| error.0)
}

fn parse_visibility(value: &str) -> Visibility {
    match value {
        "home" => Visibility::Home,
        "followers" => Visibility::Followers,
        "specified" => Visibility::Specified,
        _ => Visibility::Public,
    }
}

fn visibility_name(value: Visibility) -> &'static str {
    match value {
        Visibility::Public => "public",
        Visibility::Home => "home",
        Visibility::Followers => "followers",
        Visibility::Specified => "specified",
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = account_appearance)]
struct StoredAppearance {
    theme: String,
    accent_color: Option<String>,
    font_size: String,
}

impl From<StoredAppearance> for Appearance {
    fn from(row: StoredAppearance) -> Self {
        Self {
            theme: theme_from_db(&row.theme),
            accent_color: row.accent_color,
            font_size: font_size_from_db(&row.font_size),
        }
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = account_appearance)]
struct StoredPreferences {
    #[diesel(embed)]
    appearance: StoredAppearance,
    default_visibility: Option<String>,
    mobile_primary_feed: String,
    dismissed_notices: i16,
}

async fn read_preferences(
    conn: &mut AsyncPgConnection,
    user_id: &str,
) -> Result<AccountPreferences, ServerFnError> {
    let row = account_appearance::table
        .find(user_id)
        .select(StoredPreferences::as_select())
        .first(conn)
        .await
        .optional()
        .map_err(db::internal)?;

    let Some(row) = row else {
        return Ok(AccountPreferences::default());
    };
    Ok(AccountPreferences {
        appearance: row.appearance.into(),
        default_visibility: row.default_visibility.as_deref().map(parse_visibility),
        dismissed_notices: row.dismissed_notices,
        mobile_primary_feed: match row.mobile_primary_feed.as_str() {
            "local" => FeedKind::Local,
            "social" => FeedKind::Social,
            "global" => FeedKind::Global,
            _ => FeedKind::Home,
        },
    })
}

pub async fn update_appearance(
    viewer: &str,
    input: Appearance,
    fields: Option<AppearanceFields>,
    expected_account_id: Option<&str>,
) -> Result<Appearance, ServerFnError> {
    auth::require_expected_account(viewer, expected_account_id)?;
    let changes = AppearanceChanges::from_input(input, fields)?;
    let mut conn = db::connection().await?;
    store_appearance(&mut conn, viewer, changes).await
}

#[derive(Insertable, AsChangeset)]
#[diesel(table_name = account_appearance)]
struct AppearanceChanges {
    theme: Option<&'static str>,
    // Omitted leaves the column alone; Some(None) clears the accent.
    accent_color: Option<Option<String>>,
    font_size: Option<&'static str>,
}

impl AppearanceChanges {
    fn from_input(
        input: Appearance,
        fields: Option<AppearanceFields>,
    ) -> Result<Self, ServerFnError> {
        let writes_theme = fields != Some(AppearanceFields::FontSize);
        let accent_color = if writes_theme {
            Some(
                input
                    .accent_color
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(validate_accent_color)
                    .transpose()?,
            )
        } else {
            None
        };
        Ok(Self {
            theme: writes_theme.then(|| theme_to_db(input.theme)),
            accent_color,
            font_size: (fields != Some(AppearanceFields::Theme))
                .then(|| font_size_to_db(input.font_size)),
        })
    }
}

/// Budget check, upsert and outbox event commit together: a rejected event
/// must not leave the new appearance stored.
async fn store_appearance(
    conn: &mut AsyncPgConnection,
    account_id: &str,
    changes: AppearanceChanges,
) -> Result<Appearance, ServerFnError> {
    (*conn)
        .transaction::<_, db::TransactionError, _>(async |conn| {
            super::outbox::ensure_outbox_budget(conn).await?;

            let stored = diesel::insert_into(account_appearance::table)
                .values((account_appearance::account_id.eq(account_id), &changes))
                .on_conflict(account_appearance::account_id)
                .do_update()
                .set(&changes)
                .returning(StoredAppearance::as_returning())
                .get_result::<StoredAppearance>(conn)
                .await
                .map_err(db::internal)?;

            super::outbox::emit_event(
                conn,
                "settings.updated",
                account_id,
                1,
                serde_json::json!({"account_id":account_id}),
            )
            .await?;

            Ok(stored.into())
        })
        .await
        .map_err(|error| error.0)
}

fn validate_accent_color(value: &str) -> Result<String, ServerFnError> {
    let valid = value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit());
    if valid {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(auth::error(
            400,
            "강조 색은 #RRGGBB 형식의 16진수 색상이어야 합니다.",
        ))
    }
}

fn theme_from_db(value: &str) -> ColorTheme {
    if value == "dark" {
        ColorTheme::Dark
    } else {
        ColorTheme::Light
    }
}

fn theme_to_db(value: ColorTheme) -> &'static str {
    match value {
        ColorTheme::Light => "light",
        ColorTheme::Dark => "dark",
    }
}

fn font_size_from_db(value: &str) -> FontSize {
    match value {
        "very_small" => FontSize::VerySmall,
        "small" => FontSize::Small,
        "large" => FontSize::Large,
        "very_large" => FontSize::VeryLarge,
        _ => FontSize::Normal,
    }
}

fn font_size_to_db(value: FontSize) -> &'static str {
    match value {
        FontSize::VerySmall => "very_small",
        FontSize::Small => "small",
        FontSize::Normal => "normal",
        FontSize::Large => "large",
        FontSize::VeryLarge => "very_large",
    }
}

async fn update_fields(
    user: UserRow,
    profile: Option<(&str, &str)>,
    display_mode: Option<DisplayMode>,
    edit: Option<profile::Edit<'_>>,
) -> Result<UserRow, ServerFnError> {
    auth::ensure_local_actor(&user)?;
    let profile = profile.map(|(name, bio)| (name.trim(), bio));
    if profile.is_some_and(|(name, bio)| {
        name.is_empty() || name.chars().count() > 50 || bio.chars().count() > MAX_BIO_CHARS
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
        .transaction::<UserRow, db::TransactionError, _>(async |conn| {
            super::outbox::ensure_outbox_budget(conn).await?;

            let previous_profile = if profile.is_some() {
                Some(
                    accounts::table
                        .find(&user.id)
                        .select((
                            accounts::display_name,
                            accounts::bio,
                            accounts::extension_properties,
                            accounts::extension_revision,
                        ))
                        .for_update()
                        .first::<(String, String, serde_json::Value, i64)>(conn)
                        .await
                        .map_err(db::internal)?,
                )
            } else {
                None
            };
            let properties = match (edit, previous_profile.as_ref()) {
                (Some(edit), Some((_, _, current, revision))) => {
                    profile::patch(conn, current, *revision, edit).await?
                }
                _ => None,
            };

            let updated = diesel::update(accounts::table.find(&user.id))
                .set((
                    profile.map(|(name, _)| accounts::display_name.eq(name)),
                    profile.map(|(_, bio)| accounts::bio.eq(bio)),
                    properties.map(|next| accounts::extension_properties.eq(next)),
                    mode.map(|mode| accounts::display_mode.eq(mode)),
                ))
                .returning(UserRow::as_returning())
                .get_result::<UserRow>(conn)
                .await
                .map_err(db::internal)?;

            if previous_profile.is_some_and(|(name, bio, _, revision)| {
                name != updated.display_name
                    || bio != updated.bio
                    || revision != updated.extension_revision
            }) {
                super::federation::outgoing::enqueue_actor_updated(conn, &user.id).await?;
            }

            super::outbox::emit_event(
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

pub async fn set_quota(
    _admin: auth::request::AdminMutation,
    username: String,
    quota: AccountMediaQuota,
) -> Result<(), ServerFnError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        media::row::MediaRow,
        schema::{account_appearance, accounts, outbox},
    };
    use clap::Parser;
    use diesel_async::{AsyncConnection, RunQueryDsl};

    async fn test_connection() -> AsyncPgConnection {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        conn
    }

    async fn insert_account(conn: &mut AsyncPgConnection, id: &str) -> UserRow {
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq(id),
                accounts::username.eq(id),
                accounts::display_name.eq(id),
                accounts::password_hash.eq("!"),
            ))
            .returning(UserRow::as_returning())
            .get_result(conn)
            .await
            .unwrap()
    }

    async fn settings_event_count(conn: &mut AsyncPgConnection, id: &str) -> i64 {
        outbox::table
            .filter(outbox::object_id.eq(id))
            .filter(outbox::event_type.eq("settings.updated"))
            .count()
            .get_result(conn)
            .await
            .unwrap()
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn quota_counts_both_objects_but_attachment_size_is_the_download() {
        let mut conn = test_connection().await;
        let owner = "rendition_quota";
        let user = insert_account(&mut conn, owner).await;

        for (id, size, preview) in [
            ("large_image", 103_i64, Some(21_i64)),
            ("legacy_image", 47, None),
        ] {
            let row = diesel::insert_into(media::table)
                .values((
                    media::id.eq(id),
                    media::owner_id.eq(owner),
                    media::storage_key.eq(id),
                    media::mime_type.eq("image/webp"),
                    media::size_bytes.eq(size),
                    media::preview_storage_key.eq(preview.map(|_| "large_preview")),
                    media::preview_size_bytes.eq(preview),
                ))
                .returning(MediaRow::as_returning())
                .get_result::<MediaRow>(&mut conn)
                .await
                .unwrap();
            assert_eq!(row.attachment().unwrap().size_bytes, Some(size));
        }
        let full = read_user_settings(&mut conn, &user).await.unwrap();
        assert_eq!(full.media_used_bytes, 171);
        assert_eq!(
            full.viewer,
            read_viewer_settings(&mut conn, &user).await.unwrap()
        );
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn appearance_update_commits_with_its_event_or_not_at_all() {
        let mut conn = test_connection().await;
        let owner = "appearance_owner";
        insert_account(&mut conn, owner).await;
        diesel::insert_into(account_appearance::table)
            .values(account_appearance::account_id.eq(owner))
            .execute(&mut conn)
            .await
            .unwrap();

        let initial = Appearance {
            theme: ColorTheme::Dark,
            accent_color: Some(" #AABBCC ".to_owned()),
            font_size: FontSize::Large,
        };
        let expected = Appearance {
            theme: ColorTheme::Dark,
            accent_color: Some("#aabbcc".to_owned()),
            font_size: FontSize::Large,
        };

        let changes = AppearanceChanges::from_input(initial, None).unwrap();
        let stored = store_appearance(&mut conn, owner, changes).await.unwrap();
        assert_eq!(stored, expected);
        assert_eq!(
            read_preferences(&mut conn, owner).await.unwrap().appearance,
            expected
        );
        assert_eq!(settings_event_count(&mut conn, owner).await, 1);

        // Saturate the outbox so the budget check rejects the next write; the
        // appearance must keep its committed value and gain no event.
        let limit = crate::server::config().outbox_limit;
        let pending = outbox::table
            .filter(outbox::delivered_at.is_null())
            .count()
            .get_result::<i64>(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(outbox::table)
            .values(
                (0..limit - pending)
                    .map(|n| {
                        (
                            outbox::id.eq(format!("budget_filler_{n}")),
                            outbox::event_type.eq("budget.filler"),
                            outbox::object_id.eq("budget_filler"),
                            outbox::object_version.eq(1_i64),
                            outbox::payload.eq(serde_json::json!({})),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .execute(&mut conn)
            .await
            .unwrap();

        let changes =
            AppearanceChanges::from_input(Appearance::default(), Some(AppearanceFields::Theme))
                .unwrap();
        let rejected = store_appearance(&mut conn, owner, changes).await;
        assert!(matches!(
            rejected,
            Err(ServerFnError::ServerError { code: 503, .. })
        ));
        assert_eq!(
            read_preferences(&mut conn, owner).await.unwrap().appearance,
            expected
        );
        assert_eq!(settings_event_count(&mut conn, owner).await, 1);
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn scoped_appearance_saves_preserve_settings_from_stale_payloads() {
        let mut conn = test_connection().await;
        let owner = "scoped_appearance_owner";
        insert_account(&mut conn, owner).await;

        let font = Appearance {
            theme: ColorTheme::Dark,
            accent_color: Some("ignored even if invalid".to_owned()),
            font_size: FontSize::Large,
        };
        let theme = Appearance {
            theme: ColorTheme::Dark,
            accent_color: Some("#aabbcc".to_owned()),
            font_size: FontSize::Normal,
        };
        for (scope, input, expected) in [
            (
                AppearanceFields::FontSize,
                font,
                Appearance {
                    font_size: FontSize::Large,
                    ..Appearance::default()
                },
            ),
            (
                AppearanceFields::Theme,
                theme,
                Appearance {
                    theme: ColorTheme::Dark,
                    accent_color: Some("#aabbcc".to_owned()),
                    font_size: FontSize::Large,
                },
            ),
            (
                AppearanceFields::FontSize,
                Appearance {
                    font_size: FontSize::Small,
                    ..Appearance::default()
                },
                Appearance {
                    theme: ColorTheme::Dark,
                    accent_color: Some("#aabbcc".to_owned()),
                    font_size: FontSize::Small,
                },
            ),
            (
                AppearanceFields::Theme,
                Appearance::default(),
                Appearance {
                    font_size: FontSize::Small,
                    ..Appearance::default()
                },
            ),
        ] {
            let changes = AppearanceChanges::from_input(input, Some(scope)).unwrap();
            assert_eq!(
                store_appearance(&mut conn, owner, changes).await.unwrap(),
                expected
            );
            assert_eq!(
                read_preferences(&mut conn, owner).await.unwrap().appearance,
                expected
            );
        }
        assert_eq!(settings_event_count(&mut conn, owner).await, 4);
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn settings_mutations_reject_stale_accounts() {
        let mut conn = test_connection().await;
        let user = insert_account(&mut conn, "active_settings_account").await;
        let stale = Some("previous_settings_account");

        let display = update_display(user.clone(), DisplayMode::Deck, stale).await;
        let appearance = update_appearance(
            &user.id,
            Appearance {
                accent_color: Some("also invalid".to_owned()),
                ..Appearance::default()
            },
            Some(AppearanceFields::Theme),
            stale,
        )
        .await;
        let visibility = update_default_visibility(&user, Some(Visibility::Followers), stale).await;
        for result in [
            display.map(|_| ()),
            appearance.map(|_| ()),
            visibility.map(|_| ()),
        ] {
            assert!(matches!(
                result,
                Err(ServerFnError::ServerError { code: 412, .. })
            ));
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn default_visibility_changes_alone_and_keeps_appearance() {
        let mut conn = test_connection().await;
        let owner = "visibility_owner";
        let user = insert_account(&mut conn, owner).await;
        let appearance = Appearance {
            theme: ColorTheme::Dark,
            accent_color: Some("#aabbcc".to_owned()),
            font_size: FontSize::Large,
        };
        diesel::insert_into(account_appearance::table)
            .values((
                account_appearance::account_id.eq(owner),
                account_appearance::theme.eq("dark"),
                account_appearance::accent_color.eq("#aabbcc"),
                account_appearance::font_size.eq("large"),
                account_appearance::default_visibility.eq("home"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        for visibility in [Some(Visibility::Followers), None] {
            store_default_visibility(&mut conn, owner, visibility.map(visibility_name))
                .await
                .unwrap();
            let saved = read_user_settings(&mut conn, &user).await.unwrap();
            assert_eq!(saved.viewer.appearance, appearance);
            assert_eq!(saved.viewer.default_visibility, visibility);
        }
        assert_eq!(settings_event_count(&mut conn, owner).await, 2);
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn mobile_primary_feed_is_per_account_and_survives_unrelated_writes() {
        let mut conn = test_connection().await;
        let owner = "mobile_feed_owner";
        let other = "mobile_feed_other";
        for id in [owner, other] {
            insert_account(&mut conn, id).await;
        }
        assert_eq!(
            read_preferences(&mut conn, owner)
                .await
                .unwrap()
                .mobile_primary_feed,
            FeedKind::Home
        );

        for notice in [Notice::Direct, Notice::Edit, Notice::Direct] {
            store_dismissal(&mut conn, owner, notice).await.unwrap();
        }
        assert_eq!(
            read_preferences(&mut conn, other)
                .await
                .unwrap()
                .dismissed_notices,
            0
        );
        assert!(dismiss_notice(owner, other, Notice::ReplyScope)
            .await
            .is_err());

        store_mobile_primary_feed(&mut conn, owner, FeedKind::Local)
            .await
            .unwrap();
        let changes = AppearanceChanges::from_input(
            Appearance {
                theme: ColorTheme::Dark,
                font_size: FontSize::Large,
                accent_color: None,
            },
            None,
        )
        .unwrap();
        store_appearance(&mut conn, owner, changes).await.unwrap();
        store_default_visibility(&mut conn, owner, Some("followers"))
            .await
            .unwrap();
        diesel::update(accounts::table.find(owner))
            .set(accounts::display_mode.eq("deck"))
            .execute(&mut conn)
            .await
            .unwrap();
        assert_eq!(
            read_preferences(&mut conn, owner)
                .await
                .unwrap()
                .mobile_primary_feed,
            FeedKind::Local
        );
        assert_eq!(
            read_preferences(&mut conn, other)
                .await
                .unwrap()
                .mobile_primary_feed,
            FeedKind::Home
        );

        store_mobile_primary_feed(&mut conn, owner, FeedKind::Global)
            .await
            .unwrap();
        let preferences = read_preferences(&mut conn, owner).await.unwrap();
        assert_eq!(preferences.mobile_primary_feed, FeedKind::Global);
        assert_eq!(
            preferences.dismissed_notices,
            Notice::Direct.bit() | Notice::Edit.bit()
        );
        assert_eq!(preferences.appearance.theme, ColorTheme::Dark);
        assert_eq!(preferences.appearance.font_size, FontSize::Large);
        assert_eq!(preferences.default_visibility, Some(Visibility::Followers));
        assert_eq!(
            accounts::table
                .find(owner)
                .select(accounts::display_mode)
                .first::<String>(&mut conn)
                .await
                .unwrap(),
            "deck"
        );

        store_mobile_primary_feed(&mut conn, owner, FeedKind::Home)
            .await
            .unwrap();
        assert_eq!(
            read_preferences(&mut conn, owner)
                .await
                .unwrap()
                .mobile_primary_feed,
            FeedKind::Home
        );
    }
}
