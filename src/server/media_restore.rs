use super::{db, emojis, media, original_media::Original, schema, settings};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Integer, Nullable, Text},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use std::{collections::BTreeMap, path::Path, time::Duration};

#[derive(QueryableByName)]
struct Target {
    #[diesel(sql_type=Text)]
    kind: String,
    #[diesel(sql_type=Bool)]
    sensitive: bool,
    #[diesel(sql_type=Text)]
    target_id: String,
    #[diesel(sql_type=Text)]
    object_key: String,
    #[diesel(sql_type=Text)]
    media_type: String,
    #[diesel(sql_type=BigInt)]
    size_bytes: i64,
    #[diesel(sql_type=Text)]
    md5: String,
    #[diesel(sql_type=Nullable<Text>)]
    note_id: Option<String>,
    #[diesel(sql_type=Nullable<Text>)]
    owner_id: Option<String>,
    #[diesel(sql_type=Text)]
    alt: String,
    #[diesel(sql_type=Nullable<Text>)]
    shortcode: Option<String>,
}

async fn activate(
    conn: &mut AsyncPgConnection,
    t: &Target,
    original: Original,
) -> anyhow::Result<&'static str> {
    let profile = match t.kind.as_str() {
        "avatar" => Some(crate::models::ProfileImage::Avatar),
        "banner" => Some(crate::models::ProfileImage::Banner),
        _ => None,
    };

    let reserve = if profile.is_some() {
        "UPDATE misskey_profile_assets SET restore_started=now() WHERE media_id=$1 AND NOT replaced"
    } else if t.shortcode.is_some() {
        "UPDATE misskey_emoji_assets SET restore_started=now() WHERE old_id=$1"
    } else {
        "UPDATE misskey_note_attachments SET restore_started=now() WHERE media_id=$1"
    };
    diesel::sql_query(reserve)
        .bind::<Text, _>(&t.target_id)
        .execute(conn)
        .await?;

    conn.transaction::<_, anyhow::Error, _>(async |conn| {
        if profile.is_some(){
            schema::accounts::table.find(t.owner_id.as_deref().unwrap_or_default()).for_update()
                .select(schema::accounts::id).first::<String>(conn).await?;
        }

        let clear = if profile.is_some(){
            "UPDATE misskey_profile_assets SET restore_started=NULL WHERE media_id=$1"
        } else if t.shortcode.is_some() {
            "UPDATE misskey_emoji_assets SET restore_started=NULL WHERE old_id=$1"
        } else {
            "UPDATE misskey_note_attachments SET restore_started=NULL WHERE media_id=$1"
        };

        if diesel::sql_query(reserve).bind::<Text, _>(&t.target_id).execute(conn).await? == 0 {
            return Ok("removed");
        }

        if let Some(name) = &t.shortcode {
            emojis::lock_name(conn,name).await?;
            if emojis::registered(conn, name).await? {
                return Ok("already_present");
            }
            let mime=original.mime;
            original.store(&format!("emojis/{name}.webp")).await?;
            diesel::insert_into(schema::custom_emojis::table).values((schema::custom_emojis::name.eq(name),schema::custom_emojis::mime_type.eq(mime))).execute(conn).await?;
        } else {
            let owner = t.owner_id.as_ref().ok_or_else(||anyhow::anyhow!("Missing file owner"))?;

            let account = schema::accounts::table.find(owner)
                .for_update().select(db::UserRow::as_select()).first(conn).await?;
            if let Some(slot)=profile{
                let active=match slot {crate::models::ProfileImage::Avatar=>&account.avatar_media_id,crate::models::ProfileImage::Banner=>&account.banner_media_id};
                if active.is_some() || account.host.is_some() || account.is_suspended || t.sensitive || !original.mime.starts_with("image/") {return Ok("removed");}
            }else{
                let note=t.note_id.as_ref().ok_or_else(||anyhow::anyhow!("Missing attachment note"))?;
                let active=schema::notes::table.find(note).filter(schema::notes::author_id.eq(owner)).filter(schema::notes::deleted_at.is_null()).for_share().select(schema::notes::id).first::<String>(conn).await.optional()?;
                if active.is_none(){return Ok("removed");}
            }

            if diesel::select(diesel::dsl::exists(schema::media::table.find(&t.target_id))).get_result(conn).await? {
                return Ok("already_present");
            }
            let size = t.size_bytes;
            if let Some(limit) = settings::effective_quota(conn,&account).await? {
                if size > limit.saturating_sub(settings::used_bytes(conn, owner).await?) {
                    return Ok("quota");
                }
            }

            let key = format!("attachments/{}.webp",t.target_id);
            let mime=original.mime;
            let width=original.dimensions.map(|(w,_)|w);
            let height=original.dimensions.map(|(_,h)|h);
            original.store(&key).await?;
            diesel::sql_query("INSERT INTO media (id,owner_id,note_id,storage_key,mime_type,size_bytes,width,height,alt,sensitive)
                                VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
                .bind::<Text,_>(&t.target_id).bind::<Text,_>(owner).bind::<Nullable<Text>,_>(&t.note_id).bind::<Text,_>(key)
                .bind::<Text,_>(mime).bind::<BigInt,_>(size).bind::<Nullable<Integer>,_>(width).bind::<Nullable<Integer>,_>(height).bind::<Text,_>(&t.alt).bind::<Bool,_>(t.sensitive)
                .execute(conn).await?;
            if let Some(slot)=profile {super::profile_images::assign(conn,owner,slot,Some(&t.target_id)).await?;}
        }

        diesel::sql_query(clear).bind::<Text,_>(&t.target_id).execute(conn).await?;

        Ok("activated")
    }).await
}

