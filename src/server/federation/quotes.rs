use super::{
    db, identity, origin,
    reference::{Missing, ReferenceKind, Resolution},
};
use crate::server::{
    note_row::NoteRow,
    schema::{accounts, notes},
    sql::federation_has_rule,
};
use diesel::{
    dsl::not,
    prelude::*,
    sql_types::{Array, Bool, Jsonb, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use url::Url;

mod repair;
pub(in crate::server) use repair::repair;

#[derive(QueryableByName)]
pub(crate) struct Target {
    #[diesel(sql_type = Text)]
    pub(crate) author: String,
    #[diesel(sql_type = Bool)]
    local: bool,
    #[diesel(sql_type = Bool)]
    allow_quotes: bool,
    #[diesel(sql_type = Text)]
    pub(crate) link: String,
    #[diesel(sql_type = Nullable<Text>)]
    actor_uri: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    followers_uri: Option<String>,
    #[diesel(sql_type = Bool)]
    follows_author: bool,
    #[diesel(sql_type = Nullable<Jsonb>)]
    policy: Option<Value>,
}

impl Target {
    pub(super) fn permits(&self, author: &str, quoter: &str) -> bool {
        if self.author == author {
            return true;
        }
        if self.local {
            return self.allow_quotes;
        }
        automatically_approves(
            self.policy.as_ref(),
            quoter,
            self.followers_uri
                .as_deref()
                .filter(|_| self.follows_author),
        )
    }

    pub(super) fn uses_quote_requests(&self) -> bool {
        !self.local
            && self.policy.as_ref().is_some_and(|policy| {
                policy.as_object().is_none_or(|policy| {
                    !matches!(
                        field(policy, "canQuote", "https://gotosocial.org/ns#canQuote"),
                        Ok(None)
                    )
                })
            })
    }

    fn permits_without_proof(&self, author: &str, quoter: &str, note: &Value) -> bool {
        (self.local
            || self.author == author
            || (!has_field(note, QUOTE_AUTHORIZATION)
                && (!has_field(note, QUOTE) || !self.uses_quote_requests())))
            && self.permits(author, quoter)
    }

    pub(crate) async fn permits_local_author(
        &self,
        conn: &mut AsyncPgConnection,
        author: &str,
    ) -> QueryResult<bool> {
        if self.local || self.policy.is_none() {
            return Ok(self.permits(author, ""));
        }
        let quoter = identity::actor(conn, author).await?.uri;
        Ok(self.permits(author, &quoter))
    }
}

pub(crate) async fn target(
    conn: &mut AsyncPgConnection,
    id: &str,
    author: &str,
) -> QueryResult<Option<Target>> {
    lookup_target(conn, id, author, TargetAccess::LockForDecision).await
}

enum TargetAccess {
    LockForDecision,
    Display,
}

async fn lookup_target(
    conn: &mut AsyncPgConnection,
    id: &str,
    author: &str,
    access: TargetAccess,
) -> QueryResult<Option<Target>> {
    #[expect(clippy::disallowed_methods, reason = "Diesel emits FOR SHARE without OF; only the note may be locked, not its author or nullable object join")]
    let target = diesel::sql_query("SELECT n.author_id AS author, a.host IS NULL AS local, n.allow_quotes,
        COALESCE(o.object_uri, $3 || '/notes/' || COALESCE(n.misskey_id,$4)) AS link,
        ap.actor_uri, ap.followers_uri,
        EXISTS (SELECT FROM federation_follows f WHERE f.follower_id=$2 AND f.followee_id=a.id AND f.state='accepted')
        AND EXISTS (SELECT FROM follows f WHERE f.follower_id=$2 AND f.followee_id=a.id) AS follows_author,
        CASE WHEN o.raw_json ? 'interactionPolicy'
              AND o.raw_json ? 'https://gotosocial.org/ns#interactionPolicy' THEN 'null'::jsonb
             ELSE COALESCE(o.raw_json->'interactionPolicy', o.raw_json->'https://gotosocial.org/ns#interactionPolicy')
        END AS policy
        FROM notes n JOIN accounts a ON a.id=n.author_id
        LEFT JOIN federation_objects o ON o.note_id=n.id AND o.actor_id=n.author_id
        LEFT JOIN federation_actors ap ON ap.account_id=n.author_id
        WHERE n.id=$1 AND (a.host IS NULL OR (o.object_uri IS NOT NULL AND ap.actor_uri IS NOT NULL))
        AND n.deleted_at IS NULL AND n.visibility IN ('public','home') AND NOT n.pure_renote AND NOT a.is_suspended
        AND NOT federation_has_rule(a.host,'blocked') AND NOT EXISTS (SELECT FROM blocks b WHERE
            (b.blocker_id=$2 AND b.blocked_id=a.id) OR (b.blocker_id=a.id AND b.blocked_id=$2))")
        .sql(match access {
            TargetAccess::LockForDecision => " FOR SHARE OF n",
            TargetAccess::Display => "",
        })
        .bind::<Text,_>(id).bind::<Text,_>(author).bind::<Text,_>(origin()).bind::<Text,_>(crate::models::note_id::note_path_id(id))
        .get_result(conn).await.optional()?;
    Ok(target)
}

pub(crate) fn append_link(text: &mut String, uri: &str) {
    if !text.split_whitespace().any(|word| word == uri) {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(uri);
    }
}

fn append_remote_link(text: &mut String, uri: &str) -> anyhow::Result<()> {
    let before = text.len();
    append_link(text, uri);
    if text.len() > before {
        super::note_content::check_remote_body_length(text)?;
    }
    Ok(())
}

const QUOTE: [&str; 2] = ["quote", "https://w3id.org/fep/044f#quote"];
const QUOTE_AUTHORIZATION: [&str; 2] = [
    "quoteAuthorization",
    "https://w3id.org/fep/044f#quoteAuthorization",
];
const LEGACY_QUOTE: [&[&str]; 3] = [
    &[
        "_misskey_quote",
        "https://misskey-hub.net/ns#_misskey_quote",
        "https://misskey-hub.net/ns/#_misskey_quote",
    ],
    &["quoteUrl", "https://www.w3.org/ns/activitystreams#quoteUrl"],
    &["quoteUri", "http://fedibird.com/ns#quoteUri"],
];
const QUOTE_REL: [&str; 2] = [
    "https://misskey-hub.net/ns#_misskey_quote",
    "https://misskey-hub.net/ns/#_misskey_quote",
];

pub(super) fn reference_fields() -> impl Iterator<Item = &'static str> {
    QUOTE
        .into_iter()
        .chain(QUOTE_AUTHORIZATION)
        .chain(LEGACY_QUOTE.into_iter().flatten().copied())
}

fn has_field(note: &Value, names: [&str; 2]) -> bool {
    names.into_iter().any(|key| note.get(key).is_some())
}

fn one(value: &Value) -> Option<&Value> {
    match value {
        Value::Array(values) => match values.as_slice() {
            [value] => Some(value),
            _ => None,
        },
        value => Some(value),
    }
}

pub(super) fn reference<'a>(note: &'a Value, fixture_origins: &[String]) -> Option<&'a str> {
    let uri = if has_field(note, QUOTE) {
        // A Tombstone, ambiguous term, or malformed canonical quote never falls
        // back to a legacy alias. The embedded body is not target authority.
        let value = one(field(note.as_object()?, QUOTE[0], QUOTE[1]).ok()??)?;
        if matches!(
            value["type"].as_str(),
            Some("Tombstone" | "https://www.w3.org/ns/activitystreams#Tombstone")
        ) {
            return None;
        }
        value.as_str().or_else(|| value["id"].as_str())?
    } else if let Some(value) = LEGACY_QUOTE
        .iter()
        .flat_map(|keys| keys.iter())
        .find_map(|&key| note.get(key))
    {
        one(value)?.as_str()?
    } else {
        let tags = note.get("tag")?;
        let tags = tags
            .as_array()
            .map_or_else(|| std::slice::from_ref(tags), Vec::as_slice);
        let mut matching = tags.iter().filter(|tag| {
            matches!(
                tag["type"].as_str(),
                Some("Link" | "https://www.w3.org/ns/activitystreams#Link")
            ) && tag.get("rel").is_some_and(|rel| {
                rel.as_str().is_some_and(|rel| QUOTE_REL.contains(&rel))
                    || rel.as_array().is_some_and(|rel| {
                        rel.iter()
                            .any(|rel| rel.as_str().is_some_and(|rel| QUOTE_REL.contains(&rel)))
                    })
            })
        });
        let uri = matching.next()?["href"].as_str()?;
        if matching.any(|tag| tag["href"].as_str() != Some(uri)) {
            return None;
        }
        uri
    };
    if uri.len() > 2048 || note["id"].as_str() == Some(uri) || !nyatilake_mfm::is_safe_url(uri) {
        return None;
    }
    uri.parse::<Url>()
        .ok()
        .filter(|url| valid_https(url, fixture_origins))
        .map(|_| uri)
}

