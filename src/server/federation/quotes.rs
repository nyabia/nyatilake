use super::{db, identity, origin, reference::{Missing, ReferenceKind, Resolution}};
use crate::server::{schema::{accounts, notes}, sql::federation_has_rule};
use diesel::{
    dsl::not,
    prelude::*,
    sql_types::{Bool, Jsonb, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::server::axum::{
    extract::Path,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{json, Value};
use url::Url;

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
    fn permits(&self, author: &str, quoter: &str) -> bool {
        if self.local {
            return self.author == author || self.allow_quotes;
        }
        automatically_approves(
            self.policy.as_ref(),
            quoter,
            self.followers_uri.as_deref().filter(|_| self.follows_author),
        )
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
        AND n.deleted_at IS NULL AND n.visibility='public' AND NOT n.pure_renote AND NOT a.is_suspended
        AND NOT federation_has_rule(a.host,'blocked') AND NOT EXISTS (SELECT FROM blocks b WHERE
            (b.blocker_id=$2 AND b.blocked_id=a.id) OR (b.blocker_id=a.id AND b.blocked_id=$2))
        FOR SHARE OF n")
        .bind::<Text,_>(id).bind::<Text,_>(author).bind::<Text,_>(origin()).bind::<Text,_>(crate::models::note_path_id(id))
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

fn reference<'a>(note: &'a Value, fixture_origins: &[String]) -> Option<&'a str> {
    let uri = if let Some(value) = [
        "quote", "https://w3id.org/fep/044f#quote", "quoteUri", "quoteUrl", "_misskey_quote",
    ].into_iter().find_map(|key| note.get(key)) {
        // A Tombstone or malformed canonical quote must not fall back to a legacy field.
        value.as_str()?
    } else {
        let tags = note.get("tag")?;
        let tag = tags.as_array().map_or_else(|| std::slice::from_ref(tags), Vec::as_slice)
            .iter().take(256).find(|tag| tag["type"] == "Link" && matches!(tag["rel"].as_str(),
                Some("https://misskey-hub.net/ns#_misskey_quote" | "https://misskey-hub.net/ns/#_misskey_quote")))?;
        tag["href"].as_str()?
    };
    if uri.len() > 2048 {
        return None;
    }
    uri.parse::<Url>().ok()
        .filter(|url| valid_https(url, fixture_origins))
        .map(|_| uri)
}

fn valid_https(url: &Url, fixture_origins: &[String]) -> bool {
    url.as_str().len() <= 2048
        && (url.scheme() == "https" || fixture_origins.contains(&url.origin().ascii_serialization()))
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
    let Some(uri) = reference(note, fixtures).filter(|uri| note["id"].as_str() != Some(*uri)) else {
        return Ok(None);
    };

    if let Some(id) = identity::resolve_note(conn, uri).await? {
        let Some(target) = target(conn, &id, author).await? else {
            return Ok(None);
        };
        if target.permits(author, quoter.as_str()) {
            return Ok(Some(id));
        }
        if let Some(resolution) = resolution {
            if let Some(proof) = Proof::requested(note, &target, fixtures) {
                if resolution.authorization.is_some_and(|document| proof.matches(document)) {
                    return Ok(Some(id));
                }
                if resolution.discover(ReferenceKind::QuoteAuthorization) {
                    if let Some(missing) = Missing::remote(proof.id.as_str(), ReferenceKind::QuoteAuthorization) {
                        return Err(missing.into());
                    }
                }
            }
        }
        append_link(text, &target.link);
    } else if let Some(missing) = Missing::remote(uri, ReferenceKind::QuoteTarget) {
        if resolution.is_some_and(|resolution| resolution.discover(ReferenceKind::QuoteTarget)) {
            return Err(missing.into());
        }
        append_link(text, uri);
    }
    Ok(None)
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
    let Some(policy) = policy.as_object() else { return false };
    let can_quote = match field(policy, "canQuote", "https://gotosocial.org/ns#canQuote") {
        Ok(None) => return true,
        Ok(Some(value)) => value,
        Err(()) => return false,
    };
    let Some(can_quote) = can_quote.as_object() else { return false };
    let Ok(Some(automatic)) = field(can_quote, "automaticApproval", "https://gotosocial.org/ns#automaticApproval")
    else {
        return false;
    };
    let matches = |uri: &str| uri == PUBLIC || uri == quoter || followers == Some(uri);
    match automatic {
        Value::String(uri) => matches(uri),
        Value::Array(entries) if entries.len() <= 256 => {
            entries.iter().try_fold(false, |found, entry| {
                entry.as_str().map(|uri| matches(uri) || found)
            }).unwrap_or(false)
        }
        _ => false,
    }
}

struct Proof<'a> {
    id: Url,
    quote: &'a str,
    original: &'a str,
    issuer: &'a str,
}

impl<'a> Proof<'a> {
    fn requested(note: &'a Value, target: &'a Target, fixture_origins: &[String]) -> Option<Self> {
        if target.local {
            return None;
        }
        let id: Url = field(note.as_object()?, "quoteAuthorization", "https://w3id.org/fep/044f#quoteAuthorization")
            .ok()??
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

    fn matches(&self, document: &Value) -> bool {
        let Some(fields) = document.as_object() else { return false };
        let interacts = field(fields, "interactingObject", "https://gotosocial.org/ns#interactingObject")
            .is_ok_and(|value| value.and_then(Value::as_str) == Some(self.quote));
        let target = field(fields, "interactionTarget", "https://gotosocial.org/ns#interactionTarget")
            .ok().flatten()
            .and_then(|value| value.as_str().or_else(|| value.get("id").and_then(Value::as_str)));
        matches!(document["type"].as_str(), Some("QuoteAuthorization" | "https://w3id.org/fep/044f#QuoteAuthorization"))
            && document["id"].as_str() == Some(self.id.as_str())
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

pub(super) fn advertise(object: &mut Value, author: &str, allow_quotes: bool) {
    let automatic = if allow_quotes { PUBLIC } else { author };
    object["interactionPolicy"] = json!({"canQuote": {"automaticApproval": [automatic]}});
    extend_context(object, json!({
        "gts":"https://gotosocial.org/ns#",
        "interactionPolicy":{"@id":"gts:interactionPolicy","@type":"@id"},
        "canQuote":{"@id":"gts:canQuote","@type":"@id"},
        "automaticApproval":{"@id":"gts:automaticApproval","@type":"@id"}
    }));
}

fn proof_uri(id: &str) -> String {
    format!("{}/ap/quote-authorizations/{id}", origin())
}

pub(super) async fn decorate(
    conn: &mut AsyncPgConnection,
    id: &str,
    author: &str,
    target_id: Option<&str>,
    object: &mut Value,
) -> QueryResult<()> {
    let Some(target_id) = target_id else {
        return Ok(());
    };
    let Some(target) = target(conn, target_id, author).await? else {
        return Ok(());
    };
    if !target.permits(author, object["attributedTo"].as_str().unwrap_or_default()) {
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
    extend_context(object, json!({
        "misskey":"https://misskey-hub.net/ns#", "_misskey_content":"misskey:_misskey_content",
        "_misskey_quote":"misskey:_misskey_quote", "quoteUrl":"as:quoteUrl",
        "quote":{"@id":"https://w3id.org/fep/044f#quote","@type":"@id"},
        "quoteAuthorization":{"@id":"https://w3id.org/fep/044f#quoteAuthorization","@type":"@id"}
    }));
    let link = super::outgoing::html_text(&target.link);
    let html = object["content"].as_str().unwrap_or_default();
    object["content"] = json!(format!(
        r#"{html}<p class="quote-inline">RE: <a href="{link}">{link}</a></p>"#
    ));
    object["quote"] = json!(uri);
    object["_misskey_quote"] = json!(uri);
    object["quoteUrl"] = json!(uri);
    if target.local {
        object["quoteAuthorization"] = json!(proof_uri(id));
    }
    Ok(())
}

async fn read_authorization(conn: &mut AsyncPgConnection, id: &str) -> QueryResult<Option<Value>> {
    let quote = notes::table
        .inner_join(accounts::table)
        .filter(notes::id.eq(id))
        .filter(notes::renote_of.is_not_null())
        .filter(not(notes::pure_renote))
        .filter(notes::deleted_at.is_null())
        .filter(notes::visibility.eq_any(["public", "home"]))
        .filter(not(accounts::is_suspended))
        .filter(not(federation_has_rule(accounts::host, "blocked")))
        .select((notes::author_id, notes::renote_of.assume_not_null()))
        .get_result::<(String, String)>(conn)
        .await
        .optional()?;
    let Some((author, original_id)) = quote else { return Ok(None) };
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
    match read_authorization(&mut conn, &id).await {
        Ok(Some(value)) => super::public::response(value),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTHOR: &str = "https://original.example/users/alice";
    const ORIGINAL: &str = "https://original.example/notes/1";
    const QUOTER: &str = "https://quoter.example/users/bob";
    const QUOTE: &str = "https://quoter.example/notes/2";
    const STAMP: &str = "https://original.example/stamps/3";

    #[test]
    fn discovers_only_explicit_quote_references() {
        assert_eq!(reference(&json!({"content": ORIGINAL}), &[]), None);
        assert_eq!(reference(&json!({"tag":{"type":"Link","href":ORIGINAL}}), &[]), None);
        assert_eq!(reference(&json!({"quote":{"type":"Tombstone"},"_misskey_quote":ORIGINAL}), &[]), None);
        assert_eq!(reference(&json!({"quoteUrl":"https://user@example.invalid/notes/1"}), &[]), None);
        assert_eq!(reference(&json!({"_misskey_quote":ORIGINAL}), &[]), Some(ORIGINAL));
        assert_eq!(reference(&json!({"tag":[{"type":"Link","href":ORIGINAL,
            "rel":"https://misskey-hub.net/ns#_misskey_quote"}]}), &[]), Some(ORIGINAL));
    }

    #[test]
    fn automatic_approval_requires_absence_public_exact_actor_or_proven_membership() {
        let followers = "https://original.example/collections/network";
        assert!(automatically_approves(None, QUOTER, None));
        for policy in [json!({}), json!({"canReply":{}}), json!({"otherExtension":true})] {
            assert!(automatically_approves(Some(&policy), QUOTER, None));
        }
        for policy in [
            Value::Null, json!("https://original.example/policy"),
            json!({"canQuote": null}), json!({"canQuote": {}}),
            json!({"canQuote":{"automaticApproval":[]}}),
            json!({"canQuote":{"manualApproval":[PUBLIC,QUOTER]}}),
            json!({"canQuote":{"automaticApproval":[AUTHOR]}}),
            json!({"canQuote":{"automaticApproval":["https://other.example/followers"]}}),
            json!({"canQuote":{"automaticApproval":[PUBLIC, null]}}),
            json!({"canQuote":{"automaticApproval":PUBLIC,"https://gotosocial.org/ns#automaticApproval":QUOTER}}),
        ] {
            assert!(!automatically_approves(Some(&policy), QUOTER, Some(followers)), "{policy}");
        }

        let policy = json!({"canQuote":{"automaticApproval":[followers]}});
        assert!(!automatically_approves(Some(&policy), QUOTER, None));
        assert!(automatically_approves(Some(&policy), QUOTER, Some(followers)));
        for allowed in [PUBLIC, QUOTER] {
            let policy = json!({"https://gotosocial.org/ns#canQuote":{"automaticApproval":allowed}});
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
        for bad in ["https://quoter.example/stamps/3", "javascript:alert(1)", "https://original.example/stamps/3#x"] {
            assert!(Proof::requested(&json!({"id":QUOTE,"quoteAuthorization":bad}), &target, &[]).is_none());
        }
        let note = json!({"id":QUOTE,"quoteAuthorization":STAMP});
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
            "interactingObject":QUOTE,"interactionTarget":ORIGINAL,
        });
        let document = crate::server::federation::context::parse(&serde_json::to_vec(&valid).unwrap()).unwrap();
        assert!(proof.matches(&document));
        for (key, wrong) in [
            ("type","Tombstone"), ("id",ORIGINAL), ("attributedTo",QUOTER),
            ("interactingObject",ORIGINAL), ("interactionTarget",QUOTE),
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
    fn published_policy_explicitly_advertises_the_local_preference() {
        let mut object = json!({"attributedTo":AUTHOR});
        advertise(&mut object, AUTHOR, false);
        assert!(!automatically_approves(object.get("interactionPolicy"), QUOTER, None));
        advertise(&mut object, AUTHOR, true);
        assert!(automatically_approves(object.get("interactionPolicy"), QUOTER, None));
        assert!(crate::server::federation::context::validate(&object).is_ok());
    }
}
