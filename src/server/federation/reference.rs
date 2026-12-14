use super::{
    actor, fetch::FetchBudget, identity, instance::InstanceActor, origin, receive::audience,
};
use crate::server::schema::federation_pending_replies;
use anyhow::{ensure, Context};
use diesel::{
    prelude::*,
    sql_types::{Array, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use reqwest_middleware::ClientWithMiddleware;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use url::Url;

const REFERENCE_URI_BYTE_LIMIT: usize = 2048;

pub(super) fn reply_uri(object: &Value) -> Option<&str> {
    let parent = object.get("inReplyTo")?;
    parent.as_str().or_else(|| parent["id"].as_str())
}

pub(super) fn lookup_hint(parent: &Value) -> Option<&str> {
    if let Some(uri) = parent.as_str() {
        return Some(uri);
    }
    // Embedded content is never authoritative, but a restricted audience vetoes lookup.
    let uri = parent["id"].as_str()?;
    audience(parent, None)
        .is_ok_and(|scope| scope == "public")
        .then_some(uri)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReferenceKind {
    ReplyParent,
    AnnounceTarget,
    ReactionTarget,
    QuoteTarget,
    QuoteInstrument,
    QuoteAuthorization,
    FeaturedPost,
}

#[derive(Debug)]
pub(super) struct Missing {
    uri: Url,
    kind: ReferenceKind,
    featured_fence: Option<super::featured::Fence>,
}

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("uncached public note reference")
    }
}
impl std::error::Error for Missing {}

pub(super) struct Fetched {
    pub kind: ReferenceKind,
    pub object: Value,
    pub owner: Url,
    pub person: Option<Arc<Value>>,
    pub featured_fence: Option<super::featured::Fence>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Resolution<'a> {
    pub notes: &'a [Fetched],
    pub attempted: &'a [ReferenceKind],
    pub authorization: Option<&'a Value>,
}

impl Resolution<'_> {
    pub fn discover(self, kind: ReferenceKind) -> bool {
        !self.attempted.contains(&kind)
    }
}

impl Missing {
    pub fn kind(&self) -> ReferenceKind {
        self.kind
    }

    pub fn uri(&self) -> &Url {
        &self.uri
    }

    pub fn optional(&self) -> bool {
        matches!(
            self.kind,
            ReferenceKind::ReplyParent
                | ReferenceKind::QuoteTarget
                | ReferenceKind::QuoteAuthorization
        )
    }

    pub fn remote(uri: &str, kind: ReferenceKind) -> Option<Self> {
        if uri.len() > REFERENCE_URI_BYTE_LIMIT {
            return None;
        }
        let uri = Url::parse(uri).ok()?;
        (uri.as_str().len() <= REFERENCE_URI_BYTE_LIMIT
            && uri.origin() != Url::parse(&origin()).ok()?.origin()
            && matches!(uri.scheme(), "http" | "https")
            && uri.username().is_empty()
            && uri.password().is_none()
            && uri.fragment().is_none())
        .then_some(Self {
            uri,
            kind,
            featured_fence: None,
        })
    }

    pub(super) fn with_featured_fence(mut self, fence: super::featured::Fence) -> Self {
        self.featured_fence = Some(fence);
        self
    }

    pub async fn fetch(
        &self,
        client: &ClientWithMiddleware,
        budget: &mut FetchBudget,
        signer: &InstanceActor,
        sender: &Url,
        prior: &[Fetched],
    ) -> anyhow::Result<Fetched> {
        let object = if self.kind == ReferenceKind::ReplyParent {
            budget.anonymous(client, &self.uri, 1).await?
        } else {
            budget.canonical(client, &self.uri, 1, signer).await?
        };
        let owner = public_owner(&object, &self.uri, self.kind)?;
        ensure!(
            self.kind != ReferenceKind::QuoteInstrument || &owner == sender,
            "foreign quote instrument"
        );
        ensure!(
            self.kind != ReferenceKind::FeaturedPost || &owner == sender,
            "foreign featured note"
        );
        let person = if &owner == sender {
            None
        } else if let Some(person) = prior
            .iter()
            .find(|fetched| fetched.owner == owner)
            .and_then(|fetched| fetched.person.as_ref())
        {
            Some(Arc::clone(person))
        } else {
            let raw = budget.canonical(client, &owner, 2, signer).await?;
            actor::verify_person(&actor::Person::deserialize(&raw)?, &owner)?;
            Some(Arc::new(raw))
        };
        Ok(Fetched {
            kind: self.kind,
            object,
            owner,
            person,
            featured_fence: self.featured_fence.clone(),
        })
    }
}

