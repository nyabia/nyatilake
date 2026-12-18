use super::super::note_access::profile_media_visible;
use super::super::schema::{
    accounts, federation_actors, federation_local_keys, federation_site_profiles,
};
use super::super::{config, media, remote_cache};
use super::{db, identity, instance, network, policy, public_key};
use crate::models::{
    account::{ProfileImage, MAX_BIO_CHARS},
    note_html::{text, HtmlBody},
};
use crate::server::accounts::UserRow;
use anyhow::{anyhow, ensure};
use diesel::{
    dsl::{case_when, jsonb_typeof},
    prelude::*,
    sql_types::Bool,
    upsert::excluded,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, time::Duration};
use url::Url;
use uuid::Uuid;

mod lookup;

#[derive(Clone, Debug)]
pub struct FederatedActor {
    pub account_id: String,
    pub uri: Url,
    pub inbox: Url,
    pub followers: Option<Url>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: Url,
    #[serde(rename = "type")]
    pub kind: String,
    pub preferred_username: String,
    pub inbox: Url,
    pub public_key: PublicKey,
    #[serde(default)]
    pub followers: Option<Url>,
    #[serde(default)]
    pub endpoints: Option<Endpoints>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub summary: Option<serde_json::Value>,
    #[serde(default)]
    pub icon: Option<serde_json::Value>,
    #[serde(default)]
    pub image: Option<serde_json::Value>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicKey {
    pub id: String,
    pub owner: Url,
    pub public_key_pem: String,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoints {
    pub shared_inbox: Option<Url>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = federation_actors)]
struct RemoteRow {
    account_id: String,
    actor_uri: String,
    inbox_uri: String,
    followers_uri: Option<String>,
}
impl TryFrom<RemoteRow> for FederatedActor {
    type Error = anyhow::Error;
    fn try_from(r: RemoteRow) -> Result<Self, Self::Error> {
        Ok(Self {
            account_id: r.account_id,
            uri: r.actor_uri.parse()?,
            inbox: r.inbox_uri.parse()?,
            followers: r.followers_uri.map(|s| s.parse()).transpose()?,
        })
    }
}

pub(super) async fn find_remote_with(
    conn: &mut AsyncPgConnection,
    uri: &Url,
) -> anyhow::Result<Option<FederatedActor>> {
    let row = federation_actors::table
        .inner_join(accounts::table.on(accounts::id.eq(federation_actors::account_id)))
        .filter(federation_actors::actor_uri.eq(uri.as_str()))
        .filter(accounts::host.is_not_null())
        .select(RemoteRow::as_select())
        .first(conn)
        .await
        .optional()?;
    row.map(TryInto::try_into).transpose()
}

pub fn verify_person(person: &Person, expected: &Url) -> anyhow::Result<()> {
    ensure!(
        person.id == *expected,
        "actor id does not match fetched URL"
    );
    ensure!(
        matches!(
            person.kind.as_str(),
            "Person" | "Service" | "Application" | "Group" | "Organization"
        ),
        "unsupported actor type"
    );
    ensure!(
        person.public_key.owner == person.id,
        "actor key owner differs from actor"
    );
    let key_id = Url::parse(&person.public_key.id)?;
    ensure!(
        key_id.scheme() == person.id.scheme()
            && key_id.host_str() == person.id.host_str()
            && key_id.port_or_known_default() == person.id.port_or_known_default(),
        "key is not on actor origin"
    );

    ensure!(
        !person.preferred_username.is_empty()
            && person.preferred_username.chars().count() <= 64
            && !person.preferred_username.contains('@'),
        "invalid actor username"
    );
    ensure!(
        person.public_key.public_key_pem.len() <= 16384,
        "actor key too large"
    );
    Ok(())
}
pub(super) async fn lock_person(conn: &mut AsyncPgConnection, uri: &str) -> anyhow::Result<()> {
    db::advisory_name_lock(conn, uri, 48112057).await?;
    Ok(())
}
pub(crate) async fn store_person_in(
    conn: &mut AsyncPgConnection,
    raw: &serde_json::Value,
    expected: &Url,
) -> anyhow::Result<FederatedActor> {
    // The document was already capped and parsed at intake, so this borrows the
    // parsed value instead of cloning and re-serializing it for a size check.
    super::context::validate(raw)?;
    let person = Person::deserialize(raw)?;
    verify_person(&person, expected)?;

    let uri = person.id.to_string();
    let host = super::peer::Authority::from_url(&person.id)
        .ok_or_else(|| anyhow!("invalid actor authority"))?
        .into_string();
    ensure!(
        super::retirement::lock_open(conn, &host).await?,
        "actor authority is closed"
    );

    let inbox = person.inbox.to_string();
    let followers = person.followers.as_ref().map(Url::to_string);
    let shared = person
        .endpoints
        .as_ref()
        .and_then(|e| e.shared_inbox.as_ref())
        .map(Url::to_string);
    let username = person.preferred_username.clone();
    let (display, bio) = verified_profile(&person);
    let profile_fields = super::profile_fields::project(raw)
        .map(serde_json::to_value)
        .transpose()?;

    lock_person(conn, &uri).await?;
    let existing = federation_actors::table
        .inner_join(accounts::table.on(accounts::id.eq(federation_actors::account_id)))
        .filter(federation_actors::actor_uri.eq(&uri))
        .select((
            federation_actors::account_id,
            accounts::extension_properties,
        ))
        .for_update()
        .first::<(String, serde_json::Value)>(conn)
        .await
        .optional()?;
    let declared = super::properties::active(conn)
        .await
        .map_err(|_| super::inbox::Retryable)?;
    let id = if let Some((id, stored)) = existing {
        // Only a verified canonical remote actor can replace its profile.
        // Imported local identities keep their own name, bio and properties.
        let properties = super::properties::refresh(stored, raw, &declared);
        diesel::update(
            accounts::table
                .filter(accounts::id.eq(&id))
                .filter(accounts::host.is_not_null()),
        )
        .set((
            accounts::display_name.eq(display.as_str()),
            accounts::bio.eq(bio.as_str()),
            accounts::extension_properties.eq(properties),
            profile_fields.map(|fields| accounts::profile_fields.eq(fields)),
        ))
        .execute(conn)
        .await?;
        id
    } else {
        let id = Uuid::now_v7().to_string();
        let properties = super::properties::refresh(
            serde_json::Value::Object(serde_json::Map::new()),
            raw,
            &declared,
        );
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq(&id),
                accounts::username.eq(username.as_str()),
                accounts::host.eq(Some(host.as_str())),
                accounts::display_name.eq(display.as_str()),
                accounts::bio.eq(bio.as_str()),
                accounts::password_hash.eq("!"),
                accounts::extension_properties.eq(properties),
                profile_fields.map(|fields| accounts::profile_fields.eq(fields)),
            ))
            .execute(conn)
            .await?;
        id
    };
    let upsert = diesel::insert_into(federation_actors::table)
        .values((
            federation_actors::account_id.eq(&id),
            federation_actors::actor_uri.eq(&uri),
            federation_actors::inbox_uri.eq(&inbox),
            federation_actors::shared_inbox_uri.eq(shared.as_deref()),
            federation_actors::public_key_id.eq(Some(person.public_key.id.as_str())),
            federation_actors::public_key.eq(Some(person.public_key.public_key_pem.as_str())),
            federation_actors::followers_uri.eq(followers.as_deref()),
            federation_actors::raw_json.eq(raw),
        ))
        .on_conflict(federation_actors::account_id)
        .do_update()
        .set((
            federation_actors::inbox_uri.eq(excluded(federation_actors::inbox_uri)),
            federation_actors::shared_inbox_uri.eq(excluded(federation_actors::shared_inbox_uri)),
            federation_actors::public_key_id.eq(excluded(federation_actors::public_key_id)),
            federation_actors::public_key.eq(excluded(federation_actors::public_key)),
            federation_actors::followers_uri.eq(excluded(federation_actors::followers_uri)),
            federation_actors::raw_json.eq(excluded(federation_actors::raw_json)),
            federation_actors::fetched_at.eq(diesel::dsl::now),
        ));
    diesel::query_dsl::methods::FilterDsl::filter(
        upsert,
        federation_actors::actor_uri.eq(excluded(federation_actors::actor_uri)),
    )
    .execute(conn)
    .await?;
    super::featured::remember(conn, &id, raw, &person.id).await?;
    let upsert = diesel::insert_into(federation_site_profiles::table)
        .values(federation_site_profiles::host.eq(&host))
        .on_conflict(federation_site_profiles::host)
        .do_update()
        .set(federation_site_profiles::pending.eq(true));
    diesel::query_dsl::methods::FilterDsl::filter(
        upsert,
        federation_site_profiles::pending
            .eq(false)
            .and(federation_site_profiles::next_attempt.le(diesel::dsl::now)),
    )
    .execute(conn)
    .await?;
    find_remote_with(conn, &person.id)
        .await?
        .ok_or_else(|| anyhow!("actor was not saved"))
}

