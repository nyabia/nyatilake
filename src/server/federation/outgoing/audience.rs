use super::{blocked_by_either, internal, NoteChange, OutNote};
use crate::server::{
    auth,
    schema::{
        accounts, blocks, federation_actors, federation_object_recipients as sent, follows,
        misskey_note_recipients, note_poll_votes,
    },
    sql::federation_contact_allowed,
};
use diesel::{
    dsl::{exists, not},
    prelude::*,
    sql_types::{Bool, Nullable, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::{HashMap, HashSet};

diesel::allow_tables_to_appear_in_same_query!(blocks, misskey_note_recipients);

#[derive(Queryable, QueryableByName)]
pub(super) struct Recipient {
    #[diesel(sql_type = Bool)]
    pub(super) explicit: bool,
    #[diesel(sql_type = Text)]
    pub(super) actor_uri: String,
    #[diesel(sql_type = Text)]
    pub(super) account_id: String,
    #[diesel(sql_type = Text)]
    inbox_uri: String,
    #[diesel(sql_type = Nullable<Text>)]
    shared_inbox_uri: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    previous_inbox: Option<String>,
}

impl Recipient {
    pub(super) fn destination(&self, reuse_shared: bool, public_edit: bool) -> (&str, bool) {
        let known_shared = public_edit
            && self.shared_inbox_uri.is_some()
            && self.previous_inbox == self.shared_inbox_uri;
        if !reuse_shared && !known_shared {
            return (&self.inbox_uri, false);
        }
        let shared = self.shared_inbox_uri.as_deref().filter(|value| {
            let (Ok(actor), Ok(endpoint)) =
                (url::Url::parse(&self.actor_uri), url::Url::parse(value))
            else {
                return false;
            };
            matches!(endpoint.scheme(), "https" | "http")
                && endpoint.origin() == actor.origin()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.fragment().is_none()
        });
        let inbox = self
            .previous_inbox
            .as_deref()
            .or(shared)
            .unwrap_or(&self.inbox_uri);
        (inbox, shared == Some(inbox))
    }
}

pub(super) async fn collect(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    note: &OutNote,
    change: NoteChange,
) -> Result<Vec<Recipient>, ServerFnError> {
    if note.visibility == "followers" && note.audience_id != note.author_id {
        let host = accounts::table
            .find(&note.audience_id)
            .select(accounts::host)
            .first::<Option<String>>(conn)
            .await
            .map_err(internal)?;
        if host.is_some() {
            return Err(auth::error(
                409,
                "원격 팔로워 전용 답글의 수신자를 확인할 수 없습니다.",
            ));
        }
    }

    let no_inbox = None::<&str>.into_sql::<Nullable<Text>>();
    let mut recipients = if note.visibility == "specified" {
        misskey_note_recipients::table
            .inner_join(
                federation_actors::table
                    .on(federation_actors::account_id.eq(misskey_note_recipients::account_id)),
            )
            .inner_join(accounts::table.on(accounts::id.eq(misskey_note_recipients::account_id)))
            .filter(misskey_note_recipients::note_id.eq(note_id))
            .filter(not(accounts::is_suspended))
            .filter(federation_contact_allowed(accounts::host, true))
            .filter(not(blocked_by_either(&note.author_id)))
            .select((
                true.into_sql::<Bool>(),
                federation_actors::actor_uri,
                federation_actors::account_id,
                federation_actors::inbox_uri,
                no_inbox,
                no_inbox,
            ))
            .load::<Recipient>(conn)
            .await
            .map_err(internal)?
    } else {
        #[expect(
            clippy::disallowed_methods,
            reason = "one snapshot of indexed follower, mention and parent candidates must be grouped with bool_or before joining eligible actors; Diesel cannot use that UNION ALL as a FROM relation"
        )]
        let rows = diesel::sql_query(include_str!("../note_delivery_targets.sql"))
            .bind::<Text, _>(&note.audience_id)
            .bind::<Text, _>(&note.author_id)
            .bind::<Text, _>(note_id)
            .bind::<Nullable<Text>, _>(note.reply_to.as_deref().or(note.renote_of.as_deref()))
            .bind::<Text, _>(&note.visibility)
            .load::<Recipient>(conn)
            .await
            .map_err(internal)?;
        rows
    };
    if matches!(change, NoteChange::Poll) && note.visibility != "specified" {
        let specified = misskey_note_recipients::table
            .filter(misskey_note_recipients::note_id.eq(note_id))
            .filter(misskey_note_recipients::account_id.eq(accounts::id))
            .select(misskey_note_recipients::account_id);
        let following = follows::table
            .filter(follows::follower_id.eq(accounts::id))
            .filter(follows::followee_id.eq(&note.audience_id))
            .select(follows::follower_id);
        let visibility = note.visibility.as_str().into_sql::<Text>();
        let mut voters = note_poll_votes::table
            .inner_join(
                federation_actors::table
                    .on(federation_actors::account_id.eq(note_poll_votes::account_id)),
            )
            .inner_join(accounts::table.on(accounts::id.eq(note_poll_votes::account_id)))
            .filter(note_poll_votes::note_id.eq(note_id))
            .filter(not(accounts::is_suspended))
            .filter(federation_contact_allowed(accounts::host, true))
            .filter(not(blocked_by_either(&note.author_id)))
            .filter(
                visibility
                    .eq_any(["public", "home"])
                    .or(exists(specified))
                    .or(visibility.eq("followers").and(exists(following))),
            )
            .select((
                false.into_sql::<Bool>(),
                federation_actors::actor_uri,
                federation_actors::account_id,
                federation_actors::inbox_uri,
                no_inbox,
                no_inbox,
            ))
            .distinct()
            .load::<Recipient>(conn)
            .await
            .map_err(internal)?;
        // SQL DISTINCT already deduplicates the voters by the actor's unique account ID.
        let seen: HashSet<_> = recipients.iter().map(|r| r.account_id.as_str()).collect();
        voters.retain(|r| !seen.contains(r.account_id.as_str()));
        recipients.append(&mut voters);
    }
    if matches!(change, NoteChange::Edit(_)) {
        let mut previous: HashMap<_, _> = sent::table
            .filter(sent::note_id.eq(note_id))
            .select((sent::account_id, sent::inbox_uri))
            .load::<(String, String)>(conn)
            .await
            .map_err(internal)?
            .into_iter()
            .collect();
        recipients.retain_mut(|recipient| {
            recipient.previous_inbox = previous.remove(&recipient.account_id);
            recipient.previous_inbox.as_ref().is_some_and(|inbox| {
                inbox == &recipient.inbox_uri
                    || note.visibility == "public"
                        && recipient.shared_inbox_uri.as_ref() == Some(inbox)
            })
        });
    }
    Ok(recipients)
}