fn valid_https(url: &Url, fixture_origins: &[String]) -> bool {
    url.as_str().len() <= 2048
        && (url.scheme() == "https"
            || url.scheme() == "http" && {
                let authority = url.origin().ascii_serialization();
                fixture_origins.contains(&authority)
                    || crate::server::CONFIG
                        .get()
                        .is_some_and(|config| authority == config.public_url.trim_end_matches('/'))
            })
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && nyatilake_mfm::is_safe_url(url.as_str())
}

pub(super) async fn incoming(
    conn: &mut AsyncPgConnection,
    note: &Value,
    author: &str,
    quoter: &Url,
    resolution: Option<Resolution<'_>>,
    text: &mut String,
) -> anyhow::Result<Option<String>> {
    let fixtures = &crate::server::config().federation_test_origins;
    let Some(uri) = reference(note, fixtures) else {
        return Ok(None);
    };

    if let Some(id) = identity::resolve_note(conn, uri).await? {
        let Some(target) = target(conn, &id, author).await? else {
            return Ok(None);
        };
        if target.permits_without_proof(author, quoter.as_str(), note) {
            return Ok(Some(id));
        }
        if let Some(resolution) = resolution {
            if let Some(proof) = Proof::requested(note, &target, fixtures) {
                if resolution
                    .authorization
                    .is_some_and(|document| proof.matches(document))
                {
                    return Ok(Some(id));
                }
                if resolution.discover(ReferenceKind::QuoteAuthorization) {
                    if let Some(missing) =
                        Missing::remote(proof.id.as_str(), ReferenceKind::QuoteAuthorization)
                    {
                        return Err(missing.into());
                    }
                }
            }
        }
        append_remote_link(text, &target.link)?;
    } else if let Some(missing) = Missing::remote(uri, ReferenceKind::QuoteTarget) {
        if resolution.is_some_and(|resolution| resolution.discover(ReferenceKind::QuoteTarget)) {
            return Err(missing.into());
        }
        append_remote_link(text, uri)?;
    }
    Ok(None)
}