/// Mirrored display fields from a verified remote Person. The caps match the
/// local profile form so a refreshed actor cannot exceed what the UI accepts.
fn verified_profile(person: &Person) -> (String, String) {
    let display = person
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&person.preferred_username)
        .chars()
        .take(50)
        .collect();
    // A malformed (non-string) summary must not reject an otherwise valid
    // actor document; it simply stores no profile text.
    let bio = person
        .summary
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .map(|summary| text::summary(summary, MAX_BIO_CHARS))
        .unwrap_or_default();
    (display, bio)
}

const PROFILE_IMAGE_MIMES: [&str; 5] = [
    "image/apng",
    "image/gif",
    "image/jpeg",
    "image/png",
    "image/webp",
];

/// Avatar and banner taken from a stored remote Person.
/// An explicit media type must be a supported raster, and the URL must pass
/// the shared direct-HTTPS predicate, so neither SVG scripts nor HTML can
/// reach the profile UI through these fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RemoteProfileImages {
    pub avatar: Option<Url>,
    pub banner: Option<Url>,
}

fn image_on_fixture_origin(url: &Url, fixture_origins: &[String]) -> bool {
    fixture_origins.iter().any(|fixture| {
        Url::parse(fixture).ok().is_some_and(|origin| {
            origin.scheme() == url.scheme() && origin.origin() == url.origin()
        })
    })
}

