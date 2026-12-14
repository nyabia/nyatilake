use super::{snapshots, Snapshot};
use crate::server::{
    config, db,
    federation::{
        actor,
        fetch::FetchBudget,
        identity,
        instance::InstanceActor,
        network, policy,
        reference::{self, Missing, ReferenceKind, Resolution},
    },
    schema::notes,
};
use anyhow::{ensure, Context};
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde_json::Value;
use url::Url;

async fn pending(conn: &mut AsyncPgConnection, note_id: &str) -> anyhow::Result<Snapshot> {
    snapshots(conn, &[note_id])
        .await?
        .pop()
        .context("not an unresolved, delivered public or home quote")
}

pub(in crate::server) async fn repair(uri: &str) -> anyhow::Result<()> {
    let mut conn = db::connection().await?;
    let note_id = identity::resolve_note(&mut conn, uri)
        .await?
        .context("quoting note has not been received")?;
    let snapshot = pending(&mut conn, &note_id).await?;
    ensure!(
        snapshot.object["id"] == uri,
        "use the canonical quoting note URI"
    );
    let target_uri = super::reference(&snapshot.object, &config().federation_test_origins)
        .context("no explicit remote quote target")?;

    let quoter: Url = snapshot.quoter.parse()?;
    ensure!(
        policy::allowed(&mut conn, &quoter, false).await?,
        "quoting origin blocked"
    );
    let sender = actor::find_remote_with(&mut conn, &quoter)
        .await?
        .context("unknown quoting actor")?;
    if let Some(id) = identity::resolve_note(&mut conn, target_uri).await? {
        ensure!(
            snapshot
                .permitted(&mut conn, &sender.account_id, &id)
                .await?,
            "quote not permitted"
        );
        return Ok(());
    }
    drop(conn);

    let missing = Missing::remote(target_uri, ReferenceKind::QuoteTarget)
        .context("not a remote quote target")?;
    let client = network::client(&config().federation_test_origins)?;
    let signer = InstanceActor::get().await?;
    let fetched = missing
        .fetch(&client, &mut FetchBudget::default(), signer, &quoter, &[])
        .await?;

    let mut conn = db::connection().await?;
    (*conn)
        .transaction::<(), anyhow::Error, _>(async |conn| {
            actor::lock_person(conn, fetched.owner.as_str()).await?;
            let resolution = Resolution {
                notes: std::slice::from_ref(&fetched),
                ..Default::default()
            };
            reference::lock_objects(conn, &Value::Null, resolution).await?;
            notes::table
                .find(&note_id)
                .filter(notes::author_id.eq(&sender.account_id))
                .select(notes::reference_only)
                .for_share()
                .first::<bool>(conn)
                .await?;
            let current = pending(conn, &note_id).await?;
            ensure!(
                current.quoter == snapshot.quoter && current.object == snapshot.object,
                "quote changed during repair"
            );

            reference::store(conn, &sender, &fetched).await?;
            let id = identity::resolve_note(conn, target_uri)
                .await?
                .context("quote target not stored")?;
            ensure!(
                current.permitted(conn, &sender.account_id, &id).await?,
                "quote not permitted"
            );
            Ok(())
        })
        .await
}
