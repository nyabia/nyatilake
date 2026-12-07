use super::{
    auth, db,
    federation::outgoing,
    note_access, outbox,
    schema::{note_poll_votes, note_polls, poll_deadlines},
};
use crate::models::compose::PollDraft;
use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{Array, Bool, Integer, Nullable, Text, Timestamptz},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;
use std::collections::HashSet;

const MAX_CHOICES: usize = 10;
pub(super) fn validate(poll: &PollDraft) -> Result<(), ServerFnError> {
    if !(2..=MAX_CHOICES).contains(&poll.choices.len())
        || poll
            .choices
            .iter()
            .any(|v| v.trim().is_empty() || v.trim() != v || v.chars().count() > 50)
        || poll.choices.iter().collect::<HashSet<_>>().len() != poll.choices.len()
    {
        return Err(auth::error(400,"서로 다른 선택지를 2~10개 입력해 주세요. 각 선택지는 앞뒤 공백 없이 50자까지 쓸 수 있어요."));
    }
    if poll
        .expires_in_seconds
        .is_some_and(|seconds| !(1..=315_360_000).contains(&seconds))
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
    let votes = &[0; MAX_CHOICES][..poll.choices.len()];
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

pub(super) async fn vote(
    conn: &mut AsyncPgConnection,
    id: &str,
    voter: &str,
    choice: Choice<'_>,
) -> Result<(), ServerFnError> {
    #[derive(QueryableByName)]
    struct Poll {
        #[diesel(sql_type=Array<Text>)]
        choices: Vec<String>,
        #[diesel(sql_type=Bool)]
        multiple: bool,
        #[diesel(sql_type=Nullable<Timestamptz>)]
        expires_at: Option<DateTime<Utc>>,
        #[diesel(sql_type=Bool)]
        local: bool,
    }

    let missing = || auth::error(404, "투표를 찾을 수 없습니다.");
    #[expect(clippy::disallowed_methods, reason = "Diesel cannot restrict FOR UPDATE to notes and polls without locking the joined account")]
    let p=diesel::sql_query("SELECT p.choices,p.multiple,p.expires_at,a.host IS NULL local FROM notes n JOIN note_polls p ON p.note_id=n.id JOIN accounts a ON a.id=n.author_id WHERE n.id=$1 AND n.deleted_at IS NULL FOR UPDATE OF n,p")
        .bind::<Text,_>(id).get_result::<Poll>(conn).await.optional().map_err(db::internal)?.ok_or_else(missing)?;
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
        let increment =
            diesel::sql_query("UPDATE note_polls SET votes[$2+1]=votes[$2+1]+1 WHERE note_id=$1");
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

pub(super) async fn expire() -> Result<(), ServerFnError> {
    #[derive(QueryableByName)]
    struct Due {
        #[diesel(sql_type=Text)]
        id: String,
        #[diesel(sql_type=Bool)]
        local: bool,
    }
    let mut conn = db::connection().await?;
    (*conn).transaction::<(),db::TransactionError,_>(async |conn|{
        #[expect(clippy::disallowed_methods, reason = "the FOR UPDATE OF notes and deadlines lock must skip locked pairs without locking the joined account")]
        let due=diesel::sql_query("SELECT d.note_id id,a.host IS NULL local FROM poll_deadlines d JOIN notes n ON n.id=d.note_id JOIN accounts a ON a.id=n.author_id WHERE d.expires_at<=clock_timestamp() ORDER BY d.expires_at LIMIT 16 FOR UPDATE OF n,d SKIP LOCKED")
            .load::<Due>(conn).await.map_err(db::internal)?;
        for item in due{
            outbox::ensure_outbox_budget(conn).await?;
            changed(conn,&item.id).await?;
            if item.local {outgoing::enqueue_question_update(conn,&item.id).await?;}
            diesel::delete(poll_deadlines::table.find(&item.id)).execute(conn).await.map_err(db::internal)?;
        }
        Ok(())
    }).await.map_err(|e|e.0)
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
    use crate::server::schema::{accounts, notes};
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
}