fn validated_image(value: Option<&serde_json::Value>, fixture_origins: &[String]) -> Option<Url> {
    let value = value?;
    let candidates: &[serde_json::Value] = match value {
        serde_json::Value::Object(_) => std::slice::from_ref(value),
        serde_json::Value::Array(items) => items,
        _ => return None,
    };
    candidates
        .iter()
        .filter_map(|item| {
            item.as_object()
                .and_then(|object| validated_image_object(object, fixture_origins))
        })
        .next()
}

fn validated_image_object(
    object: &serde_json::Map<String, serde_json::Value>,
    fixture_origins: &[String],
) -> Option<Url> {
    let is_image = match object.get("type") {
        None => true,
        Some(serde_json::Value::String(kind)) => kind == "Image",
        Some(serde_json::Value::Array(kinds)) => {
            kinds.iter().any(|kind| kind.as_str() == Some("Image"))
        }
        Some(_) => false,
    };
    if !is_image {
        return None;
    }
    // Pinned Misskey actors omit mediaType; an omitted declaration defers to
    // the byte checks at proxy time instead of rejecting the slot outright.
    if let Some(media) = object.get("mediaType").and_then(|value| value.as_str()) {
        let mime = media
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !PROFILE_IMAGE_MIMES.contains(&mime.as_str()) {
            return None;
        }
    }
    let raw = object.get("url")?.as_str()?;
    if raw.len() > 2048 {
        return None;
    }
    // The shared attachment predicate owns the address rules; project its
    // canonical URL, never the raw source string.
    if let Some(safe) = super::attachments::direct_https_url(raw) {
        return Some(safe);
    }
    let url = Url::parse(raw).ok()?;
    image_on_fixture_origin(&url, fixture_origins).then_some(url)
}

fn profile_images_from(
    icon: Option<&serde_json::Value>,
    image: Option<&serde_json::Value>,
) -> RemoteProfileImages {
    // Looped-back fixtures affect the server fetch, never the browser URL.
    let fixtures = &config().federation_test_origins;
    RemoteProfileImages {
        avatar: validated_image(icon, fixtures),
        banner: validated_image(image, fixtures),
    }
}

