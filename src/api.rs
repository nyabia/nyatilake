pub(crate) mod bookmark_folders;
pub(crate) mod extension_admin;
pub(crate) mod federation_peers;
pub(crate) mod profile_extensions;
pub(crate) mod operations;
pub(crate) mod profile_fields;
pub(crate) mod signup_captcha;

use crate::models::*;
use dioxus::prelude::*;

#[get("/api/extensions/attachment-actions")]
pub async fn attachment_actions() -> Result<Vec<crate::extensions::AttachmentAction>, ServerFnError> {
    use crate::server::{auth, extensions};
    auth::ensure_local_actor(&auth::require_user().await?)?;
    extensions::attachment_actions().await
}

#[get("/api/extensions/deck-widgets")]
pub async fn deck_widgets() -> Result<Vec<crate::extensions::DeckWidget>, ServerFnError> {
    use crate::server::{auth, extensions};
    auth::ensure_local_actor(&auth::require_user().await?)?;
    extensions::deck_widgets().await
}

#[get("/api/site")]
pub async fn site_info() -> Result<SiteInfo, ServerFnError> {
    crate::server::site::info().await
}

#[get("/api/site/rules")]
pub async fn server_rules() -> Result<ServerRules, ServerFnError> {
    crate::server::site::server_rules().await
}

#[get("/api/site/policy?kind")]
pub async fn policy(kind: PolicyKind) -> Result<Option<String>, ServerFnError> {
    crate::server::site::policy(kind).await
}

#[get("/api/public-preview")]
pub async fn public_preview() -> Result<FeedPage, ServerFnError> {
    crate::server::posts::public_preview().await
}

#[get("/api/admin/queues")]
pub async fn queue_snapshot() -> Result<QueueSnapshot, ServerFnError> {
    crate::server::events::monitoring::snapshot().await
}

#[post("/api/admin/queues/retry")]
pub async fn retry_delivery(sequence: i64, generation: i64) -> Result<(), ServerFnError> {
    crate::server::events::monitoring::retry(sequence, generation).await
}

#[get("/api/admin/queues/failures?before")]
pub async fn queue_failures(before: Option<i64>) -> Result<QueueFailurePage, ServerFnError> {
    crate::server::events::monitoring::failures(before).await
}

#[get("/api/admin/queues/failures/{sequence}")]
pub async fn queue_failure(sequence: i64) -> Result<QueueFailure, ServerFnError> {
    crate::server::events::monitoring::failure(sequence).await
}

#[get("/api/admin/site")]
pub async fn site_settings() -> Result<SiteSettings, ServerFnError> {
    crate::server::site::settings().await
}

#[post("/api/admin/site")]
pub async fn update_site_settings(
    input: SiteSettings,
    group: Option<SiteSettingsGroup>,
) -> Result<SiteSettings, ServerFnError> {
    crate::server::site::update(input, group).await
}

#[post("/api/admin/site/icon/reset")]
pub async fn reset_site_icon() -> Result<SiteInfo, ServerFnError> {
    crate::server::site_icon::reset().await
}

#[get("/api/session")]
pub async fn current_account() -> Result<Option<Account>, ServerFnError> {
    crate::server::auth::current_account().await
}

#[post("/api/signup")]
pub(crate) async fn signup(
    username: String,
    password: String,
    captcha: Option<signup_captcha::CaptchaProof>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::signup(username, password, None, captcha).await
}

#[post("/api/signup/invitation")]
pub(crate) async fn signup_with_invitation(
    username: String,
    password: String,
    token: String,
    captcha: Option<signup_captcha::CaptchaProof>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::signup(username, password, Some(token), captcha).await
}

#[post("/api/signup/invitation/check")]
pub async fn check_signup_invitation(token: String) -> Result<bool, ServerFnError> {
    crate::server::membership::check(token).await
}

#[get("/api/admin/members?after")]
pub async fn admin_members(after: Option<String>) -> Result<AdminMemberPage, ServerFnError> {
    crate::server::membership::members(after).await
}

