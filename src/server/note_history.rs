use crate::models::note::{NotePoll, PollChoice};
use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{Array, Bool, Integer, Nullable, Text, Timestamptz},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use std::collections::HashMap;

#[derive(Default, Clone)]
pub(super) struct Content {
    pub title: Option<String>,
    pub poll: Option<NotePoll>,
}

pub(super) async fn read(
    conn: &mut AsyncPgConnection,
    ids: &[String],
    viewer: Option<&str>,
) -> QueryResult<HashMap<String, Content>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type=Text)]
        id: String,
        #[diesel(sql_type=Nullable<Text>)]
        title: Option<String>,
        #[diesel(sql_type=Nullable<Array<Text>>)]
        choices: Option<Vec<String>>,
        #[diesel(sql_type=Nullable<Array<Integer>>)]
        votes: Option<Vec<i32>>,
        #[diesel(sql_type=Array<Integer>)]
        mine: Vec<i32>,
        #[diesel(sql_type=Nullable<Bool>)]
        multiple: Option<bool>,
        #[diesel(sql_type=Bool)]
        totals_hidden: bool,
        #[diesel(sql_type=Nullable<Timestamptz>)]
        expires_at: Option<DateTime<Utc>>,
    }

    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "a bound ID relation drives indexed title/poll joins and a correlated ballot array in one snapshot"
    )]
    let rows = diesel::sql_query(
        "SELECT ids.id, h.title, p.choices, p.votes, p.multiple, p.expires_at,
                coalesce(p.totals_hidden, false) AS totals_hidden,
                ARRAY(SELECT b.choice FROM note_poll_votes b
                      WHERE b.note_id = p.note_id AND b.account_id = $2) AS mine
         FROM unnest($1::text[]) AS ids(id)
         LEFT JOIN note_history h ON h.note_id = ids.id
         LEFT JOIN note_polls p ON p.note_id = ids.id
         WHERE h.title IS NOT NULL OR p.note_id IS NOT NULL",
    )
    .bind::<Array<Text>, _>(ids)
    .bind::<Nullable<Text>, _>(viewer)
    .load::<Row>(conn)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let poll = r.choices.zip(r.votes).map(|(choices, votes)| NotePoll {
                choices: choices
                    .into_iter()
                    .zip(votes)
                    .enumerate()
                    .map(|(i, (text, votes))| PollChoice {
                        text,
                        votes: if r.totals_hidden { 0 } else { votes },
                        mine: r.mine.contains(&(i as i32)),
                    })
                    .collect(),
                totals_hidden: r.totals_hidden,
                multiple: r.multiple.unwrap_or(false),
                closed: r.expires_at.is_some_and(|t| t <= Utc::now()),
                expires_at: r.expires_at.map(|t| t.to_rfc3339()),
            });

            (
                r.id,
                Content {
                    title: r.title,
                    poll,
                },
            )
        })
        .collect())
}

#[expect(
    clippy::disallowed_methods,
    reason = "a data-modifying CTE deletes both rows atomically while reporting only the poll deletion count"
)]
pub(super) async fn clear(conn: &mut AsyncPgConnection, id: &str) -> QueryResult<usize> {
    diesel::sql_query(
        "WITH removed AS (DELETE FROM note_history WHERE note_id = $1)
         DELETE FROM note_polls WHERE note_id = $1",
    )
    .bind::<Text, _>(id)
    .execute(conn)
    .await
}