impl RemoteProfileImages {
    /// Paths fit for client display: always the same-origin account route,
    /// so a peer URL never reaches the browser; the route answers only from
    /// this instance's managed sanitized mirror.
    fn display_urls(&self, account_id: &str) -> (Option<String>, Option<String>) {
        let avatar = self.avatar.as_ref().map(|url| {
            let version = avatar_cache_id(account_id, url);
            format!("/profile-media/{account_id}/avatar?v={version}")
        });
        let banner = self
            .banner
            .as_ref()
            .map(|_| format!("/profile-media/{account_id}/banner"));
        (avatar, banner)
    }
}

#[derive(Queryable)]
struct AssetRow {
    account_id: String,
    icon: Option<serde_json::Value>,
    image: Option<serde_json::Value>,
    summary: Option<String>,
}

// Skip the banner and summary on the batched avatar path.
async fn asset_rows(
    conn: &mut AsyncPgConnection,
    account_ids: &[&str],
    viewer: Option<&str>,
    with_details: bool,
) -> Vec<AssetRow> {
    let details = with_details.into_sql::<Bool>();
    let raw = federation_actors::raw_json;
    federation_actors::table
        .inner_join(accounts::table)
        .filter(federation_actors::account_id.eq_any(account_ids))
        .filter(accounts::host.is_not_null())
        .filter(profile_media_visible(viewer))
        .select((
            federation_actors::account_id,
            raw.retrieve_as_object("icon").nullable(),
            case_when(details, raw.retrieve_as_object("image")),
            case_when(
                details.and(jsonb_typeof(raw.retrieve_as_object("summary")).eq("string")),
                raw.retrieve_as_text("summary"),
            ),
        ))
        .load::<AssetRow>(conn)
        .await
        .unwrap_or_default()
}

async fn profile_image_source(
    conn: &mut AsyncPgConnection,
    account: &str,
    slot: ProfileImage,
) -> QueryResult<Option<(String, Url)>> {
    let field = match slot {
        ProfileImage::Avatar => "icon",
        ProfileImage::Banner => "image",
    };
    let row = federation_actors::table
        .inner_join(accounts::table)
        .filter(federation_actors::account_id.eq(account))
        .filter(accounts::host.is_not_null())
        .select((
            federation_actors::actor_uri,
            federation_actors::raw_json
                .retrieve_as_object(field)
                .nullable(),
        ))
        .first::<(String, Option<serde_json::Value>)>(conn)
        .await
        .optional()?;
    Ok(row.and_then(|(actor, value)| {
        validated_image(value.as_ref(), &config().federation_test_origins)
            .map(|source| (actor, source))
    }))
}

/// Project the stored Person only after the caller has checked profile visibility.
pub(crate) async fn apply_remote_assets(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    account: &mut crate::models::account::Account,
) -> Option<HtmlBody> {
    account.host.as_ref()?;
    let mut bio_html = None;
    if let Some(row) = asset_rows(conn, &[&account.id], viewer, true)
        .await
        .into_iter()
        .next()
    {
        let images = profile_images_from(row.icon.as_ref(), row.image.as_ref());
        let (avatar, banner) = images.display_urls(&account.id);
        account.avatar_url = avatar;
        account.banner_url = banner;
        if let Some(summary) = row.summary {
            if account.bio.is_empty() || account.bio.contains(text::LEGACY_STRIKE) {
                account.bio = text::summary(&summary, MAX_BIO_CHARS);
            }
            bio_html = HtmlBody::summary(summary.trim(), MAX_BIO_CHARS);
        }
    }
    super::super::extensions::avatar_decorations::project_remote(
        conn,
        viewer,
        std::iter::once(account),
    )
    .await;
    bio_html
}

/// Sets the display avatar on already-visible remote accounts in one batched
/// pass, projecting only the icon and reusing the profile page's validated
/// images, display route and visibility. No fetch happens here; the browser
/// always pulls `/profile-media` per avatar, served from this instance's
/// managed mirror. Authors whose actor row the shared visibility filter hides
/// keep their stored profile, and banners and bios of timeline accounts stay
/// untouched.
pub(crate) async fn apply_remote_avatars<'a>(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    accounts: impl IntoIterator<Item = &'a mut crate::models::account::Account>,
) {
    let mut targets: Vec<&mut crate::models::account::Account> = accounts
        .into_iter()
        .filter(|account| account.host.is_some())
        .collect();
    let mut ids: Vec<&str> = targets.iter().map(|account| account.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return;
    }
    let resolved: std::collections::HashMap<String, Option<String>> =
        asset_rows(conn, &ids, viewer, false)
            .await
            .into_iter()
            .map(|row| {
                let avatar = profile_images_from(row.icon.as_ref(), None)
                    .display_urls(&row.account_id)
                    .0;
                (row.account_id, avatar)
            })
            .collect();
    for account in &mut targets {
        if let Some(avatar) = resolved.get(&account.id) {
            account.avatar_url = avatar.clone();
        }
    }
    super::super::extensions::avatar_decorations::project_remote(conn, viewer, targets).await;
}