#[get("/api/admin/invitations?before")]
pub async fn admin_invitations(
    before: Option<String>,
) -> Result<SignupInvitationPage, ServerFnError> {
    crate::server::membership::invitations(before).await
}

#[post("/api/admin/invitations")]
pub async fn create_signup_invitation(
    max_uses: i32,
) -> Result<CreatedSignupInvitation, ServerFnError> {
    crate::server::membership::create(max_uses).await
}

#[post("/api/admin/invitations/revoke")]
pub async fn revoke_signup_invitation(id: String) -> Result<(), ServerFnError> {
    crate::server::membership::revoke(id).await
}

pub(crate) const LOGIN_OTP_REQUIRED: u16 = 428;

#[post("/api/login")]
pub async fn login(
    username: String,
    password: String,
    code: Option<String>,
) -> Result<Account, ServerFnError> {
    crate::server::auth::login(username, password, code).await
}

#[post("/api/logout")]
pub async fn logout() -> Result<(), ServerFnError> {
    crate::server::auth::logout().await
}

#[post("/api/settings/password")]
pub async fn change_password(
    current_password: String,
    new_password: String,
) -> Result<(), ServerFnError> {
    crate::server::auth::change_password(current_password, new_password).await
}

#[get("/api/settings/authenticator")]
pub async fn authenticator_enabled() -> Result<bool, ServerFnError> {
    crate::server::auth::authenticator_enabled().await
}

#[post("/api/settings/authenticator/begin")]
pub async fn begin_authenticator(current_password: String) -> Result<String, ServerFnError> {
    crate::server::auth::begin_authenticator(current_password).await
}

#[post("/api/settings/authenticator/enable")]
pub async fn enable_authenticator(code: String) -> Result<(), ServerFnError> {
    crate::server::auth::enable_authenticator(code).await
}

#[post("/api/settings/authenticator/disable")]
pub async fn disable_authenticator(current_password: String, code: String) -> Result<(), ServerFnError> {
    crate::server::auth::disable_authenticator(current_password, code).await
}

#[get("/api/feed?kind&before&ceiling")]
pub async fn feed(
    kind: FeedKind,
    before: Option<String>,
    ceiling: Option<String>,
) -> Result<FeedPage, ServerFnError> {
    crate::server::posts::feed(kind, before, ceiling).await
}

#[get("/api/bookmarks?before")]
pub async fn bookmarks(before: Option<String>) -> Result<FeedPage, ServerFnError> {
    crate::server::bookmarks::list(before).await
}

#[post("/api/bookmarks")]
pub async fn set_bookmark(note_id: String, bookmarked: bool) -> Result<bool, ServerFnError> {
    crate::server::bookmarks::set(note_id, bookmarked).await
}

#[post("/api/profile/pins")]
pub async fn set_profile_pin(note_id: String, pinned: bool) -> Result<bool, ServerFnError> {
    crate::server::profile_pins::set(note_id, pinned).await
}

#[post("/api/notes/lookup")]
pub async fn lookup_notes(ids: Vec<String>) -> Result<Vec<Note>, ServerFnError> {
    crate::server::posts::lookup_notes(ids).await
}

#[get("/api/notes/{id}")]
pub async fn note_thread(id: String) -> Result<NoteThread, ServerFnError> {
    crate::server::posts::thread(id).await
}

#[get("/api/notes/{id}/replies?before")]
pub async fn note_replies(id: String, before: Option<String>) -> Result<FeedPage, ServerFnError> {
    crate::server::posts::replies(id, before).await
}

#[post("/api/notes")]
pub async fn create_note(input: CreateNote, expected_account_id: Option<String>) -> Result<Note, ServerFnError> {
    crate::server::posts::create(input, expected_account_id.as_deref()).await
}

#[get("/api/settings/quote-composer")]
pub async fn quote_composer_settings() -> Result<QuoteComposerSettings, ServerFnError> {
    crate::server::posts::quote_composer_settings().await
}

