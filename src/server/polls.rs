use super::{auth, db, federation::outgoing, posts};
use crate::models::PollDraft;
use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{Array, Bool, Integer, Nullable, Text, Timestamptz},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use serde_json::json;
use std::collections::HashSet;

pub(super) fn validate(poll: &PollDraft) -> Result<(), ServerFnError> {
    if !(2..=10).contains(&poll.choices.len())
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
    diesel::sql_query("INSERT INTO note_polls(note_id,choices,votes,multiple,expires_at) VALUES($1,$2,array_fill(0,ARRAY[cardinality($2)]),$3,$4)")
        .bind::<Text,_>(id).bind::<Array<Text>,_>(&poll.choices).bind::<Bool,_>(poll.multiple)
        .bind::<Nullable<Timestamptz>,_>(end).execute(conn).await.map_err(db::internal)?;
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
    let p=diesel::sql_query("SELECT p.choices,p.multiple,p.expires_at,a.host IS NULL local FROM notes n JOIN note_polls p ON p.note_id=n.id JOIN accounts a ON a.id=n.author_id WHERE n.id=$1 AND n.deleted_at IS NULL FOR UPDATE OF n,p")
        .bind::<Text,_>(id).get_result::<Poll>(conn).await.optional().map_err(db::internal)?.ok_or_else(missing)?;
    if !posts::can_view_note_with(conn, Some(voter), id).await? {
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

    #[derive(QueryableByName)]
    struct Previous {
        #[diesel(sql_type=Integer)]
        choice: i32,
    }
    let previous =
        diesel::sql_query("SELECT choice FROM note_poll_votes WHERE note_id=$1 AND account_id=$2")
            .bind::<Text, _>(id)
            .bind::<Text, _>(voter)
            .load::<Previous>(conn)
            .await
            .map_err(db::internal)?;

    if previous.iter().any(|v| v.choice == idx) {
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
    posts::ensure_outbox_budget(conn).await?;
    diesel::sql_query(
        "INSERT INTO note_poll_votes(source_id,note_id,account_id,choice) VALUES($1,$2,$3,$4)",
    )
    .bind::<Text, _>(&vote_id)
    .bind::<Text, _>(id)
    .bind::<Text, _>(voter)
    .bind::<Integer, _>(idx)
    .execute(conn)
    .await
    .map_err(db::internal)?;
    if p.local {
        diesel::sql_query("UPDATE note_polls SET votes[$2+1]=votes[$2+1]+1 WHERE note_id=$1")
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
    posts::emit_event(conn, "poll.changed", id, 1, json!({"note_id":id})).await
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
        let due=diesel::sql_query("SELECT d.note_id id,a.host IS NULL local FROM poll_deadlines d JOIN notes n ON n.id=d.note_id JOIN accounts a ON a.id=n.author_id WHERE d.expires_at<=clock_timestamp() ORDER BY d.expires_at LIMIT 16 FOR UPDATE OF n,d SKIP LOCKED")
            .load::<Due>(conn).await.map_err(db::internal)?;
        for item in due{
            posts::ensure_outbox_budget(conn).await?;
            changed(conn,&item.id).await?;
            if item.local {outgoing::enqueue_question_update(conn,&item.id).await?;}
            diesel::sql_query("DELETE FROM poll_deadlines WHERE note_id=$1").bind::<Text,_>(&item.id).execute(conn).await.map_err(db::internal)?;
        }
        Ok(())
    }).await.map_err(|e|e.0)
}

pub(super) fn render(object: &mut serde_json::Value, poll: crate::models::NotePoll) {
    object["type"] = json!("Question");
    let choices:Vec<_>=poll.choices.into_iter().map(|c|json!({"type":"Note","name":c.text,"replies":{"type":"Collection","totalItems":c.votes}})).collect();
    object[if poll.multiple { "anyOf" } else { "oneOf" }] = json!(choices);
    if let Some(end) = poll.expires_at {
        object[if poll.closed { "closed" } else { "endTime" }] = json!(end);
    }
}