/// Repair only displayed, originally delivered notes from retained author-bound
/// metadata and a cached target. DTO hydration still decides viewer visibility.
/// Never replay notifications, promote a reference, or fetch old material.
pub(crate) async fn recover_cards(
    conn: &mut AsyncPgConnection,
    rows: &mut [NoteRow],
) -> QueryResult<()> {
    let ids: Vec<_> = rows
        .iter()
        .filter(|row| {
            row.deleted_at.is_none()
                && !row.pure_renote
                && row.renote_of.is_none()
                && matches!(row.visibility.as_str(), "public" | "home")
        })
        .map(|row| row.id.as_str())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let fixtures = &crate::server::config().federation_test_origins;
    for snapshot in snapshots(conn, &ids).await? {
        let Some(row) = rows.iter_mut().find(|row| row.id == snapshot.note_id) else {
            continue;
        };
        let Some(uri) = reference(&snapshot.object, fixtures) else {
            continue;
        };
        let Some(id) = identity::resolve_note(conn, uri).await? else {
            continue;
        };
        if snapshot.permitted(conn, &row.author_id, &id).await? {
            if let Some(source) = &snapshot.mfm_source {
                remove_added_link(&mut row.text, source, uri);
            }
            row.renote_of = Some(id);
        }
    }
    Ok(())
}

fn remove_added_link(text: &mut String, source: &str, uri: &str) {
    let separator = if source.is_empty() { "" } else { "\n\n" };
    if text
        .strip_prefix(source)
        .and_then(|tail| tail.strip_prefix(separator))
        == Some(uri)
    {
        text.truncate(source.len());
    }
}

#[derive(QueryableByName)]
struct Snapshot {
    #[diesel(sql_type = Text)]
    note_id: String,
    #[diesel(sql_type = Text)]
    quoter: String,
    #[diesel(sql_type = Jsonb)]
    object: Value,
    #[diesel(sql_type = Nullable<Text>)]
    mfm_source: Option<String>,
}

impl Snapshot {
    async fn permitted(
        &self,
        conn: &mut AsyncPgConnection,
        author: &str,
        id: &str,
    ) -> QueryResult<bool> {
        Ok(id != self.note_id
            && lookup_target(conn, id, author, TargetAccess::Display)
                .await?
                .is_some_and(|target| {
                    target.permits_without_proof(author, &self.quoter, &self.object)
                }))
    }
}