pub(super) fn public_owner(object: &Value, uri: &Url, kind: ReferenceKind) -> anyhow::Result<Url> {
    let scope = audience(object, None)?;
    ensure!(
        matches!(object["type"].as_str(), Some("Note" | "Question"))
            && object["id"].as_str() == Some(uri.as_str())
            && (scope == "public"
                || (matches!(
                    kind,
                    ReferenceKind::AnnounceTarget
                        | ReferenceKind::ReactionTarget
                        | ReferenceKind::FeaturedPost
                        | ReferenceKind::QuoteTarget
                        | ReferenceKind::QuoteInstrument
                ) && scope == "home")),
        "reference is not a canonical public post"
    );
    let owner = Url::parse(
        object["attributedTo"]
            .as_str()
            .context("missing reference owner")?,
    )?;
    ensure!(
        owner.origin() == uri.origin(),
        "reference owner origin differs"
    );
    Ok(owner)
}

pub(super) async fn store(
    conn: &mut AsyncPgConnection,
    sender: &actor::FederatedActor,
    fetched: &Fetched,
) -> anyhow::Result<()> {
    let uri = fetched.object["id"]
        .as_str()
        .context("missing reference id")?;
    if identity::resolve_note(conn, uri).await?.is_some() {
        return Ok(());
    }

    ensure!(
        super::policy::allowed(conn, &fetched.owner, false).await?,
        "reference origin blocked"
    );
    let owner = match &fetched.person {
        Some(raw) => actor::store_person_in(conn, raw, &fetched.owner).await?,
        None => sender.clone(),
    };

    use crate::server::schema::accounts;
    let active = accounts::table
        .find(&owner.account_id)
        .filter(accounts::is_suspended.eq(false))
        .select(accounts::id)
        .for_share()
        .first::<String>(conn)
        .await
        .optional()?;
    ensure!(active.is_some(), "reference owner suspended");

    super::receive::create_note(
        conn,
        &owner,
        &fetched.object,
        &fetched.object,
        super::receive::NoteSource::Reference(fetched.kind),
    )
    .await
}

pub(super) async fn lock_objects(
    conn: &mut AsyncPgConnection,
    activity: &Value,
    resolution: Resolution<'_>,
) -> anyhow::Result<()> {
    let object = &activity["object"];
    let mut uris = vec![
        object.as_str().or_else(|| object["id"].as_str()),
        reply_uri(object),
    ];
    for fetched in resolution.notes {
        uris.extend([fetched.object["id"].as_str(), reply_uri(&fetched.object)]);
    }
    let local = format!("{}/", origin());
    let uris = uris
        .into_iter()
        .flatten()
        .filter(|s| s.len() <= REFERENCE_URI_BYTE_LIMIT && !s.starts_with(&local))
        .collect::<Vec<_>>();
    #[expect(
        clippy::disallowed_methods,
        reason = "lock only missing distinct URIs in PostgreSQL sort order, from one bound set and one snapshot"
    )]
    let _locked = diesel::sql_query(
        "SELECT pg_advisory_xact_lock(hashtextextended(uri,48112058)) FROM (
        SELECT DISTINCT uri FROM unnest($1::text[]) AS refs(uri)
        WHERE NOT EXISTS (SELECT FROM federation_objects o WHERE o.object_uri=refs.uri)
        ORDER BY uri) missing",
    )
    .bind::<Array<Text>, _>(uris)
    .execute(conn)
    .await?;
    Ok(())
}

