use crate::{
    extensions::is_server_status_widget,
    models::deck::{DeckKind, DeckLayout, SavedDeck},
    server::{
        auth, db,
        schema::{account_decks as decks, accounts},
    },
};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::collections::HashMap;

fn same_viewer(actual: &str, expected: &str) -> Result<(), ServerFnError> {
    if actual == expected {
        Ok(())
    } else {
        Err(auth::error(409, "로그인 계정이 바뀌었습니다."))
    }
}

pub(crate) async fn get(viewer: &str, expected_account: &str) -> Result<SavedDeck, ServerFnError> {
    same_viewer(viewer, expected_account)?;
    let mut conn = db::connection().await?;
    let record = decks::table
        .find(viewer)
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
    viewer: &str,
    expected_account: &str,
    expected_revision: i64,
    layout: DeckLayout,
) -> Result<SavedDeck, ServerFnError> {
    same_viewer(viewer, expected_account)?;
    if expected_revision < 0 || !layout.valid() {
        return Err(auth::error(400, "저장할 수 없는 덱 구성입니다."));
    }
    let mut conn = db::connection().await?;
    if status_keys(&layout).next().is_none() {
        return store(&mut conn, viewer, expected_revision, layout).await;
    }

    conn.transaction::<_, db::TransactionError, _>(async |conn| {
        check_server_status(conn, viewer, expected_revision, &layout).await?;
        Ok(store(conn, viewer, expected_revision, layout).await?)
    })
    .await
    .map_err(|error| error.0)
}

fn status_keys(layout: &DeckLayout) -> impl Iterator<Item = &str> {
    layout
        .stacks
        .iter()
        .flatten()
        .filter_map(|cell| match &cell.kind {
            DeckKind::Widgets { widgets, .. } => Some(widgets.as_slice()),
            _ => None,
        })
        .flatten()
        .map(String::as_str)
        .filter(|key| is_server_status_widget(key))
}

fn adds_server_status(previous: &DeckLayout, proposed: &DeckLayout) -> bool {
    let mut remaining = HashMap::<&str, usize>::new();
    for key in status_keys(previous) {
        *remaining.entry(key).or_default() += 1;
    }
    status_keys(proposed).any(|key| match remaining.get_mut(key) {
        Some(count) if *count > 0 => {
            *count -= 1;
            false
        }
        _ => true,
    })
}

async fn check_server_status(
    conn: &mut AsyncPgConnection,
    viewer: &str,
    expected_revision: i64,
    proposed: &DeckLayout,
) -> Result<(), db::TransactionError> {
    let admin = accounts::table
        .find(viewer)
        .select(accounts::is_admin)
        .for_share()
        .first::<bool>(conn)
        .await?;
    if admin {
        return Ok(());
    }

    let previous = decks::table
        .find(viewer)
        .select((decks::revision, decks::layout))
        .first::<(i64, serde_json::Value)>(conn)
        .await
        .optional()?;
    let adds = match previous {
        Some((revision, value)) if revision == expected_revision => {
            let previous = serde_json::from_value(value).map_err(db::internal)?;
            adds_server_status(&previous, proposed)
        }
        None if expected_revision == 0 => true,
        _ => return Err(deck_conflict().into()),
    };
    if adds {
        return Err(auth::error(403, "서버 상태 위젯은 관리자만 추가할 수 있습니다.").into());
    }
    Ok(())
}

fn deck_conflict() -> ServerFnError {
    auth::error(
        409,
        "다른 곳에서 덱을 변경했습니다. 최신 구성을 다시 열어 주세요.",
    )
}

async fn store(
    conn: &mut AsyncPgConnection,
    viewer: &str,
    expected_revision: i64,
    layout: DeckLayout,
) -> Result<SavedDeck, ServerFnError> {
    let value = serde_json::to_value(&layout).map_err(db::internal)?;
    let revision = if expected_revision == 0 {
        diesel::insert_into(decks::table)
            .values((
                decks::account_id.eq(viewer),
                decks::layout.eq(&value),
                decks::revision.eq(1_i64),
            ))
            .on_conflict(decks::account_id)
            .do_nothing()
            .returning(decks::revision)
            .get_result::<i64>(conn)
            .await
    } else {
        diesel::update(
            decks::table
                .find(viewer)
                .filter(decks::revision.eq(expected_revision)),
        )
        .set((
            decks::layout.eq(&value),
            decks::revision.eq(decks::revision + 1_i64),
        ))
        .returning(decks::revision)
        .get_result::<i64>(conn)
        .await
    };

    match revision.optional().map_err(db::internal)? {
        Some(revision) => Ok(SavedDeck { revision, layout }),
        None => Err(deck_conflict()),
    }
}