async fn snapshots(conn: &mut AsyncPgConnection, ids: &[&str]) -> QueryResult<Vec<Snapshot>> {
    let keys: Vec<_> = reference_fields().collect();
    // A historical reference promotion retained fetched JSON instead of the
    // signed Create. A version-1 delivered row cannot be one of those.
    // A recorded content revision also establishes a later signed Update.
    #[expect(clippy::disallowed_methods, reason = "project only bounded-page quote terms from canonical author-owned snapshots")]
    diesel::sql_query(
        "SELECT n.id AS note_id, ap.actor_uri AS quoter,
             CASE WHEN n.is_mfm AND o.raw_json#>>'{source,mediaType}' = $3
                  THEN o.raw_json#>>'{source,content}' END AS mfm_source,
             jsonb_build_object('id',o.object_uri) || metadata.object AS object
         FROM notes n JOIN federation_objects o ON o.note_id=n.id AND o.actor_id=n.author_id
         JOIN accounts a ON a.id=n.author_id AND a.host IS NOT NULL
         JOIN federation_actors ap ON ap.account_id=n.author_id
         CROSS JOIN LATERAL (
             SELECT jsonb_object_agg(k,o.raw_json->k) AS object
             FROM unnest($2::text[] || ARRAY['tag']) AS fields(k) WHERE o.raw_json ? k
         ) metadata
         WHERE n.id=ANY($1) AND NOT n.reference_only AND NOT n.pure_renote AND n.renote_of IS NULL
         AND n.visibility IN ('public','home') AND n.deleted_at IS NULL AND NOT a.is_suspended
         AND NOT federation_has_rule(a.host,'blocked')
         AND (n.version=1 OR EXISTS (
             SELECT FROM note_revisions r WHERE r.note_id=n.id AND r.revision>0))
         AND o.raw_json->>'id'=o.object_uri AND o.raw_json->>'attributedTo'=ap.actor_uri
         AND (o.raw_json ?| $2 OR o.raw_json->'tag' @> '[{\"type\":\"Link\"}]'::jsonb
             OR o.raw_json->'tag' @> '{\"type\":\"Link\"}'::jsonb
             OR o.raw_json->'tag' @> '[{\"type\":\"https://www.w3.org/ns/activitystreams#Link\"}]'::jsonb
             OR o.raw_json->'tag' @> '{\"type\":\"https://www.w3.org/ns/activitystreams#Link\"}'::jsonb)"
    )
    .bind::<Array<Text>, _>(ids)
    .bind::<Array<Text>, _>(keys)
    .bind::<Text, _>(super::note_content::MFM_MEDIA_TYPE)
    .load::<Snapshot>(conn)
    .await
}

const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";

fn field<'a>(
    object: &'a serde_json::Map<String, Value>,
    compact: &str,
    expanded: &str,
) -> Result<Option<&'a Value>, ()> {
    match (object.get(compact), object.get(expanded)) {
        (Some(_), Some(_)) => Err(()),
        (compact, expanded) => Ok(compact.or(expanded)),
    }
}

fn automatically_approves(policy: Option<&Value>, quoter: &str, followers: Option<&str>) -> bool {
    let Some(policy) = policy else { return true };
    let Some(policy) = policy.as_object() else {
        return false;
    };
    let can_quote = match field(policy, "canQuote", "https://gotosocial.org/ns#canQuote") {
        Ok(None) => return true,
        Ok(Some(value)) => value,
        Err(()) => return false,
    };
    let Some(can_quote) = can_quote.as_object() else {
        return false;
    };
    let Ok(Some(automatic)) = field(
        can_quote,
        "automaticApproval",
        "https://gotosocial.org/ns#automaticApproval",
    ) else {
        return false;
    };
    let matches = |uri: &str| {
        !uri.is_empty()
            && (matches!(uri, PUBLIC | "as:Public" | "Public")
                || uri == quoter
                || followers == Some(uri))
    };
    match automatic {
        Value::String(uri) => matches(uri),
        Value::Array(entries) if entries.len() <= 256 => entries
            .iter()
            .try_fold(false, |found, entry| {
                entry.as_str().map(|uri| matches(uri) || found)
            })
            .unwrap_or(false),
        _ => false,
    }
}

pub(super) struct Proof<'a> {
    id: Url,
    quote: &'a str,
    original: &'a str,
    issuer: &'a str,
}

impl<'a> Proof<'a> {
    pub(super) fn requested(
        note: &'a Value,
        target: &'a Target,
        fixture_origins: &[String],
    ) -> Option<Self> {
        if target.local {
            return None;
        }
        let id: Url = one(field(
            note.as_object()?,
            QUOTE_AUTHORIZATION[0],
            QUOTE_AUTHORIZATION[1],
        )
        .ok()??)?
        .as_str()?
        .parse()
        .ok()?;
        let issuer = target.actor_uri.as_deref()?;
        let authority = Url::parse(issuer).ok()?.origin();
        (valid_https(&id, fixture_origins)
            && id.origin() == authority
            && Url::parse(&target.link).ok()?.origin() == authority)
            .then_some(Self {
                id,
                quote: note["id"].as_str()?,
                original: &target.link,
                issuer,
            })
    }