#[post("/api/settings/quote-composer/dismiss-notice")]
pub async fn dismiss_quote_notice() -> Result<(), ServerFnError> {
    crate::server::posts::dismiss_quote_notice().await
}

#[get("/api/notes/{original_id}/redraft")]
pub async fn redraft_seed(original_id: String) -> Result<RedraftSeed, ServerFnError> {
    crate::server::posts::redraft::seed(original_id).await
}

#[post("/api/notes/redraft/delete-original")]
pub async fn delete_redraft_original(
    original_id: String,
    request_id: String,
    expected_account_id: Option<String>,
) -> Result<(), ServerFnError> {
    crate::server::posts::redraft::delete_original(original_id, request_id, expected_account_id.as_deref()).await
}

#[post("/api/notes/redraft")]
pub async fn publish_redraft(
    original_id: String,
    input: CreateNote,
    original_deleted: bool,
    expected_account_id: Option<String>,
) -> Result<Note, ServerFnError> {
    crate::server::posts::redraft::publish(original_id, input, original_deleted, expected_account_id.as_deref()).await
}

#[get("/api/notes/{id}/history?before")]
pub async fn note_revisions(id: String, before: Option<i32>) -> Result<NoteRevisions, ServerFnError> {
    crate::server::posts::revisions::history(id, before).await
}

#[post("/api/notes/{id}/edit")]
pub async fn edit_note(
    id: String, expected_revision: i32, body: String, cw: Option<String>, allow_quotes: Option<bool>,
) -> Result<(), ServerFnError> {
    crate::server::posts::revisions::edit(id, expected_revision, body, cw, allow_quotes).await
}

#[post("/api/settings/profile-media")]
pub async fn set_profile_image(
    slot: ProfileImage,
    media_id: Option<String>,
) -> Result<Account, ServerFnError> {
    crate::server::profile_images::set(slot, media_id).await
}

#[post("/api/polls/vote")]
pub async fn vote_poll(note_id: String, choice: i32) -> Result<Note, ServerFnError> {
    crate::server::posts::vote(note_id, choice).await
}

#[post("/api/renotes")]
pub async fn renote(
    note_id: String,
    visibility: Visibility,
    request_id: String,
    replace_id: Option<String>,
) -> Result<String, ServerFnError> {
    crate::server::posts::renote(note_id, visibility, request_id, replace_id).await
}

#[post("/api/notes/delete")]
pub async fn delete_note(id: String) -> Result<(), ServerFnError> {
    crate::server::posts::delete(id).await
}

#[get("/api/emojis?after&q")]
pub async fn local_emojis(
    after: Option<String>,
    q: Option<String>,
) -> Result<EmojiPage, ServerFnError> {
    crate::server::emojis::list(after, q).await
}

#[get("/api/emojis/groups")]
pub async fn local_emoji_groups() -> Result<Vec<EmojiPickerGroup>, ServerFnError> {
    crate::server::emojis::picker_groups().await
}

#[get("/api/emojis/group?category&after")]
pub async fn local_emoji_group(
    category: Option<String>,
    after: Option<String>,
) -> Result<EmojiPage, ServerFnError> {
    crate::server::emojis::picker_group(category, after).await
}

#[get("/api/emojis/matches?names")]
pub async fn emoji_matches(names: String) -> Result<Vec<String>, ServerFnError> {
    crate::server::emojis::find_matches(names).await
}

#[get("/api/admin/emojis?after&q&category&uncategorized")]
pub async fn admin_emojis(
    after: Option<String>,
    q: Option<String>,
    category: Option<String>,
    uncategorized: Option<bool>,
) -> Result<EmojiAdminPage, ServerFnError> {
    crate::server::emojis::admin_list(after, q, category, uncategorized.unwrap_or(false)).await
}