pub async fn restore(root: &Path, check_only: bool) -> anyhow::Result<()> {
    let root = root
        .canonicalize()
        .map_err(|_| anyhow::anyhow!("Media root is unavailable"))?;
    anyhow::ensure!(root.is_dir(), "Media root must be a directory");
    let mut conn = db::connection().await?;
    let mut counts = BTreeMap::new();

    for kind in ["attachment", "emoji", "avatar", "banner"] {
        let mut after = String::new();
        loop {
            let batch = diesel::sql_query(
                "SELECT t.*, f.sensitive FROM misskey_media_restore_targets t JOIN misskey_media_files f ON f.old_id=t.old_id
                            WHERE kind=$1 AND target_id>$2 ORDER BY target_id LIMIT 128",
            )
            .bind::<Text, _>(kind)
            .bind::<Text, _>(&after)
            .load::<Target>(&mut conn)
            .await?;
            if batch.is_empty() {
                break;
            }

            for target in batch {
                after.clone_from(&target.target_id);
                let outcome = match Original::verify(&root, &target.object_key, &target.media_type, target.size_bytes, &target.md5) {
                    Ok(ref image) if matches!(target.kind.as_str(),"avatar"|"banner") && !image.mime.starts_with("image/") => "unsupported_profile_image",
                    Ok(_) if check_only => "verified",
                    Ok(image) => activate(&mut conn, &target, image).await.map_err(|_| {
                        anyhow::anyhow!("Could not verify destination bytes or commit the restore; retry after checking PostgreSQL and S3")
                    })?,
                    Err(reason) => reason,
                };
                *counts.entry((target.kind, outcome)).or_insert(0_u64) += 1;
            }
        }
    }

    println!(
        "Pending eligible targets processed: {}",
        counts.values().sum::<u64>()
    );

    for ((kind, result), count) in counts {
        println!("{kind} {result} {count}");
    }

    Ok(())
}

pub async fn cleanup() -> anyhow::Result<()> {
    #[derive(QueryableByName)]
    struct Abandoned {
        #[diesel(sql_type=Text)]
        id: String,
        #[diesel(sql_type=Text)]
        key: String,
    }

    let mut conn = db::connection().await?;

    for kind in ["attachment", "emoji", "profile"] {
        let emoji = kind == "emoji";
        let (read, clear) = if kind == "profile" {
            ("SELECT media_id AS id,media_id AS key FROM misskey_profile_assets WHERE restore_started < now()-interval '1 hour' ORDER BY restore_started LIMIT 1 FOR UPDATE SKIP LOCKED",
             "UPDATE misskey_profile_assets SET restore_started=NULL WHERE media_id=$1")
        } else if emoji {
            ("SELECT old_id AS id, name AS key FROM misskey_emoji_assets
              WHERE restore_started < now()-interval '1 hour' ORDER BY restore_started LIMIT 1 FOR UPDATE SKIP LOCKED",
             "UPDATE misskey_emoji_assets SET restore_started=NULL WHERE old_id=$1")
        } else {
            ("SELECT media_id AS id, media_id AS key FROM misskey_note_attachments
              WHERE restore_started < now()-interval '1 hour' ORDER BY restore_started LIMIT 1 FOR UPDATE SKIP LOCKED",
             "UPDATE misskey_note_attachments SET restore_started=NULL WHERE media_id=$1")
        };

        conn.transaction::<_, anyhow::Error, _>(async |conn| {
            let row = diesel::sql_query(read)
                .get_result::<Abandoned>(conn)
                .await
                .optional()?;
            let Some(row) = row else { return Ok(()) };
            let (present, key) = if emoji {
                emojis::lock_name(conn, &row.key).await?;
                (
                    emojis::registered(conn, &row.key).await?,
                    format!("emojis/{}.webp", row.key),
                )
            } else {
                (
                    diesel::select(diesel::dsl::exists(schema::media::table.find(&row.id)))
                        .get_result(conn)
                        .await?,
                    format!("attachments/{}.webp", row.key),
                )
            };

            if !present {
                tokio::time::timeout(Duration::from_secs(5), media::storage().delete(&key))
                    .await??;
            }
            diesel::sql_query(clear)
                .bind::<Text, _>(&row.id)
                .execute(conn)
                .await?;
            Ok(())
        })
        .await?;
    }
    Ok(())
}
