use super::{
    auth, db,
    federation::outgoing,
    note_access, outbox,
    schema::{accounts, note_poll_votes, note_polls, notes, poll_deadlines},
};
use crate::models::compose::PollDraft;
use chrono::{DateTime, Utc};
use diesel::{
    pg::Pg,
    prelude::*,
    query_builder::{AstPass, Query, QueryFragment, QueryId},
    sql_types::{Integer, Text, Timestamptz},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;
use std::collections::HashSet;

const DURATION_SECONDS: std::ops::RangeInclusive<i64> = 1..=(10 * 365 * 24 * 60 * 60);
const EXPIRY_BATCH_SIZE: i64 = 16;

diesel::define_sql_function! {
    fn clock_timestamp() -> Timestamptz;
}

pub(super) fn validate(poll: &PollDraft) -> Result<(), ServerFnError> {
    if !(PollDraft::MIN_CHOICES..=PollDraft::MAX_CHOICES).contains(&poll.choices.len())
        || poll.choices.iter().any(|v| {
            v.trim().is_empty() || v.trim() != v || v.chars().count() > PollDraft::MAX_CHOICE_CHARS
        })
        || poll.choices.iter().collect::<HashSet<_>>().len() != poll.choices.len()
    {
        return Err(auth::error(400,"서로 다른 선택지를 2~10개 입력해 주세요. 각 선택지는 앞뒤 공백 없이 50자까지 쓸 수 있어요."));
    }
    if poll
        .expires_in_seconds
        .is_some_and(|seconds| !DURATION_SECONDS.contains(&seconds))
    {
        return Err(auth::error(
            400,
            "투표 기간은 1초에서 10년까지 설정할 수 있습니다.",
        ));
    }
    Ok(())
}

pub(super) async fn create(
    conn: &mut AsyncPgConnection,
    id: &str,
    poll: &PollDraft,
) -> Result<(), ServerFnError> {
    let end = poll
        .expires_in_seconds
        .map(|s| Utc::now() + chrono::Duration::seconds(s));
    let votes = &[0; PollDraft::MAX_CHOICES][..poll.choices.len()];
    diesel::insert_into(note_polls::table)
        .values((
            note_polls::note_id.eq(id),
            note_polls::choices.eq(&poll.choices),
            note_polls::votes.eq(votes),
            note_polls::multiple.eq(poll.multiple),
            note_polls::expires_at.eq(end),
        ))
        .execute(conn)
        .await
        .map_err(db::internal)?;
    Ok(())
}

pub(super) enum Choice<'a> {
    Index(i32),
    RemoteName(&'a str),
}

enum LockedPolls<Q> {
    Vote(Q),
    Due(Q),
}

impl<Q: Query> Query for LockedPolls<Q> {
    type SqlType = Q::SqlType;
}

impl<Q> QueryId for LockedPolls<Q> {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl<Q: QueryFragment<Pg>> QueryFragment<Pg> for LockedPolls<Q> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> QueryResult<()> {
        // Diesel cannot name lock targets; the joined account must not be locked.
        let (query, lock) = match self {
            Self::Vote(query) => (query, " FOR UPDATE OF notes, note_polls"),
            Self::Due(query) => (query, " FOR UPDATE OF notes, poll_deadlines SKIP LOCKED"),
        };
        // Match the previous uncached SQL, including custom plans for the batch limit.
        out.unsafe_to_cache_prepared();
        query.walk_ast(out.reborrow())?;
        out.push_sql(lock);
        Ok(())
    }
}

#[derive(Queryable)]
struct VotePoll {
    choices: Vec<String>,
    multiple: bool,
    expires_at: Option<DateTime<Utc>>,
    local: bool,
}

async fn lock_vote_poll(conn: &mut AsyncPgConnection, id: &str) -> QueryResult<VotePoll> {
    LockedPolls::Vote(
        notes::table
            .inner_join(note_polls::table.on(note_polls::note_id.eq(notes::id)))
            .inner_join(accounts::table.on(accounts::id.eq(notes::author_id)))
            .filter(notes::id.eq(id))
            .filter(notes::deleted_at.is_null())
            .select((
                note_polls::choices,
                note_polls::multiple,
                note_polls::expires_at,
                accounts::host.is_null(),
            )),
    )
    .get_result(conn)
    .await
}

pub(super) async fn vote(
    conn: &mut AsyncPgConnection,
    id: &str,
    voter: &str,
    choice: Choice<'_>,
) -> Result<(), ServerFnError> {
    let missing = || auth::error(404, "투표를 찾을 수 없습니다.");
    let p = lock_vote_poll(conn, id)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(missing)?;
    if !note_access::can_view_note_with(conn, Some(voter), id).await? {
        return Err(missing());
    }

    let idx = match choice {
        Choice::Index(i) if (0..p.choices.len() as i32).contains(&i) => i,
        Choice::RemoteName(label) if p.local => {
            let mut indices = p
                .choices
                .iter()
                .enumerate()
                .filter(|(_, v)| v.as_str() == label);
            let Some((i, _)) = indices.next() else {
                return Err(auth::error(400, "선택지가 없습니다."));
            };
            if indices.next().is_some() {
                return Err(auth::error(400, "선택지 이름이 중복되었습니다."));
            }
            i as i32
        }
        _ => return Err(auth::error(400, "유효한 선택지를 지정해 주세요.")),
    };

    let previous = note_poll_votes::table
        .filter(note_poll_votes::note_id.eq(id))
        .filter(note_poll_votes::account_id.eq(voter))
        .select(note_poll_votes::choice)
        .load::<i32>(conn)
        .await
        .map_err(db::internal)?;

    if previous.contains(&idx) {
        return Ok(());
    }
    if p.expires_at.is_some_and(|t| t <= Utc::now()) {
        return Err(auth::error(409, "이미 마감된 투표입니다."));
    }
    if !p.multiple && !previous.is_empty() {
        return Err(auth::error(409, "이미 선택한 투표입니다."));
    }
    if !p.local
        && p.choices
            .iter()
            .filter(|name| **name == p.choices[idx as usize])
            .count()
            != 1
    {
        return Err(auth::error(
            409,
            "원격 투표의 선택지 이름이 중복되어 선택할 수 없습니다.",
        ));
    }

    let vote_id = uuid::Uuid::now_v7().to_string();
    outbox::ensure_outbox_budget(conn).await?;
    diesel::insert_into(note_poll_votes::table)
        .values((
            note_poll_votes::source_id.eq(&vote_id),
            note_poll_votes::note_id.eq(id),
            note_poll_votes::account_id.eq(voter),
            note_poll_votes::choice.eq(idx),
        ))
        .execute(conn)
        .await
        .map_err(db::internal)?;
    if p.local {
        #[expect(
            clippy::disallowed_methods,
            reason = "Diesel changesets cannot assign to a single array subscript"
        )]
        let increment = diesel::sql_query(
            "UPDATE note_polls SET votes[$2 + 1] = votes[$2 + 1] + 1 WHERE note_id = $1",
        );
        increment
            .bind::<Text, _>(id)
            .bind::<Integer, _>(idx)
            .execute(conn)
            .await
            .map_err(db::internal)?;
        outgoing::enqueue_question_update(conn, id).await?;
    } else {
        outgoing::enqueue_ballot(conn, id, voter, &vote_id, &p.choices[idx as usize]).await?;
    }
    changed(conn, id).await
}

