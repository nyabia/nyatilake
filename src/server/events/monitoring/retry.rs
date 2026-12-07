use crate::server::{
    auth, db,
    schema::{accounts, federation_deliveries as jobs},
};
use chrono::{DateTime, Duration, Utc};
use diesel::{dsl::exists, prelude::*};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub(crate) async fn retry(sequence: i64, generation: i64) -> Result<(), ServerFnError> {
    let operator = auth::mutation_user().await?;
    if !operator.is_admin {
        return Err(auth::error(403, "관리자만 발송을 재시도할 수 있습니다."));
    }
    let mut conn = db::connection().await?;
    reschedule(&mut conn, sequence, generation).await?;
    tracing::info!(sequence, generation, operator = %operator.id, "administrator scheduled a delivery retry");
    Ok(())
}

async fn reschedule(
    conn: &mut AsyncPgConnection,
    sequence: i64,
    generation: i64,
) -> Result<(), ServerFnError> {
    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        let job = jobs::table.filter(jobs::sequence.eq(sequence));
        let actor = job.select(jobs::actor_id).first::<String>(conn).await.optional()?
            .ok_or_else(|| auth::error(404, "발송 기록이 없거나 보관 기간이 지났습니다."))?;
        // New deliveries need a foreign-key lock on this actor. Check successors only after locking it.
        accounts::table.find(&actor).select(accounts::id).for_update().first::<String>(conn).await?;
        let now = Utc::now();
        let eligible = job.filter(jobs::dispatch_generation.eq(generation))
            .filter(jobs::delivered_at.is_null()).filter(jobs::last_error.is_not_null())
            .filter(jobs::last_error.ne("recipient no longer permitted"))
            .filter(jobs::leased_until.is_null().or(jobs::leased_until.lt(now)))
            .filter(jobs::dispatch_until.is_null().or(jobs::dispatch_until.lt(now)));
        let (inbox, failed) = eligible.select((jobs::inbox_uri, jobs::failed_at)).for_update()
            .first::<(String, Option<DateTime<Utc>>)>(conn).await.optional()?
            .ok_or_else(|| auth::error(409, "발송 상태가 바뀌었거나 재시도할 수 없습니다. 새로고침해 주세요."))?;
        if let Some(failed) = failed {
            let newer = jobs::table.filter(jobs::actor_id.eq(&actor)).filter(jobs::inbox_uri.eq(&inbox))
                .filter(jobs::sequence.gt(sequence));
            if failed <= now - Duration::days(7) || diesel::select(exists(newer)).get_result::<bool>(conn).await? {
                return Err(auth::error(409, "보관 기간이 지났거나 같은 수신함에 후속 발송이 있어 순서를 되돌릴 수 없습니다.").into());
            }
        }
        // Keep activity identity, destination, sequence and lifetime attempt count. Workers recheck permissions.
        diesel::update(job).set((
            jobs::dispatch_generation.eq(jobs::dispatch_generation + 1),
            jobs::next_attempt_at.eq(now), jobs::last_error.eq(None::<String>),
            jobs::failed_at.eq(None::<DateTime<Utc>>), jobs::leased_until.eq(None::<DateTime<Utc>>),
            jobs::dispatch_until.eq(None::<DateTime<Utc>>),
        )).execute(conn).await?;
        Ok(())
    }).await.map_err(|error| error.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn manual_retry_fences_stale_work_and_never_reorders_a_finished_lane() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq("retry_actor"),
                accounts::username.eq("retry_actor"),
                accounts::display_name.eq("Retry"),
                accounts::password_hash.eq("!"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let mut sequences = Vec::new();
        for (id, lane, error) in [
            ("old", "one", "HTTP 500"),
            ("later", "one", "HTTP 401"),
            ("cancelled", "two", "recipient no longer permitted"),
            ("leased", "three", "HTTP 503"),
        ] {
            let seq = diesel::insert_into(jobs::table)
                .values((
                    jobs::id.eq(id),
                    jobs::actor_id.eq("retry_actor"),
                    jobs::inbox_uri.eq(lane),
                    jobs::activity_uri.eq(id),
                    jobs::activity.eq(serde_json::json!({"id":id})),
                    jobs::failed_at.eq(Utc::now()),
                    jobs::last_error.eq(error),
                    jobs::attempt_count.eq(16),
                ))
                .returning(jobs::sequence)
                .get_result::<i64>(&mut conn)
                .await
                .unwrap();
            sequences.push(seq);
        }
        diesel::update(jobs::table.find("leased"))
            .set((
                jobs::failed_at.eq(None::<DateTime<Utc>>),
                jobs::leased_until.eq(Utc::now() + Duration::minutes(1)),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        for i in [0, 2, 3] {
            assert!(matches!(
                reschedule(&mut conn, sequences[i], 0).await,
                Err(ServerFnError::ServerError { code: 409, .. })
            ));
        }

        reschedule(&mut conn, sequences[1], 0).await.unwrap();
        assert!(matches!(
            reschedule(&mut conn, sequences[1], 0).await,
            Err(ServerFnError::ServerError { code: 409, .. })
        ));
        let after = jobs::table
            .find("later")
            .select((
                jobs::activity_uri,
                jobs::attempt_count,
                jobs::dispatch_generation,
                jobs::failed_at,
                jobs::last_error,
            ))
            .first::<(String, i32, i64, Option<DateTime<Utc>>, Option<String>)>(&mut conn)
            .await
            .unwrap();
        assert_eq!(after, ("later".into(), 16, 1, None, None));
    }
}