pub(in crate::server) async fn cached_avatar_urls(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    ids: &[&str],
) -> QueryResult<HashMap<String, String>> {
    if ids.is_empty() || !config().federation_enabled {
        return Ok(HashMap::new());
    }

    let candidates: Vec<_> = asset_rows(conn, ids, viewer, false)
        .await
        .into_iter()
        .filter_map(|row| {
            let avatar = profile_images_from(row.icon.as_ref(), None).avatar?;
            let key = avatar_cache_id(&row.account_id, &avatar);
            Some((row.account_id, key))
        })
        .collect();
    let keys: Vec<_> = candidates.iter().map(|(_, key)| key.as_str()).collect();
    let fresh = remote_cache::fresh_ids(conn, &keys).await?;
    Ok(candidates
        .into_iter()
        .filter(|(_, key)| fresh.contains(key))
        .map(|(id, version)| {
            let url = format!("/profile-media/{id}/avatar/cached?v={version}");
            (id, url)
        })
        .collect())
}

// Cache identities are versioned so previously cached full-sized avatars
// can't satisfy the new thumbnail route. A newline separates the internal
// version from the canonical URL and cannot collide with a banner URL.
fn avatar_cache_source(url: &Url) -> String {
    format!("{url}\nnyatilake-avatar-v1")
}

fn avatar_cache_id(account: &str, url: &Url) -> String {
    remote_cache::public_id(&format!("profile/{account}"), &avatar_cache_source(url))
}

async fn fetch_profile_image(
    url: &Url,
    actor_uri: &str,
    declared: &'static str,
    slot: ProfileImage,
) -> Result<media::note_attachment::ProcessedNoteAttachment, StatusCode> {
    let permit = media::remote_media_permit(Duration::from_secs(12)).await?;
    let mut headers = HeaderMap::new();
    // Same-origin signing only: images off the actor origin stay unsigned GETs.
    if Url::parse(actor_uri).is_ok_and(|actor| actor.origin() == url.origin()) {
        headers = instance::InstanceActor::get()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .sign_get(url)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        if let Some(signature) = headers.get_mut("signature") {
            signature.set_sensitive(true);
        }
    }
    let (bytes, http) = network::media::download(
        url.clone(),
        headers,
        super::attachment_format::accept(declared),
        network::media::ICON_BYTES,
    )
    .await?;
    media::process_with_permit(permit, move || {
        use media::note_attachment::{AttachmentRendition, ProcessedNoteAttachment};
        if slot == ProfileImage::Avatar {
            return super::attachment_format::sanitize_avatar(
                bytes,
                declared,
                &http,
                config().media_max_dimension,
                network::media::ICON_BYTES,
            );
        }
        let viewer = super::attachment_format::sanitize_image(
            bytes,
            declared,
            &http,
            config().media_max_dimension,
            network::media::ICON_BYTES,
        )?;
        Ok(ProcessedNoteAttachment {
            viewer: AttachmentRendition {
                bytes: viewer.bytes,
                mime: viewer.mime,
                dimensions: viewer.dimensions,
            },
            preview: None,
            blurhash: None,
        })
    })
    .await
}