pub(super) async fn changed(conn: &mut AsyncPgConnection, id: &str) -> Result<(), ServerFnError> {
    outbox::emit_event(conn, "poll.changed", id, 1, json!({"note_id":id})).await
}

#[derive(Queryable)]
struct DuePoll {
    note_id: String,
    local: bool,
}

async fn lock_due_polls(conn: &mut AsyncPgConnection) -> QueryResult<Vec<DuePoll>> {
    LockedPolls::Due(
        poll_deadlines::table
            .inner_join(notes::table.on(notes::id.eq(poll_deadlines::note_id)))
            .inner_join(accounts::table.on(accounts::id.eq(notes::author_id)))
            .filter(poll_deadlines::expires_at.le(clock_timestamp()))
            .order(poll_deadlines::expires_at)
            .limit(EXPIRY_BATCH_SIZE)
            .select((poll_deadlines::note_id, accounts::host.is_null())),
    )
    .load(conn)
    .await
}

pub(super) async fn expire() -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), db::TransactionError, _>(async |conn| {
            for poll in lock_due_polls(conn).await? {
                outbox::ensure_outbox_budget(conn).await?;
                changed(conn, &poll.note_id).await?;
                if poll.local {
                    outgoing::enqueue_question_update(conn, &poll.note_id).await?;
                }
                diesel::delete(poll_deadlines::table.find(&poll.note_id))
                    .execute(conn)
                    .await?;
            }
            Ok(())
        })
        .await
        .map_err(|e| e.0)
}