    pub(super) fn matches(&self, document: &Value) -> bool {
        let Some(fields) = document.as_object() else {
            return false;
        };
        let interacts = field(
            fields,
            "interactingObject",
            "https://gotosocial.org/ns#interactingObject",
        )
        .is_ok_and(|value| value.and_then(Value::as_str) == Some(self.quote));
        let target = field(
            fields,
            "interactionTarget",
            "https://gotosocial.org/ns#interactionTarget",
        )
        .ok()
        .flatten()
        .and_then(|value| {
            value
                .as_str()
                .or_else(|| value.get("id").and_then(Value::as_str))
        });
        matches!(
            document["type"].as_str(),
            Some("QuoteAuthorization" | "https://w3id.org/fep/044f#QuoteAuthorization")
        ) && document["id"].as_str() == Some(self.id.as_str())
            && document["attributedTo"].as_str() == Some(self.issuer)
            && interacts
            && target == Some(self.original)
    }
}

fn extend_context(object: &mut Value, terms: Value) {
    let context = &mut object["@context"];
    if let Some(entries) = context.as_array_mut() {
        entries.push(terms);
    } else if context.is_string() {
        *context = json!([std::mem::take(context), terms]);
    } else {
        *context = json!(["https://www.w3.org/ns/activitystreams", terms]);
    }
}

pub(super) fn advertise(object: &mut Value, author: &str, visibility: &str, allow_quotes: bool) {
    let automatic = if allow_quotes && matches!(visibility, "public" | "home") {
        PUBLIC
    } else {
        author
    };
    object["interactionPolicy"] = json!({"canQuote": {"automaticApproval": [automatic]}});
    extend_context(
        object,
        json!({
            "gts":"https://gotosocial.org/ns#",
            "interactionPolicy":{"@id":"gts:interactionPolicy","@type":"@id"},
            "canQuote":{"@id":"gts:canQuote","@type":"@id"},
            "automaticApproval":{"@id":"gts:automaticApproval","@type":"@id"}
        }),
    );
}

pub(super) fn proof_uri(id: &str) -> String {
    format!("{}/ap/quote-authorizations/{id}", origin())
}

