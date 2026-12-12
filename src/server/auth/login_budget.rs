use super::db;
use diesel::{
    prelude::*,
    sql_types::{BigInt, Binary, Bool, Integer, SmallInt},
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

#[declare_sql_function]
extern "SQL" {
    fn login_budget_key_secret() -> Binary;
    fn login_budget_reserve(stage: SmallInt, digest: Binary) -> BigInt;
    fn login_budget_finish(
        stage: SmallInt,
        digest: Binary,
        lease: BigInt,
        verified: Bool,
    ) -> Integer;
    fn login_budget_cleanup() -> Integer;
}

#[derive(Clone, Copy)]
pub(super) enum Stage {
    Password = 0,
    Otp = 1,
}

pub(super) struct Key {
    stage: Stage,
    digest: [u8; 32],
}

pub(super) struct Lease<'a> {
    key: &'a Key,
    id: i64,
}

pub(super) struct Retry {
    pub(super) seconds: u32,
    pub(super) new_cooldown: bool,
}

pub(super) async fn secret(conn: &mut AsyncPgConnection) -> QueryResult<Vec<u8>> {
    diesel::select(login_budget_key_secret())
        .get_result(conn)
        .await
}

impl Key {
    pub(super) fn new(stage: Stage, secret: &[u8], subject: &str) -> Self {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts any key length");
        mac.update(&[stage as u8]);
        mac.update(subject.as_bytes());
        Self {
            stage,
            digest: mac.finalize().into_bytes().into(),
        }
    }

    pub(super) async fn reserve(
        &self,
        conn: &mut AsyncPgConnection,
    ) -> QueryResult<Result<Lease<'_>, Retry>> {
        let result: i64 = diesel::select(login_budget_reserve(
            self.stage as i16,
            self.digest.as_slice(),
        ))
        .get_result(conn)
        .await?;
        Ok(if result > 0 {
            Ok(Lease {
                key: self,
                id: result,
            })
        } else {
            Err(Retry {
                seconds: (-result) as u32,
                new_cooldown: false,
            })
        })
    }
}

impl Lease<'_> {
    pub(super) async fn finish(
        self,
        conn: &mut AsyncPgConnection,
        verified: bool,
    ) -> QueryResult<Option<Retry>> {
        let result: i32 = diesel::select(login_budget_finish(
            self.key.stage as i16,
            self.key.digest.as_slice(),
            self.id,
            verified,
        ))
        .get_result(conn)
        .await?;
        Ok((result != 0).then_some(Retry {
            seconds: result.unsigned_abs(),
            new_cooldown: result < 0,
        }))
    }
}

pub(in crate::server) async fn cleanup() -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;
    diesel::select(login_budget_cleanup())
        .get_result::<i32>(&mut conn)
        .await
        .map_err(db::internal)?;
    super::email::cleanup(&mut conn).await.map_err(db::internal)
}

#[cfg(test)]
mod tests;