#[get("/api/admin/emojis/category-counts")]
pub async fn admin_emoji_category_counts() -> Result<Vec<EmojiCategoryCount>, ServerFnError> {
    crate::server::emojis::category_counts().await
}

#[get("/api/admin/emojis/category-members?q&category&uncategorized")]
pub async fn admin_emoji_category_members(
    q: Option<String>,
    category: Option<String>,
    uncategorized: Option<bool>,
) -> Result<Vec<String>, ServerFnError> {
    crate::server::emojis::category_members(q, category, uncategorized.unwrap_or(false)).await
}

#[post("/api/admin/emojis/batch-category")]
pub async fn update_emoji_categories(
    names: Vec<String>,
    category: Option<String>,
) -> Result<usize, ServerFnError> {
    crate::server::emojis::update_categories(names, category).await
}

#[get("/api/admin/emojis/known-remote?q&before")]
pub async fn known_remote_emojis(
    q: Option<String>,
    before: Option<String>,
) -> Result<RemoteEmojiPage, ServerFnError> {
    crate::server::emojis::known_remote::list(q, before).await
}

#[get("/api/admin/emojis/known-remote/detail?host&name")]
pub async fn known_remote_emoji(host: String, name: String) -> Result<EmojiImport, ServerFnError> {
    crate::server::emojis::known_remote::detail(host, name).await
}

#[post("/api/admin/emojis/known-remote/import")]
pub async fn import_known_emoji(
    host: String,
    name: String,
    input: EmojiImport,
) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::known_remote::import(host, name, input).await
}

#[post("/api/admin/emojis/remote-detail")]
pub async fn remote_emoji_detail(origin: String, name: String) -> Result<EmojiImport, ServerFnError> {
    crate::server::emojis::from_misskey(origin, name).await
}

#[post("/api/admin/emojis/import")]
pub async fn import_emoji(input: EmojiImport) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::import(input).await
}

#[get("/api/admin/emojis/{name}/metadata")]
pub async fn emoji_metadata(name: String) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::admin_metadata(name).await
}

#[post("/api/admin/emojis/{name}/metadata")]
pub async fn update_emoji_metadata(
    name: String,
    input: EmojiMetadataUpdate,
) -> Result<EmojiMetadata, ServerFnError> {
    crate::server::emojis::update_metadata(name, input).await
}

#[post("/api/reactions")]
pub async fn set_reaction(note_id: String, emoji: Option<String>) -> Result<Note, ServerFnError> {
    crate::server::posts::react(note_id, emoji).await
}

#[get("/api/notes/{note_id}/reaction-participants?emoji&before")]
pub async fn reaction_participants(
    note_id: String,
    emoji: String,
    before: Option<String>,
) -> Result<ReactionParticipantPage, ServerFnError> {
    crate::server::posts::reaction_participants::list(note_id, emoji, before).await
}

#[get("/api/users/{username}?before")]
pub async fn profile(
    username: String,
    before: Option<String>,
) -> Result<ProfileView, ServerFnError> {
    crate::server::posts::profile(username, before).await
}

// The hyphenated path cannot be a stored local username.
#[post("/api/users/open-mention")]
pub async fn open_mentioned_profile(username: String) -> Result<String, ServerFnError> {
    crate::server::posts::open_mentioned_profile(username).await
}

#[post("/api/follow")]
pub async fn set_follow(user_id: String, following: bool) -> Result<Account, ServerFnError> {
    crate::server::posts::follow(user_id, following).await
}

#[get("/api/follow-requests?before")]
pub async fn follow_requests(before: Option<String>) -> Result<FollowRequestPage, ServerFnError> {
    crate::server::relationships::requests(before).await
}

#[post("/api/follow-requests/respond")]
pub async fn respond_follow_request(
    request_id: String,
    approve: bool,
) -> Result<(), ServerFnError> {
    crate::server::relationships::respond(request_id, approve).await
}

#[post("/api/settings/follow-approval")]
pub async fn set_follow_locked(locked: bool) -> Result<bool, ServerFnError> {
    crate::server::relationships::set_locked(locked).await
}