pub(super) async fn mark_delivered(
    conn: &mut AsyncPgConnection,
    id: &str,
    visibility: &str,
    text: &str,
    quoted: Option<&str>,
    parent: Option<&str>,
) -> QueryResult<usize> {
    use crate::server::schema::notes;
    let updated = diesel::update(notes::table.find(id))
        .set((
            notes::reference_only.eq(false),
            notes::visibility.eq(visibility),
            notes::text.eq(text),
            notes::renote_of.eq(quoted),
            notes::reply_to.eq(parent),
            notes::version.eq(notes::version + 1),
        ))
        .execute(conn)
        .await?;
    if parent.is_some() {
        diesel::delete(federation_pending_replies::table.find(id))
            .execute(conn)
            .await?;
    }
    Ok(updated)
}

pub(super) async fn attach_waiting(
    conn: &mut AsyncPgConnection,
    delivered: &Value,
    resolution: Resolution<'_>,
) -> anyhow::Result<()> {
    let mut parents = vec![];
    if delivered["type"] == "Create" {
        parents.extend(delivered["object"]["id"].as_str());
    }
    for reference in resolution.notes {
        parents.extend(reference.object["id"].as_str());
    }
    if !parents.is_empty() {
        #[expect(clippy::disallowed_methods, reason = "LATERAL calls a set-returning mutator per matched parent and inserts its exact returned child versions into outbox in one statement")]
        let _inserted = diesel::sql_query("INSERT INTO outbox(id,event_type,object_id,object_version,payload)
            SELECT uuidv7()::text,'note.updated',attached.id,attached.version,jsonb_build_object('note_id',attached.id)
            FROM federation_objects o CROSS JOIN LATERAL attach_federation_replies(o.object_uri,o.note_id) attached
            WHERE o.object_uri=ANY($1)")
            .bind::<Array<Text>,_>(parents).execute(conn).await?;
    }
    Ok(())
}

pub(super) async fn waiting(
    conn: &mut AsyncPgConnection,
    child: &str,
    parent_uri: &str,
) -> anyhow::Result<()> {
    diesel::insert_into(federation_pending_replies::table)
        .values((
            federation_pending_replies::note_id.eq(child),
            federation_pending_replies::parent_uri.eq(parent_uri),
        ))
        .on_conflict(federation_pending_replies::note_id)
        .do_update()
        .set(
            federation_pending_replies::parent_uri.eq(diesel::upsert::excluded(
                federation_pending_replies::parent_uri,
            )),
        )
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{lookup_hint, public_owner, ReferenceKind::*};
    use serde_json::json;
    use url::Url;

    #[test]
    fn embedded_parent_needs_explicit_public_address_before_lookup() {
        let id = "https://town.example/notes/parent";
        let public = "https://www.w3.org/ns/activitystreams#Public";
        assert_eq!(lookup_hint(&json!(id)), Some(id));
        assert_eq!(lookup_hint(&json!({"id":id,"to":[public]})), Some(id));
        for hint in [
            json!({"id":id}),
            json!({"id":id,"cc":[public]}),
            json!({"id":id,"to":["https://town.example/followers"]}),
            json!({"id":id,"to":[public],"bto":["https://town.example/bob"]}),
        ] {
            assert_eq!(lookup_hint(&hint), None);
        }
    }

    #[test]
    fn references_require_a_public_object_and_announces_may_add_home() {
        let id = Url::parse("https://town.example/notes/one").unwrap();
        let actor = Url::parse("https://town.example/users/writer").unwrap();
        let public = "https://www.w3.org/ns/activitystreams#Public";
        let followers = json!([format!("{actor}/followers")]);
        let mut note = json!({"id":id, "type":"Note", "attributedTo":actor, "to":[public]});
        assert_eq!(public_owner(&note, &id, ReplyParent).unwrap(), actor);
        assert_eq!(public_owner(&note, &id, ReactionTarget).unwrap(), actor);
        assert_eq!(public_owner(&note, &id, QuoteTarget).unwrap(), actor);
        note["type"] = json!("Question");
        assert_eq!(public_owner(&note, &id, ReplyParent).unwrap(), actor);
        note["to"] = followers;
        assert!(public_owner(&note, &id, ReplyParent).is_err());
        note["cc"] = json!([public]);
        assert!(public_owner(&note, &id, ReplyParent).is_err());
        assert_eq!(public_owner(&note, &id, QuoteTarget).unwrap(), actor);
        assert_eq!(public_owner(&note, &id, QuoteInstrument).unwrap(), actor);
        assert_eq!(public_owner(&note, &id, AnnounceTarget).unwrap(), actor);
        assert_eq!(public_owner(&note, &id, ReactionTarget).unwrap(), actor);
        note["cc"] = json!([]);
        assert!(public_owner(&note, &id, AnnounceTarget).is_err());
        assert!(public_owner(&note, &id, ReactionTarget).is_err());
        assert!(public_owner(&note, &id, QuoteInstrument).is_err());
        assert!(public_owner(&note, &id, QuoteTarget).is_err());
        note["to"] = json!([public]);
        note["attributedTo"] = json!("https://village.example/users/writer");
        assert!(public_owner(&note, &id, AnnounceTarget).is_err());
        assert!(public_owner(&note, &id, ReactionTarget).is_err());
    }
}

#[cfg(test)]
mod database_tests {
    use super::{attach_waiting, mark_delivered, Fetched, Resolution};
    use crate::server::{
        db,
        schema::{
            accounts, blocks, federation_pending_replies, misskey_note_recipients, notes, outbox,
        },
    };
    use diesel::prelude::*;
    use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl, SimpleAsyncConnection};
    use serde_json::json;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn late_federation_parent_links_only_authorized_children_once() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values(
                ["writer", "responder", "blocked", "stranger"]
                    .iter()
                    .map(|name| {
                        (
                            accounts::id.eq(*name),
                            accounts::username.eq(*name),
                            accounts::display_name.eq(*name),
                            accounts::password_hash.eq("!"),
                            accounts::host.eq(Some("town.example".to_owned())),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(blocks::table)
            .values((
                blocks::blocker_id.eq("writer"),
                blocks::blocked_id.eq("blocked"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(notes::table)
            .values(
                [
                    ("one", "writer", "public", "one"),
                    ("two", "writer", "followers", "two"),
                    ("reply", "responder", "public", "reply"),
                    ("private-reply", "responder", "public", "private-reply"),
                    ("follower-reply", "responder", "followers", "follower-reply"),
                    (
                        "unaddressed-reply",
                        "stranger",
                        "followers",
                        "unaddressed-reply",
                    ),
                    ("direct-reply", "responder", "specified", "direct-reply"),
                    ("outside-reply", "responder", "specified", "outside-reply"),
                    ("blocked-reply", "blocked", "public", "blocked-reply"),
                    ("ancestor", "responder", "public", "ancestor"),
                ]
                .iter()
                .map(|(id, author, visibility, request)| {
                    (
                        notes::id.eq(*id),
                        notes::author_id.eq(*author),
                        notes::audience_id.eq(*author),
                        notes::text.eq(""),
                        notes::visibility.eq(*visibility),
                        notes::request_id.eq(*request),
                    )
                })
                .collect::<Vec<_>>(),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(notes::table.find("one"))
            .set(notes::reply_to.eq("ancestor"))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::update(notes::table.find("reply"))
            .set(notes::reference_only.eq(true))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq("share"),
                notes::author_id.eq("responder"),
                notes::audience_id.eq("responder"),
                notes::text.eq(""),
                notes::visibility.eq("public"),
                notes::request_id.eq("share"),
                notes::pure_renote.eq(true),
                notes::renote_of.eq("reply"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(misskey_note_recipients::table)
            .values(
                [
                    ("two", "responder"),
                    ("direct-reply", "writer"),
                    ("outside-reply", "stranger"),
                ]
                .map(|(note, account)| {
                    (
                        misskey_note_recipients::note_id.eq(note),
                        misskey_note_recipients::account_id.eq(account),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        // One row per fixture note; the object URI is derived from the note id.
        #[expect(clippy::disallowed_methods, reason = "one static fixture: derives object URIs from existing note rows")]
        conn
            .batch_execute(
                "INSERT INTO federation_objects(object_uri,note_id,actor_id,raw_json)
                 SELECT 'https://town.example/notes/'||id,id,author_id,'{}'::jsonb FROM notes WHERE id IN ('one','two','reply');",
            )
            .await
            .unwrap();
        diesel::insert_into(federation_pending_replies::table)
            .values(
                [
                    ("reply", "https://town.example/notes/one"),
                    ("ancestor", "https://town.example/notes/one"),
                    ("blocked-reply", "https://town.example/notes/one"),
                    ("private-reply", "https://town.example/notes/two"),
                    ("follower-reply", "https://town.example/notes/two"),
                    ("unaddressed-reply", "https://town.example/notes/two"),
                    ("direct-reply", "https://town.example/notes/two"),
                    ("outside-reply", "https://town.example/notes/two"),
                ]
                .iter()
                .map(|(note, parent)| {
                    (
                        federation_pending_replies::note_id.eq(*note),
                        federation_pending_replies::parent_uri.eq(*parent),
                    )
                })
                .collect::<Vec<_>>(),
            )
            .execute(&mut conn)
            .await
            .unwrap();
        mark_delivered(&mut conn, "reply", "public", "", None, None)
            .await
            .unwrap();

        let parent = Fetched {
            kind: super::ReferenceKind::ReplyParent,
            object: json!({"id":"https://town.example/notes/one"}),
            owner: "https://town.example/users/writer".parse().unwrap(),
            person: None,
            featured_fence: None,
        };
        let direct = json!({"type":"Create","object":{"id":"https://town.example/notes/reply"}});
        attach_waiting(
            &mut conn,
            &direct,
            Resolution {
                notes: &[parent],
                attempted: &[],
                authorization: None,
            },
        )
        .await
        .unwrap();

        let promoted = notes::table
            .find("reply")
            .select((notes::reference_only, notes::reply_to))
            .first::<(bool, Option<String>)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(promoted, (false, Some("one".into())));
        for parent in ["two", "one", "two"] {
            let activity = json!({"type":"Create","object":{"id":format!("https://town.example/notes/{parent}")}});
            attach_waiting(
                &mut conn,
                &activity,
                Resolution {
                    notes: &[],
                    attempted: &[],
                    authorization: None,
                },
            )
            .await
            .unwrap();
        }

        let links = notes::table
            .filter(notes::reply_to.is_not_null())
            .filter(notes::author_id.eq_any(["writer", "responder", "blocked", "stranger"]))
            .select((notes::id, notes::reply_to))
            .order(notes::id)
            .load::<(String, Option<String>)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(
            links,
            [
                ("direct-reply".into(), Some("two".into())),
                ("follower-reply".into(), Some("two".into())),
                ("one".into(), Some("ancestor".into())),
                ("reply".into(), Some("one".into()))
            ]
        );

        let updates = outbox::table
            .filter(outbox::event_type.eq("note.updated"))
            .filter(outbox::object_id.eq_any([
                "reply",
                "ancestor",
                "blocked-reply",
                "private-reply",
                "follower-reply",
                "unaddressed-reply",
                "direct-reply",
                "outside-reply",
            ]))
            .select((outbox::object_id, outbox::object_version))
            .order(outbox::object_id)
            .load::<(String, i64)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(
            updates,
            [
                ("direct-reply".into(), 2),
                ("follower-reply".into(), 2),
                ("reply".into(), 3)
            ]
        );
    }
}