pub(in crate::server) async fn profile_media(
    Path((account, slot)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let slot = match slot.as_str() {
        "avatar" => ProfileImage::Avatar,
        "banner" => ProfileImage::Banner,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    profile_media_response(account, slot, headers, false, false).await
}

pub(in crate::server) async fn avatar_preview(
    Path(account): Path<String>,
    headers: HeaderMap,
) -> Response {
    profile_media_response(account, ProfileImage::Avatar, headers, false, true).await
}

pub(in crate::server) async fn cached_avatar(
    Path(account): Path<String>,
    headers: HeaderMap,
) -> Response {
    profile_media_response(account, ProfileImage::Avatar, headers, true, true).await
}

async fn profile_media_response(
    account: String,
    slot: ProfileImage,
    headers: HeaderMap,
    cache_only: bool,
    preview: bool,
) -> Response {
    let denied = StatusCode::NOT_FOUND.into_response();
    if !config().federation_enabled
        || account.is_empty()
        || !account
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        || account.len() > 64
    {
        return denied;
    }
    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let (actor_uri, url) = match profile_image_source(&mut conn, &account, slot).await {
        Ok(Some(source)) => source,
        Ok(None) => return denied,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    if !policy::allowed(&mut conn, &url, false)
        .await
        .unwrap_or(false)
    {
        return denied;
    }
    drop(conn);
    let scope = format!("profile/{account}");
    let source = match slot {
        ProfileImage::Avatar => avatar_cache_source(&url),
        ProfileImage::Banner => url.to_string(),
    };
    if cache_only {
        return remote_cache::respond_public_cached_preview(&scope, &source, &headers).await;
    }

    // The permit is taken inside the fill future so a cache hit never
    // spends a fetch slot; the shared validator decides from the bytes.
    let fill = async {
        let upload = fetch_profile_image(&url, &actor_uri, "image/*", slot).await?;
        // Publishing a fill must not resurrect a replaced slot or a source
        // the instance can no longer contact.
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let mut conn = db::connection().await.map_err(|_| unavailable)?;
        let current = profile_image_source(&mut conn, &account, slot)
            .await
            .map_err(|_| unavailable)?;
        if !current.is_some_and(|(actor, source)| actor == actor_uri && source == url)
            || !policy::allowed(&mut conn, &url, false)
                .await
                .map_err(|_| unavailable)?
        {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok(upload)
    };
    let cached = match remote_cache::get_or_fill_attachment(&scope, &source, fill).await {
        Ok(cached) => cached,
        Err(status) => return status.into_response(),
    };
    if preview {
        cached.respond_preview(&headers).await.into_response()
    } else {
        cached.respond(&headers).await.into_response()
    }
}

pub(super) struct LocalSigningKey {
    pub id: String,
    pub private_pem: String,
}

pub(super) async fn local_signing_key(account_id: &str) -> anyhow::Result<LocalSigningKey> {
    public_key(account_id)
        .await
        .map_err(|e| anyhow!("actor key unavailable: {e}"))?;
    let mut conn = db::connection().await.map_err(|e| anyhow!(e.to_string()))?;
    let private_key = accounts::table
        .inner_join(
            federation_local_keys::table.on(federation_local_keys::account_id.eq(accounts::id)),
        )
        .filter(accounts::id.eq(account_id))
        .filter(accounts::host.is_null())
        .select(federation_local_keys::private_key)
        .first::<String>(&mut conn)
        .await?;
    let address = identity::actor(&mut conn, account_id).await?;
    Ok(LocalSigningKey {
        id: address.key,
        private_pem: private_key,
    })
}

/// Resolve a remote handle or canonical actor URL for a signed-in local account.
pub async fn resolve_remote_actor_as(
    url: String,
    user: UserRow,
) -> Result<crate::models::account::Account, dioxus::prelude::ServerFnError> {
    use super::super::schema::follows;

    let row = discover_remote_actor_as(&url, &user).await?;
    let mut conn = db::connection().await?;
    let following = diesel::select(diesel::dsl::exists(
        follows::table.find((&user.id, &row.id)),
    ))
    .get_result::<bool>(&mut conn)
    .await
    .map_err(db::internal)?;
    let mut account = row.account(following);
    let _ = apply_remote_assets(&mut conn, Some(&user.id), &mut account).await;
    Ok(account)
}

pub(in crate::server) async fn discover_remote_actor_as(
    url: &str,
    user: &UserRow,
) -> Result<super::super::accounts::AccountRow, dioxus::prelude::ServerFnError> {
    lookup::discover(url, user).await
}

pub(super) async fn expire_lookup_handles(conn: &mut AsyncPgConnection) -> QueryResult<usize> {
    lookup::expire_handles(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn person(extra: serde_json::Value) -> Person {
        let mut document = json!({
            "id": "https://remote.example/a",
            "type": "Person",
            "preferredUsername": "n",
            "inbox": "https://remote.example/inbox",
            "publicKey": {
                "id": "https://remote.example/a#k",
                "owner": "https://remote.example/a",
                "publicKeyPem": "pem"
            }
        });
        let fields = document.as_object_mut().expect("fixture object");
        for (key, value) in extra.as_object().expect("fixture overrides") {
            fields.insert(key.clone(), value.clone());
        }
        serde_json::from_value(document).expect("person fixture")
    }

    fn image(url: &str) -> serde_json::Value {
        json!({"type": "Image", "mediaType": "image/png", "url": url})
    }

    #[test]
    fn only_raster_https_images_are_profile_assets() {
        for mime in ["image/svg+xml", "text/html", "application/octet-stream"] {
            let value = json!({"type": "Image", "mediaType": mime, "url": "https://cdn.example/i"});
            assert!(validated_image(Some(&value), &[]).is_none(), "{mime}");
        }
        assert!(validated_image(Some(&image("http://cdn.example/i")), &[]).is_none());
        // An omitted media type declaration is allowed; the proxy path still
        // verifies the served bytes.
        assert!(validated_image(
            Some(&json!({"type": "Image", "url": "https://cdn.example/i"})),
            &[]
        )
        .is_some());
        // Objects without a supported raster declaration still project when
        // a type marker is present; only an explicit wrong type rejects.
        assert!(validated_image(
            Some(
                &json!({"type": "Link", "mediaType": "image/png", "url": "https://cdn.example/i"})
            ),
            &[]
        )
        .is_none());
        assert_eq!(
            validated_image(
                Some(&json!({"type": "Image", "mediaType": "image/webp; charset=binary", "url": "https://cdn.example/i"})),
                &[]
            )
            .expect("webp with parameters")
            .as_str(),
            "https://cdn.example/i"
        );
        // Misskey-style icon without even a type marker still projects.
        assert!(validated_image(
            Some(&json!({"url": "https://cdn.example/i", "sensitive": false, "name": null})),
            &[]
        )
        .is_some());
        let declared = json!([
            {"type": "PropertyValue", "name": "avatar", "value": "https://cdn.example/i.png"},
            {"type": "Image", "mediaType": "image/jpeg", "url": "https://cdn.example/i"}
        ]);
        assert!(validated_image(Some(&declared), &[]).is_some());
        assert!(validated_image(
            Some(&image(&format!("https://cdn.example/{}", "i".repeat(2049)))),
            &[]
        )
        .is_none());
    }

    #[test]
    fn fixture_origins_may_serve_plain_http_images() {
        let fixtures = vec!["http://localhost:8099".to_owned()];
        assert!(validated_image(Some(&image("http://localhost:8099/i.png")), &fixtures).is_some());
        assert!(validated_image(Some(&image("http://localhost:7070/i.png")), &fixtures).is_none());
    }

    #[test]
    fn profile_images_always_project_the_same_origin_route() {
        // Both proxy modes hand the browser only the local route; the peer
        // URL stays server-side and the fixture allowance is mode-free.
        let images = RemoteProfileImages {
            avatar: Some(Url::parse("https://cdn.example/a.png").unwrap()),
            banner: Some(Url::parse("https://cdn.example/b.jpg").unwrap()),
        };
        assert_eq!(
            images.display_urls("acct-1"),
            (
                Some(format!(
                    "/profile-media/acct-1/avatar?v={}",
                    avatar_cache_id("acct-1", images.avatar.as_ref().unwrap())
                )),
                Some("/profile-media/acct-1/banner".to_owned()),
            )
        );
        let avatar = images.display_urls("acct-1").0.unwrap();
        assert!(!avatar.contains("cdn.example"));
        assert_eq!(
            crate::models::account::avatar_preview_url(&avatar),
            avatar.replace("/avatar?", "/avatar/preview?"),
        );
        let replaced = RemoteProfileImages {
            avatar: Some(Url::parse("https://cdn.example/replaced.png").unwrap()),
            banner: None,
        };
        assert_ne!(Some(avatar), replaced.display_urls("acct-1").0);
        assert_eq!(
            RemoteProfileImages {
                avatar: None,
                banner: Some(Url::parse("https://cdn.example/b.jpg").unwrap()),
            }
            .display_urls("acct-1"),
            (None, Some("/profile-media/acct-1/banner".to_owned()))
        );
        assert_eq!(
            RemoteProfileImages::default().display_urls("a"),
            (None, None)
        );
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL and S3 test bucket via S3_*; run alone"]
    async fn cached_avatar_read_does_not_expose_hidden_account_in_projections() {
        use super::super::super::{config::Config, media, CONFIG};
        use clap::Parser;
        use dioxus::server::axum::body::to_bytes;

        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let config =
            Config::parse_from(["test", "--database-url", &database, "--federation-enabled"]);
        let public_base = config.s3_public_base_url.0.clone();
        assert!(CONFIG.set(config).is_ok());
        db::migrate(database.clone(), None).await.unwrap();
        db::init_pool(&database, 2).await.unwrap();
        media::initialize().await.unwrap();

        let account = Uuid::now_v7().simple().to_string();
        let source = "https://peer.example/avatar.png";
        let mut conn = db::connection().await.unwrap();
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq(&account),
                accounts::username.eq(&account),
                accounts::display_name.eq(&account),
                accounts::password_hash.eq("!"),
                accounts::host.eq("peer.example"),
                accounts::is_suspended.eq(true),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_actors::table)
            .values((
                federation_actors::account_id.eq(&account),
                federation_actors::actor_uri.eq(format!("https://peer.example/{account}")),
                federation_actors::inbox_uri.eq("https://peer.example/inbox"),
                federation_actors::raw_json.eq(json!({"icon": image(source)})),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        drop(conn);

        assert_eq!(
            cached_avatar(Path(account.clone()), HeaderMap::new())
                .await
                .status(),
            StatusCode::NOT_FOUND
        );

        let upload = media::process_upload(
            include_bytes!("../../../assets/pwa/icon-192.png").to_vec(),
            256,
            1 << 20,
        )
        .unwrap();
        let expected = upload.bytes.clone();
        remote_cache::get_or_fill(
            &format!("profile/{account}"),
            &avatar_cache_source(&Url::parse(source).unwrap()),
            async { Ok(upload) },
        )
        .await
        .unwrap();

        let response = cached_avatar(Path(account.clone()), HeaderMap::new()).await;
        if let Some(base) = public_base {
            assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
            let location = response.headers()["location"].to_str().unwrap();
            assert!(location.starts_with(base.as_str()));
            assert!(!location.contains('?'));
        } else {
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                to_bytes(response.into_body(), 1 << 20)
                    .await
                    .unwrap()
                    .as_ref(),
                expected.as_slice()
            );
        }

        let mut conn = db::connection().await.unwrap();
        assert!(cached_avatar_urls(&mut conn, None, &[&account])
            .await
            .unwrap()
            .is_empty());
        diesel::delete(accounts::table.find(&account))
            .execute(&mut conn)
            .await
            .unwrap();
    }

    #[test]
    fn refreshed_profile_fields_stay_within_local_limits() {
        let blank = person(json!({"name": "  ", "summary": "x".repeat(600)}));
        let (display, bio) = verified_profile(&blank);
        assert_eq!(display, "n");
        assert_eq!(bio.chars().count(), 500);

        let named = person(json!({"name": "Ｎａｍｅ".repeat(20), "summary": "<p>plain 요약</p>"}));
        let (display, bio) = verified_profile(&named);
        assert_eq!(display.chars().count(), 50);
        assert_eq!(bio, "plain 요약");

        // Regression: ActivityPub markup and entities must not survive as
        // literal text and decorators must not leak; a plain summary stays
        // verbatim.
        let markup = person(json!({
            "summary": "<p>text &amp; tags <b>gone</b></p><script>alert(1)</script>",
        }));
        assert_eq!(verified_profile(&markup).1, "text & tags gone");
        let bare = person(json!({"summary": "Tom and Jerry"}));
        assert_eq!(verified_profile(&bare).1, "Tom and Jerry");

        // A non-string summary still deserializes the actor and stores no
        // profile text instead of rejecting the document.
        let malformed = person(json!({"summary": {"status": "not text"}}));
        assert_eq!(verified_profile(&malformed).1, "");
        let numeric = person(json!({"summary": 42}));
        assert_eq!(verified_profile(&numeric).1, "");

        let silent = person(json!({}));
        let (display, bio) = verified_profile(&silent);
        assert_eq!(display, "n");
        assert_eq!(bio, "");
    }
}
