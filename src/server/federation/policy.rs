use diesel::{
    prelude::*,
    sql_types::{Bool, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use url::{Position, Url};

#[derive(QueryableByName)]
struct Decision {
    #[diesel(sql_type=Bool)]
    matched: bool,
}

pub(in crate::server) async fn allowed(
    conn: &mut AsyncPgConnection,
    url: &Url,
    delivery: bool,
) -> QueryResult<bool> {
    let host = &url[Position::BeforeHost..Position::AfterPort];
    Ok(
        diesel::sql_query("SELECT federation_contact_allowed($1, $2) AS matched")
            .bind::<Text, _>(host)
            .bind::<Bool, _>(delivery)
            .get_result::<Decision>(conn)
            .await?
            .matched,
    )
}

pub(super) async fn silenced(conn: &mut AsyncPgConnection, url: &Url) -> QueryResult<bool> {
    let host = &url[Position::BeforeHost..Position::AfterPort];
    Ok(
        diesel::sql_query("SELECT federation_has_rule($1, 'silenced') AS matched")
            .bind::<Text, _>(host)
            .get_result::<Decision>(conn)
            .await?
            .matched,
    )
}

pub(super) async fn resume_responsive_peer(
    conn: &mut AsyncPgConnection,
    url: &Url,
) -> QueryResult<usize> {
    let host = &url[Position::BeforeHost..Position::AfterPort];
    diesel::sql_query("DELETE FROM federation_suspensions WHERE host=lower(rtrim($1,'.')) AND reason='autoSuspendedForNotResponding'")
        .bind::<Text, _>(host).execute(conn).await
}