pub(super) async fn decorate(
    conn: &mut AsyncPgConnection,
    id: &str,
    author: &str,
    target_id: Option<&str>,
    visibility: &str,
    object: &mut Value,
) -> QueryResult<()> {
    let Some(target_id) = target_id else {
        return Ok(());
    };
    let Some(target) = target(conn, target_id, author).await? else {
        return Ok(());
    };
    let permitted = target.permits(author, object["attributedTo"].as_str().unwrap_or_default());
    let public = matches!(visibility, "public" | "home");
    let authorization = if target.local {
        (permitted && public).then(|| proof_uri(id))
    } else if public {
        super::quote_handshake::approval(conn, id, target_id).await?
    } else {
        None
    };
    let waiting = public
        && target.uses_quote_requests()
        && authorization.is_none()
        && target.author != author;
    if !permitted && authorization.is_none() {
        let mut text = object["source"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        append_link(&mut text, &target.link);
        let document = (object["source"]["mediaType"] == super::note_content::MFM_MEDIA_TYPE)
            .then(|| nyatilake_mfm::parse(&text));
        super::note_content::set(object, &text, document.as_ref());
        return Ok(());
    }

    let uri = identity::object_uri(conn, target_id).await?;
    extend_context(
        object,
        json!({
            "misskey":"https://misskey-hub.net/ns#", "_misskey_content":"misskey:_misskey_content",
            "_misskey_quote":"https://misskey-hub.net/ns#_misskey_quote",
            "quoteUrl":"as:quoteUrl", "quoteUri":"http://fedibird.com/ns#quoteUri",
            "quote":{"@id":"https://w3id.org/fep/044f#quote","@type":"@id"},
            "quoteAuthorization":{"@id":"https://w3id.org/fep/044f#quoteAuthorization","@type":"@id"}
        }),
    );
    let link = super::outgoing::html_text(&target.link);
    let html = object["content"].as_str().unwrap_or_default();
    object["content"] = json!(format!(
        r#"{html}<br><br><span class="quote-inline">RE: <a href="{link}">{link}</a></span>"#
    ));
    object["quote"] = json!(uri);
    if !waiting {
        object["_misskey_quote"] = json!(uri);
        object["quoteUrl"] = json!(uri);
        object["quoteUri"] = json!(uri);
    }
    if let Some(authorization) = authorization {
        object["quoteAuthorization"] = json!(authorization);
    }
    Ok(())
}

pub(super) async fn read_authorization(
    conn: &mut AsyncPgConnection,
    id: &str,
) -> QueryResult<Option<Value>> {
    use crate::server::schema::federation_quote_grants as grants;
    let grant = diesel::dsl::exists(
        grants::table
            .filter(grants::quote_id.eq(notes::id))
            .filter(grants::target_id.nullable().eq(notes::renote_of)),
    );
    let quote = notes::table
        .inner_join(accounts::table)
        .filter(notes::id.eq(id))
        .filter(notes::renote_of.is_not_null())
        .filter(not(notes::pure_renote))
        .filter(notes::deleted_at.is_null())
        .filter(not(notes::reference_only).or(grant))
        .filter(notes::visibility.eq_any(["public", "home"]))
        .filter(not(accounts::is_suspended))
        .filter(not(federation_has_rule(accounts::host, "blocked")))
        .select((notes::author_id, notes::renote_of.assume_not_null()))
        .get_result::<(String, String)>(conn)
        .await
        .optional()?;
    let Some((author, original_id)) = quote else {
        return Ok(None);
    };
    let Some(grant) = target(conn, &original_id, &author)
        .await?
        .filter(|original| original.local && original.permits(&author, ""))
    else {
        return Ok(None);
    };
    let actor = identity::actor(conn, &grant.author).await?;
    let object = identity::object_uri(conn, id).await?;
    let original = identity::object_uri(conn, &original_id).await?;
    Ok(Some(json!({
        "@context": ["https://www.w3.org/ns/activitystreams", {
            "gts": "https://gotosocial.org/ns#",
            "QuoteAuthorization": "https://w3id.org/fep/044f#QuoteAuthorization",
            "interactingObject": {"@id": "gts:interactingObject", "@type": "@id"},
            "interactionTarget": {"@id": "gts:interactionTarget", "@type": "@id"}
        }],
        "id": proof_uri(id),
        "type": "QuoteAuthorization",
        "attributedTo": actor.uri,
        "interactingObject": object,
        "interactionTarget": original
    })))
}

pub async fn authorization(Path(id): Path<String>) -> Response {
    let Ok(mut conn) = db::connection().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut response = match read_authorization(&mut conn, &id).await {
        Ok(Some(value)) => super::public::response(value),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    response.headers_mut().insert(
        dioxus::server::axum::http::header::CACHE_CONTROL,
        dioxus::server::axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTHOR: &str = "https://original.example/users/alice";
    const ORIGINAL: &str = "https://original.example/notes/1";
    const QUOTER: &str = "https://quoter.example/users/bob";
    const QUOTE_NOTE: &str = "https://quoter.example/notes/2";
    const STAMP: &str = "https://original.example/stamps/3";

    #[test]
    fn recovered_cards_keep_links_in_the_authors_source() {
        let mut authored = format!("comment\n\n{ORIGINAL}");
        remove_added_link(&mut authored, &format!("comment\n\n{ORIGINAL}"), ORIGINAL);
        assert_eq!(authored, format!("comment\n\n{ORIGINAL}"));
        remove_added_link(&mut authored, "comment", ORIGINAL);
        assert_eq!(authored, "comment");
        let mut link_only = ORIGINAL.to_owned();
        remove_added_link(&mut link_only, "", ORIGINAL);
        assert!(link_only.is_empty());
    }

    #[test]
    fn discovers_only_explicit_quote_references() {
        assert_eq!(reference(&json!({"content": ORIGINAL}), &[]), None);
        assert_eq!(
            reference(&json!({"tag":{"type":"Link","href":ORIGINAL}}), &[]),
            None
        );
        assert_eq!(
            reference(
                &json!({"quote":{"type":"Tombstone"},"_misskey_quote":ORIGINAL}),
                &[]
            ),
            None
        );
        assert_eq!(
            reference(
                &json!({"quoteUrl":"https://user@example.invalid/notes/1"}),
                &[]
            ),
            None
        );
        assert_eq!(
            reference(&json!({"_misskey_quote":ORIGINAL}), &[]),
            Some(ORIGINAL)
        );
        assert_eq!(
            reference(
                &json!({"tag":[{"type":"Link","href":ORIGINAL,
            "rel":"https://misskey-hub.net/ns#_misskey_quote"}]}),
                &[]
            ),
            Some(ORIGINAL)
        );
        assert_eq!(
            reference(
                &json!({"tag":{"type":"Link","href":ORIGINAL,
            "rel":["alternate", "https://misskey-hub.net/ns/#_misskey_quote"]}}),
                &[]
            ),
            Some(ORIGINAL)
        );
        assert_eq!(
            reference(&json!({"quoteUrl":ORIGINAL}), &[]),
            Some(ORIGINAL)
        );
        assert_eq!(
            reference(&json!({"http://fedibird.com/ns#quoteUri":ORIGINAL}), &[]),
            Some(ORIGINAL)
        );
        assert_eq!(
            reference(
                &json!({"https://w3id.org/fep/044f#quote":[{"id":ORIGINAL,"type":"Note"}]}),
                &[]
            ),
            Some(ORIGINAL)
        );
        assert_eq!(
            reference(
                &json!({"quote":ORIGINAL,"https://w3id.org/fep/044f#quote":QUOTE_NOTE}),
                &[]
            ),
            None
        );
        assert_eq!(
            reference(&json!({"id":ORIGINAL,"quote":ORIGINAL}), &[]),
            None
        );
    }

    #[test]
    fn quote_links_scan_all_tags_and_relations_for_conflicts() {
        let relation = "https://misskey-hub.net/ns#_misskey_quote";
        let mut tags = vec![json!({"type": "Hashtag"}); 256];
        tags.push(json!({"type": "Link", "href": ORIGINAL, "rel": relation}));
        assert_eq!(reference(&json!({"tag": tags}), &[]), Some(ORIGINAL));

        let mut relations = vec![json!("alternate"); 256];
        relations.push(json!(relation));
        assert_eq!(
            reference(
                &json!({"tag": {"type": "Link", "href": ORIGINAL, "rel": relations}}),
                &[]
            ),
            Some(ORIGINAL)
        );
        tags.push(json!({"type": "Link", "href": QUOTE_NOTE, "rel": relations}));
        assert_eq!(reference(&json!({"tag": tags}), &[]), None);

        tags.pop();
        tags.push(json!({"type": "Link", "href": ORIGINAL, "rel": relations}));
        assert_eq!(reference(&json!({"tag": tags}), &[]), Some(ORIGINAL));
    }

    #[test]
    fn automatic_approval_requires_absence_public_exact_actor_or_proven_membership() {
        let followers = "https://original.example/collections/network";
        assert!(automatically_approves(None, QUOTER, None));
        for policy in [
            json!({}),
            json!({"canReply":{}}),
            json!({"otherExtension":true}),
        ] {
            assert!(automatically_approves(Some(&policy), QUOTER, None));
        }
        for policy in [
            Value::Null,
            json!("https://original.example/policy"),
            json!({"canQuote": null}),
            json!({"canQuote": {}}),
            json!({"canQuote":{"automaticApproval":[]}}),
            json!({"canQuote":{"manualApproval":[PUBLIC,QUOTER]}}),
            json!({"canQuote":{"automaticApproval":[AUTHOR]}}),
            json!({"canQuote":{"automaticApproval":["https://other.example/followers"]}}),
            json!({"canQuote":{"automaticApproval":[PUBLIC, null]}}),
            json!({"canQuote":{"automaticApproval":PUBLIC,"https://gotosocial.org/ns#automaticApproval":QUOTER}}),
        ] {
            assert!(
                !automatically_approves(Some(&policy), QUOTER, Some(followers)),
                "{policy}"
            );
        }

        let policy = json!({"canQuote":{"automaticApproval":[followers]}});
        assert!(!automatically_approves(Some(&policy), QUOTER, None));
        assert!(automatically_approves(
            Some(&policy),
            QUOTER,
            Some(followers)
        ));
        for allowed in [PUBLIC, QUOTER] {
            let policy =
                json!({"https://gotosocial.org/ns#canQuote":{"automaticApproval":allowed}});
            assert!(automatically_approves(Some(&policy), QUOTER, None));
        }
    }

    #[test]
    fn quote_authorization_binds_the_issuer_stamp_and_both_objects() {
        let target = Target {
            author: "original".into(),
            local: false,
            allow_quotes: false,
            link: ORIGINAL.into(),
            actor_uri: Some(AUTHOR.into()),
            followers_uri: None,
            follows_author: false,
            policy: Some(json!({"canQuote":{"manualApproval":PUBLIC}})),
        };
        for bad in [
            "https://quoter.example/stamps/3",
            "javascript:alert(1)",
            "https://original.example/stamps/3#x",
        ] {
            assert!(Proof::requested(
                &json!({"id":QUOTE_NOTE,"quoteAuthorization":bad}),
                &target,
                &[]
            )
            .is_none());
        }
        let note = json!({"id":QUOTE_NOTE,"quoteAuthorization":STAMP});
        let proof = Proof::requested(&note, &target, &[]).unwrap();
        assert!(!target.permits("quoter", QUOTER));
        assert!(!proof.matches(&note));

        let valid = json!({
            "@context": ["https://www.w3.org/ns/activitystreams", {
                "QuoteAuthorization": "https://w3id.org/fep/044f#QuoteAuthorization",
                "gts": "https://gotosocial.org/ns#",
                "interactingObject": {"@id":"gts:interactingObject","@type":"@id"},
                "interactionTarget": {"@id":"gts:interactionTarget","@type":"@id"}
            }],
            "type":"QuoteAuthorization","id":STAMP,"attributedTo":AUTHOR,
            "interactingObject":QUOTE_NOTE,"interactionTarget":ORIGINAL,
        });
        let document =
            crate::server::federation::context::parse(&serde_json::to_vec(&valid).unwrap())
                .unwrap();
        assert!(proof.matches(&document));
        for (key, wrong) in [
            ("type", "Tombstone"),
            ("id", ORIGINAL),
            ("attributedTo", QUOTER),
            ("interactingObject", ORIGINAL),
            ("interactionTarget", QUOTE_NOTE),
        ] {
            let mut forged = valid.clone();
            forged[key] = json!(wrong);
            assert!(!proof.matches(&forged), "{key}");
        }
        let mut inline = valid;
        inline["interactionTarget"] = json!({"id":ORIGINAL});
        assert!(proof.matches(&inline));
    }

    #[test]
    fn mastodon_note_vocabulary_separates_legacy_automatic_approval_from_fep_proof() {
        // Quote-relevant projection of Mastodon v4.7.5 NoteSerializer and ContextHelper.
        let note = json!({
            "@context": ["https://www.w3.org/ns/activitystreams", {
                "quote": {"@id":"https://w3id.org/fep/044f#quote","@type":"@id"},
                "quoteUri":"http://fedibird.com/ns#quoteUri",
                "_misskey_quote":"https://misskey-hub.net/ns#_misskey_quote",
                "quoteAuthorization":{"@id":"https://w3id.org/fep/044f#quoteAuthorization","@type":"@id"},
                "gts":"https://gotosocial.org/ns#",
                "interactionPolicy":{"@id":"gts:interactionPolicy","@type":"@id"},
                "canQuote":{"@id":"gts:canQuote","@type":"@id"},
                "automaticApproval":{"@id":"gts:automaticApproval","@type":"@id"},
                "manualApproval":{"@id":"gts:manualApproval","@type":"@id"}
            }],
            "type":"Note", "id":QUOTE_NOTE, "attributedTo":QUOTER,
            "to":["https://quoter.example/users/bob/followers"], "cc":[PUBLIC],
            "quote":ORIGINAL, "quoteUri":ORIGINAL, "_misskey_quote":ORIGINAL, "quoteAuthorization":STAMP,
        });
        let wire =
            crate::server::federation::context::parse(&serde_json::to_vec(&note).unwrap()).unwrap();
        assert_eq!(reference(&wire, &[]), Some(ORIGINAL));
        let mut target = Target {
            author: "original".into(),
            local: false,
            allow_quotes: false,
            link: ORIGINAL.into(),
            actor_uri: Some(AUTHOR.into()),
            followers_uri: None,
            follows_author: false,
            policy: Some(json!({"canQuote":{"automaticApproval":[PUBLIC]}})),
        };
        let legacy = json!({"id":QUOTE_NOTE,"_misskey_quote":ORIGINAL,"quoteUrl":ORIGINAL});
        assert!(target.permits_without_proof("quoter", QUOTER, &legacy));
        assert!(!target.permits_without_proof("quoter", QUOTER, &wire));
        let mut without_stamp = wire.clone();
        without_stamp
            .as_object_mut()
            .unwrap()
            .remove("quoteAuthorization");
        assert!(!target.permits_without_proof("quoter", QUOTER, &without_stamp));
        target.policy = Some(json!({"canQuote":{"automaticApproval":[AUTHOR]}}));
        assert!(!target.permits_without_proof("quoter", QUOTER, &legacy));
        assert!(target.permits_without_proof("original", AUTHOR, &without_stamp));
    }

    #[test]
    fn published_policy_explicitly_advertises_the_local_preference() {
        let mut object = json!({"attributedTo":AUTHOR});
        advertise(&mut object, AUTHOR, "home", false);
        assert!(!automatically_approves(
            object.get("interactionPolicy"),
            QUOTER,
            None
        ));
        advertise(&mut object, AUTHOR, "home", true);
        assert!(automatically_approves(
            object.get("interactionPolicy"),
            QUOTER,
            None
        ));
        assert!(crate::server::federation::context::validate(&object).is_ok());
        for scope in ["followers", "specified"] {
            advertise(&mut object, AUTHOR, scope, true);
            assert!(!automatically_approves(
                object.get("interactionPolicy"),
                QUOTER,
                None
            ));
        }
    }
}
