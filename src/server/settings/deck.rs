use crate::models::deck::{DeckLayout, SavedDeck};
use crate::server::{auth, db, schema::account_decks as decks};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use dioxus::prelude::ServerFnError;

fn same_viewer(actual: &str, expected: &str) -> Result<(), ServerFnError> {
    if actual == expected {
        Ok(())
    } else {
        Err(auth::error(409, "로그인 계정이 바뀌었습니다."))
    }
}

pub(crate) async fn get(expected_account: &str) -> Result<SavedDeck, ServerFnError> {
    let viewer = auth::require_user().await?;
    same_viewer(&viewer.id, expected_account)?;
    let mut conn = db::connection().await?;
    let record = decks::table
        .find(&viewer.id)
        .select((decks::revision, decks::layout))
        .first::<(i64, serde_json::Value)>(&mut conn)
        .await
        .optional()
        .map_err(db::internal)?;

    match record {
        Some((revision, value)) => Ok(SavedDeck {
            revision,
            layout: serde_json::from_value(value).map_err(db::internal)?,
        }),
        None => Ok(SavedDeck::default()),
    }
}

pub(crate) async fn save(
    expected_account: &str,
    expected_revision: i64,
    layout: DeckLayout,
) -> Result<SavedDeck, ServerFnError> {
    let viewer = auth::mutation_user().await?;
    same_viewer(&viewer.id, expected_account)?;
    if expected_revision < 0 || !layout.valid() {
        return Err(auth::error(400, "저장할 수 없는 덱 구성입니다."));
    }
    let value = serde_json::to_value(&layout).map_err(db::internal)?;
    let mut conn = db::connection().await?;
    let revision = if expected_revision == 0 {
        diesel::insert_into(decks::table)
            .values((
                decks::account_id.eq(&viewer.id),
                decks::layout.eq(&value),
                decks::revision.eq(1_i64),
            ))
            .on_conflict(decks::account_id)
            .do_nothing()
            .returning(decks::revision)
            .get_result::<i64>(&mut conn)
            .await
    } else {
        diesel::update(
            decks::table
                .find(&viewer.id)
                .filter(decks::revision.eq(expected_revision)),
        )
        .set((
            decks::layout.eq(&value),
            decks::revision.eq(decks::revision + 1_i64),
        ))
        .returning(decks::revision)
        .get_result::<i64>(&mut conn)
        .await
    };

    match revision.optional().map_err(db::internal)? {
        Some(revision) => Ok(SavedDeck { revision, layout }),
        None => Err(auth::error(
            409,
            "다른 곳에서 덱을 변경했습니다. 최신 구성을 다시 열어 주세요.",
        )),
    }
}
