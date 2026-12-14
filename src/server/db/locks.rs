use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Integer, Text},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};

#[derive(diesel::sql_types::SqlType, diesel::query_builder::QueryId)]
#[diesel(postgres_type(name = "void"))]
pub struct PgVoid;

#[declare_sql_function]
extern "SQL" {
    fn pg_advisory_xact_lock(key: BigInt) -> PgVoid;
    fn pg_advisory_xact_lock_shared(key: BigInt) -> PgVoid;
    fn hashtext(value: Text) -> Integer;
    fn hashtextextended(value: Text, seed: BigInt) -> BigInt;
    fn pg_advisory_lock(key: BigInt) -> PgVoid;
    fn set_config(name: Text, value: Text, local: Bool) -> Text;
}

pub(crate) async fn advisory_lock(conn: &mut AsyncPgConnection, key: i64) -> QueryResult<()> {
    diesel::select(pg_advisory_xact_lock(key))
        .execute(conn)
        .await?;
    Ok(())
}

pub(crate) async fn advisory_name_lock(
    conn: &mut AsyncPgConnection,
    value: &str,
    seed: i64,
) -> QueryResult<()> {
    diesel::select(pg_advisory_xact_lock(hashtextextended(value, seed)))
        .execute(conn)
        .await?;
    Ok(())
}

pub(crate) async fn advisory_name_lock_shared(
    conn: &mut AsyncPgConnection,
    value: &str,
    seed: i64,
) -> QueryResult<()> {
    diesel::select(pg_advisory_xact_lock_shared(hashtextextended(value, seed)))
        .execute(conn)
        .await?;
    Ok(())
}

pub(crate) async fn advisory_hashtext_lock(
    conn: &mut AsyncPgConnection,
    value: &str,
) -> QueryResult<()> {
    diesel::select(pg_advisory_xact_lock(hashtext(value).cast::<BigInt>()))
        .execute(conn)
        .await?;
    Ok(())
}
