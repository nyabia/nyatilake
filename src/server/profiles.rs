mod mentions;

pub(super) use mentions::MentionBatch;

use super::{
    accounts::{AccountRow, UserRow},
    auth, db,
    note_access::{guest_profile_visible, visible_to},
    posts::share,
    schema::{account_follow_policies, accounts, follows, notes},
    sql::{federation_has_rule, lower},
};
use crate::models::{
    account::{ProfileStats, ProfileView},
    mentions::MentionTargets,
};
use diesel::{
    dsl::{case_when, exists, not},
    prelude::*,
    sql_types::Bool,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub async fn open_mentioned_profile(
    current: UserRow,
    username: String,
) -> Result<String, ServerFnError> {
    let handle = username.trim();
    let handle = handle.strip_prefix('@').unwrap_or(handle);
    if !nyatilake_mfm::is_valid_acct(handle) {
        return Err(auth::error(400, "올바른 계정 주소를 입력해 주세요."));
    }

    let origin = url::Url::parse(&super::config().public_url).map_err(db::internal)?;
    let local_domain = &origin[url::Position::BeforeHost..url::Position::AfterPort];
    let lookup = {
        let mut conn = db::connection().await?;
        read_profile_user(&mut conn, handle, local_domain, false)
            .await
            .map_err(db::internal)?
    };
    let (username, host) = match lookup {
        Ok(user) => (user.username, user.host),
        Err(ProfileMiss::Unknown) if profile_handle_parts(handle, local_domain).1.is_some() => {
            let AccountRow { username, host, .. } =
                super::federation::actor::discover_remote_actor_as(handle, &current).await?;
            // A remote row cannot be routed through our own local handle namespace.
            if host
                .as_deref()
                .is_some_and(|host| host.eq_ignore_ascii_case(local_domain))
            {
                return Err(profile_not_found());
            }
            (username, host)
        }
        Err(_) => return Err(profile_not_found()),
    };
    Ok(match host {
        Some(host) => format!("{username}@{host}"),
        None => username,
    })
}

fn profile_not_found() -> ServerFnError {
    auth::error(404, "사용자를 찾을 수 없습니다.")
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ProfileMiss {
    Unknown,
    Unavailable,
}

fn profile_handle_parts<'a>(handle: &'a str, local_domain: &str) -> (&'a str, Option<&'a str>) {
    let handle = handle.trim_start_matches('@');
    handle
        .split_once('@')
        .map_or((handle, None), |(username, host)| {
            (
                username,
                (!host.eq_ignore_ascii_case(local_domain)).then_some(host),
            )
        })
}

pub(super) async fn read_profile_user(
    conn: &mut AsyncPgConnection,
    handle: &str,
    local_domain: &str,
    guest: bool,
) -> QueryResult<Result<AccountRow, ProfileMiss>> {
    let (username, host) = profile_handle_parts(handle, local_domain);
    let allowed = diesel::dsl::not(federation_has_rule(accounts::host, "blocked"))
        .and(guest_profile_visible().or::<_, Bool>(!guest));

    let row = match host {
        None => accounts::table
            .filter(accounts::host.is_null())
            .filter(accounts::username.eq(username.to_ascii_lowercase()))
            .select((AccountRow::as_select(), allowed))
            .first(conn)
            .await
            .optional()?,
        Some(host) => {
            let mut candidates = accounts::table
                .filter(accounts::host.eq(host.to_ascii_lowercase()))
                .filter(lower(accounts::username).eq(lower(username)))
                .order(accounts::username.eq(username).desc())
                .limit(2)
                .select((AccountRow::as_select(), allowed))
                .load::<(AccountRow, bool)>(conn)
                .await?
                .into_iter();
            let row = candidates.next();
            if row
                .as_ref()
                .is_some_and(|(user, _)| user.username != username)
                && candidates.next().is_some()
            {
                return Ok(Err(ProfileMiss::Unavailable));
            }
            row
        }
    };
    // Choose identity before applying policy: a hidden exact match must not
    // fall through to a different account with the same folded username.
    Ok(match row {
        Some((user, true)) if !user.is_suspended => Ok(user),
        Some(_) => Err(ProfileMiss::Unavailable),
        None => Err(ProfileMiss::Unknown),
    })
}

async fn read_stats(
    conn: &mut AsyncPgConnection,
    owner: &str,
    viewer: Option<&str>,
) -> QueryResult<ProfileStats> {
    let posts = notes::table
        .filter(notes::author_id.eq(owner))
        .filter(visible_to(viewer))
        .count()
        .single_value()
        .assume_not_null();
    let following = follows::table
        .filter(follows::follower_id.eq(owner))
        .count()
        .single_value()
        .assume_not_null();
    let followers = follows::table
        .filter(follows::followee_id.eq(owner))
        .count()
        .single_value()
        .assume_not_null();
    let can_see_followers = not(exists(
        account_follow_policies::table
            .find(owner)
            .filter(not(account_follow_policies::public_followers)),
    ))
    .or::<_, Bool>(viewer == Some(owner));

    let (posts, following, followers) =
        diesel::select((posts, following, case_when(can_see_followers, followers)))
            .get_result(conn)
            .await?;
    Ok(ProfileStats {
        posts,
        following,
        followers,
    })
}

pub async fn profile_as(
    username: String,
    before: Option<String>,
    viewer: Option<&str>,
) -> Result<ProfileView, ServerFnError> {
    let mut conn = db::connection().await?;
    let origin = url::Url::parse(&super::config().public_url).map_err(db::internal)?;
    let local_domain = &origin[url::Position::BeforeHost..url::Position::AfterPort];
    let user = read_profile_user(&mut conn, &username, local_domain, viewer.is_none())
        .await
        .map_err(db::internal)?
        .map_err(|_| profile_not_found())?;

    let relationship = match viewer {
        Some(viewer) => {
            Some(super::relationships::relationship(&mut conn, viewer, &user.id).await?)
        }
        None => None,
    };
    let mut profile_user = user.account(relationship.as_ref().is_some_and(|r| r.following));
    // Remote actors render avatar/banner straight from their stored Person;
    // one lookup here, never per feed author.
    let bio_html =
        super::federation::actor::apply_remote_assets(&mut conn, viewer, &mut profile_user).await;
    super::emojis::name::apply(&mut conn, std::iter::once(&mut profile_user))
        .await
        .map_err(db::internal)?;
    let stats = if before.is_none() {
        Some(
            read_stats(&mut conn, &user.id, viewer)
                .await
                .map_err(db::internal)?,
        )
    } else {
        None
    };
    let (pinned_notes, notes) =
        super::profile_pins::profile_feed(&mut conn, &user.id, viewer, before).await?;

    let targets = if profile_user.host.is_none() {
        MentionTargets::mfm(&profile_user.bio, None, local_domain, None)
    } else {
        MentionTargets::default()
    };
    let mention_media = MentionBatch::load(&mut conn, viewer, [&targets])
        .await
        .map_err(db::internal)?
        .for_targets(targets);

    let profile_fields =
        super::profile_fields::for_profile(&mut conn, &user.id, user.host.is_none()).await?;
    Ok(ProfileView {
        share: share::profile(&profile_user, viewer),
        user: profile_user,
        bio_html,
        relationship,
        stats,
        notes,
        pinned_notes,
        mention_media,
        profile_fields,
    })
}

#[cfg(test)]
mod tests;