pub(super) fn render(object: &mut serde_json::Value, poll: crate::models::note::NotePoll) {
    object["type"] = json!("Question");
    let choices:Vec<_>=poll.choices.into_iter().map(|c|json!({"type":"Note","name":c.text,"replies":{"type":"Collection","totalItems":c.votes}})).collect();
    object[if poll.multiple { "anyOf" } else { "oneOf" }] = json!(choices);
    if let Some(end) = poll.expires_at {
        object[if poll.closed { "closed" } else { "endTime" }] = json!(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn poll_votes_tally_once_and_reject_a_second_choice() {
        crate::server::CONFIG.get_or_init(|| crate::server::config::Config::parse_from(["test"]));
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values([
                (
                    accounts::id.eq("poll_owner"),
                    accounts::username.eq("poll_owner"),
                    accounts::display_name.eq("Author"),
                    accounts::password_hash.eq("!"),
                ),
                (
                    accounts::id.eq("poll_voter"),
                    accounts::username.eq("poll_voter"),
                    accounts::display_name.eq("Voter"),
                    accounts::password_hash.eq("!"),
                ),
            ])
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq("poll_note"),
                notes::author_id.eq("poll_owner"),
                notes::audience_id.eq("poll_owner"),
                notes::text.eq(""),
                notes::visibility.eq("public"),
                notes::request_id.eq("poll_note"),
                notes::local_author.eq(true),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let draft = PollDraft {
            choices: ["one", "two", "three"].map(str::to_owned).into(),
            multiple: false,
            expires_in_seconds: None,
        };
        create(&mut conn, "poll_note", &draft).await.unwrap();
        let poll = note_polls::table.find("poll_note");
        let stored = poll
            .select((note_polls::choices, note_polls::votes))
            .get_result::<(Vec<String>, Vec<i32>)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(stored, (draft.choices, vec![0, 0, 0]));

        for _ in 0..2 {
            vote(&mut conn, "poll_note", "poll_voter", Choice::Index(1))
                .await
                .unwrap();
        }
        let err = vote(&mut conn, "poll_note", "poll_voter", Choice::Index(0))
            .await
            .unwrap_err();
        assert!(matches!(err, ServerFnError::ServerError { code: 409, .. }));
        assert_eq!(
            poll.select(note_polls::votes)
                .get_result::<Vec<i32>>(&mut conn)
                .await
                .unwrap(),
            [0, 1, 0],
        );
        assert_eq!(
            note_poll_votes::table
                .filter(note_poll_votes::note_id.eq("poll_note"))
                .select(note_poll_votes::choice)
                .load::<i32>(&mut conn)
                .await
                .unwrap(),
            [1],
        );
    }

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn poll_lock_targets_leave_accounts_unlocked_and_skip_busy_expiries() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        let mut admin = AsyncPgConnection::establish(&url).await.unwrap();
        let schema = format!("poll_locks_{}", uuid::Uuid::new_v4().simple());
        #[expect(clippy::disallowed_methods, reason = "DDL identifiers cannot be bound")]
        diesel::sql_query(format!("CREATE SCHEMA {schema}"))
            .execute(&mut admin)
            .await
            .unwrap();

        let mut url = url::Url::parse(&url).unwrap();
        url.query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        db::migrate(url.to_string(), None).await.unwrap();
        let mut locker = AsyncPgConnection::establish(url.as_str()).await.unwrap();
        let mut worker = AsyncPgConnection::establish(url.as_str()).await.unwrap();
        let ids = ["busy_note", "busy_deadline", "ready", "future"];

        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq("author"),
                accounts::username.eq("author"),
                accounts::display_name.eq("Author"),
                accounts::password_hash.eq("!"),
            ))
            .execute(&mut locker)
            .await
            .unwrap();
        diesel::insert_into(notes::table)
            .values(ids.map(|id| {
                (
                    notes::id.eq(id),
                    notes::author_id.eq("author"),
                    notes::audience_id.eq("author"),
                    notes::text.eq(""),
                    notes::visibility.eq("public"),
                    notes::request_id.eq(id),
                )
            }))
            .execute(&mut locker)
            .await
            .unwrap();
        let draft = PollDraft {
            choices: ["one", "two"].map(str::to_owned).into(),
            multiple: false,
            expires_in_seconds: None,
        };
        for id in ids {
            create(&mut locker, id, &draft).await.unwrap();
        }
        let now = Utc::now();
        diesel::insert_into(poll_deadlines::table)
            .values(
                ids.into_iter()
                    .zip([-3, -2, -1, 60])
                    .map(|(id, minutes)| {
                        (
                            poll_deadlines::note_id.eq(id),
                            poll_deadlines::expires_at.eq(now + chrono::Duration::minutes(minutes)),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .execute(&mut locker)
            .await
            .unwrap();

        locker.begin_test_transaction().await.unwrap();
        accounts::table
            .find("author")
            .select(accounts::id)
            .for_update()
            .get_result::<String>(&mut locker)
            .await
            .unwrap();
        notes::table
            .find("busy_note")
            .select(notes::id)
            .for_update()
            .get_result::<String>(&mut locker)
            .await
            .unwrap();
        poll_deadlines::table
            .find("busy_deadline")
            .select(poll_deadlines::note_id)
            .for_update()
            .get_result::<String>(&mut locker)
            .await
            .unwrap();

        worker.begin_test_transaction().await.unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "bound the test if a vote wrongly locks the account"
        )]
        diesel_async::SimpleAsyncConnection::batch_execute(
            &mut worker,
            "SET LOCAL lock_timeout = '2s'",
        )
        .await
        .unwrap();
        let vote = lock_vote_poll(&mut worker, "future").await;
        let due = lock_due_polls(&mut worker).await;
        let note_lock = notes::table
            .find("future")
            .select(notes::id)
            .for_update()
            .skip_locked()
            .get_result::<String>(&mut locker)
            .await
            .optional();
        let poll_lock = note_polls::table
            .find("future")
            .select(note_polls::note_id)
            .for_update()
            .skip_locked()
            .get_result::<String>(&mut locker)
            .await
            .optional();
        drop((worker, locker));

        #[expect(clippy::disallowed_methods, reason = "DDL identifiers cannot be bound")]
        diesel::sql_query(format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&mut admin)
            .await
            .unwrap();
        assert!(vote.unwrap().local);
        assert_eq!(note_lock.unwrap(), None);
        assert_eq!(poll_lock.unwrap(), None);
        let due = due.unwrap();
        let [poll] = due.as_slice() else {
            panic!("only the unlocked, expired poll should be claimed");
        };
        assert_eq!(poll.note_id, "ready");
        assert!(poll.local);
    }
}