#[get("/api/relationships/{user_id}")]
pub async fn relationship(user_id: String) -> Result<Relationship, ServerFnError> {
    let current = crate::server::auth::require_user().await?;
    crate::server::relationships::get_as(&current.id, &user_id).await
}

#[post("/api/relationships/resolve")]
pub async fn resolve_remote_actor(url: String) -> Result<Account, ServerFnError> {
    crate::server::federation::actor::resolve_remote_actor(url).await
}

#[post("/api/relationships")]
pub async fn set_relationship(
    user_id: String,
    blocked: Option<bool>,
    muted: Option<bool>,
) -> Result<Relationship, ServerFnError> {
    let current = crate::server::auth::mutation_user().await?;
    crate::server::relationships::set_as(user_id, blocked, muted, current).await
}

#[get("/api/notifications?before")]
pub async fn notifications(before: Option<String>) -> Result<NotificationPage, ServerFnError> {
    crate::server::posts::notifications(before).await
}

#[post("/api/notifications/read")]
pub async fn read_notifications() -> Result<(), ServerFnError> {
    crate::server::posts::read_notifications().await
}

#[get("/api/settings")]
pub async fn settings() -> Result<UserSettings, ServerFnError> {
    crate::server::settings::get().await
}

#[cfg(feature = "server")]
#[post("/api/settings")]
pub async fn update_settings(input: UpdateSettings) -> Result<UserSettings, ServerFnError> {
    crate::server::settings::update(input).await
}

#[post("/api/settings/profile")]
pub async fn update_profile_settings(
    display_name: String,
    bio: String,
    is_cat: Option<bool>,
) -> Result<Account, ServerFnError> {
    crate::server::settings::update_profile(display_name, bio, is_cat).await
}

#[post("/api/settings/display")]
pub async fn update_display_settings(
    display_mode: DisplayMode,
) -> Result<DisplayMode, ServerFnError> {
    crate::server::settings::update_display(display_mode).await
}

#[post("/api/settings/mobile-primary-feed")]
pub async fn update_mobile_primary_feed(
    feed: FeedKind,
    expected_account_id: Option<String>,
) -> Result<FeedKind, ServerFnError> {
    crate::server::settings::update_mobile_primary_feed(feed, expected_account_id.as_deref()).await
}

#[get("/api/settings/deck?expected_account")]
pub async fn deck_layout(expected_account: String) -> Result<SavedDeck, ServerFnError> {
    crate::server::settings::deck::get(&expected_account).await
}

#[post("/api/settings/deck")]
pub async fn save_deck_layout(expected_account: String, expected_revision: i64, layout: DeckLayout) -> Result<SavedDeck, ServerFnError> {
    crate::server::settings::deck::save(&expected_account, expected_revision, layout).await
}

#[post("/api/settings/appearance")]
pub async fn update_appearance_settings(
    appearance: Appearance,
) -> Result<Appearance, ServerFnError> {
    crate::server::settings::update_appearance(appearance).await
}

#[post("/api/settings/default-visibility")]
pub async fn update_default_visibility(
    default_visibility: Option<Visibility>,
) -> Result<UserSettings, ServerFnError> {
    crate::server::settings::update_default_visibility(default_visibility).await
}

#[post("/api/settings/media-quota")]
pub async fn set_media_quota(
    username: String,
    quota: AccountMediaQuota,
) -> Result<(), ServerFnError> {
    crate::server::settings::set_quota(username, quota).await
}

#[get("/api/mentions/suggestions?query")]
pub async fn suggest_mention_accounts(query: String) -> Result<Vec<Account>, ServerFnError> {
    crate::server::search::suggest_mentions(query).await
}

#[get("/api/search?q&kind&before")]
pub async fn search(
    q: String,
    kind: SearchKind,
    before: Option<String>,
) -> Result<SearchResults, ServerFnError> {
    crate::server::search::find(q, kind, before).await
}
