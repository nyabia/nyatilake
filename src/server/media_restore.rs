use super::{db, emojis, media, original_media::Original, schema, settings};
use crate::server::accounts::UserRow;
use diesel::prelude::*;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use std::{collections::BTreeMap, path::Path, time::Duration};

#[derive(Queryable)]
struct Target {
    kind: String,
    sensitive: bool,
    target_id: String,
    object_key: String,
    media_type: String,
    size_bytes: i64,
    md5: String,
    note_id: Option<String>,
    owner_id: Option<String>,
    alt: String,
    shortcode: Option<String>,
}

async fn activate(
    conn: &mut AsyncPgConnection,
    t: &Target,
    original: Original,
) -> anyhow::Result<&'static str> {
    let profile = match t.kind.as_str() {
        "avatar" => Some(crate::models::account::ProfileImage::Avatar),
        "banner" => Some(crate::models::account::ProfileImage::Banner),
        _ => None,
    };

    // One table per target kind; the kind decides which typed update runs.
    let reserved = match profile {
        Some(_) => {
            diesel::update(
                schema::misskey_profile_assets::table
                    .filter(schema::misskey_profile_assets::media_id.eq(&t.target_id))
                    .filter(diesel::dsl::not(schema::misskey_profile_assets::replaced)),
            )
            .set(schema::misskey_profile_assets::restore_started.eq(diesel::dsl::now))
            .execute(conn)
            .await?
        }
        None if t.shortcode.is_some() => {
            diesel::update(
                schema::misskey_emoji_assets::table
                    .filter(schema::misskey_emoji_assets::old_id.eq(&t.target_id)),
            )
            .set(schema::misskey_emoji_assets::restore_started.eq(diesel::dsl::now))
            .execute(conn)
            .await?
        }
        None => {
            diesel::update(
                schema::misskey_note_attachments::table
                    .filter(schema::misskey_note_attachments::media_id.eq(&t.target_id)),
            )
            .set(schema::misskey_note_attachments::restore_started.eq(diesel::dsl::now))
            .execute(conn)
            .await?
        }
    };
    anyhow::ensure!(reserved <= 1, "restore reservation matched several rows");

    conn.transaction::<_, anyhow::Error, _>(async |conn| {
        if profile.is_some() {
            schema::accounts::table
                .find(t.owner_id.as_deref().unwrap_or_default())
                .for_update()
                .select(schema::accounts::id)
                .first::<String>(conn)
                .await?;
        }

        let reserved = match profile {
            Some(_) => {
                diesel::update(
                    schema::misskey_profile_assets::table
                        .filter(schema::misskey_profile_assets::media_id.eq(&t.target_id))
                        .filter(diesel::dsl::not(schema::misskey_profile_assets::replaced)),
                )
                .set(schema::misskey_profile_assets::restore_started.eq(diesel::dsl::now))
                .execute(conn)
                .await?
            }
            None if t.shortcode.is_some() => {
                diesel::update(
                    schema::misskey_emoji_assets::table
                        .filter(schema::misskey_emoji_assets::old_id.eq(&t.target_id)),
                )
                .set(schema::misskey_emoji_assets::restore_started.eq(diesel::dsl::now))
                .execute(conn)
                .await?
            }
            None => {
                diesel::update(
                    schema::misskey_note_attachments::table
                        .filter(schema::misskey_note_attachments::media_id.eq(&t.target_id)),
                )
                .set(schema::misskey_note_attachments::restore_started.eq(diesel::dsl::now))
                .execute(conn)
                .await?
            }
        };
        if reserved == 0 {
            return Ok("removed");
        }

        if let Some(name) = &t.shortcode {
            emojis::lock_name(conn, name).await?;
            if emojis::registered(conn, name).await? {
                return Ok("already_present");
            }
            let mime = original.mime;
            original.store(&format!("emojis/{name}.webp")).await?;
            diesel::insert_into(schema::custom_emojis::table)
                .values((
                    schema::custom_emojis::name.eq(name),
                    schema::custom_emojis::mime_type.eq(mime),
                ))
                .execute(conn)
                .await?;
        } else {
            let owner = t
                .owner_id
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Missing file owner"))?;

            let account = schema::accounts::table
                .find(owner)
                .for_update()
                .select(UserRow::as_select())
                .first(conn)
                .await?;
            if let Some(slot) = profile {
                let active = match slot {
                    crate::models::account::ProfileImage::Avatar => &account.avatar_media_id,
                    crate::models::account::ProfileImage::Banner => &account.banner_media_id,
                };
                if active.is_some()
                    || account.host.is_some()
                    || account.is_suspended
                    || t.sensitive
                    || !original.mime.starts_with("image/")
                {
                    return Ok("removed");
                }
            } else {
                let note = t
                    .note_id
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Missing attachment note"))?;
                let active = schema::notes::table
                    .find(note)
                    .filter(schema::notes::author_id.eq(owner))
                    .filter(schema::notes::deleted_at.is_null())
                    .for_share()
                    .select(schema::notes::id)
                    .first::<String>(conn)
                    .await
                    .optional()?;
                if active.is_none() {
                    return Ok("removed");
                }
            }

            if diesel::select(diesel::dsl::exists(schema::media::table.find(&t.target_id)))
                .get_result(conn)
                .await?
            {
                return Ok("already_present");
            }
            let size = t.size_bytes;
            if let Some(limit) = settings::effective_quota(conn, &account).await? {
                if size > limit.saturating_sub(settings::used_bytes(conn, owner).await?) {
                    return Ok("quota");
                }
            }

            let key = format!("attachments/{}.webp", t.target_id);
            let mime = original.mime;
            let width = original.dimensions.map(|(w, _)| w);
            let height = original.dimensions.map(|(_, h)| h);
            original.store(&key).await?;
            // Preserve the legacy object key even when the bytes are not WebP.
            // The timeline uses the original; there is no separate preview.
            diesel::insert_into(schema::media::table)
                .values((
                    schema::media::id.eq(&t.target_id),
                    schema::media::owner_id.eq(owner),
                    schema::media::note_id.eq(&t.note_id),
                    schema::media::storage_key.eq(&key),
                    schema::media::mime_type.eq(mime),
                    schema::media::size_bytes.eq(size),
                    schema::media::width.eq(width),
                    schema::media::height.eq(height),
                    schema::media::alt.eq(&t.alt),
                    schema::media::sensitive.eq(t.sensitive),
                ))
                .execute(conn)
                .await?;
            if let Some(slot) = profile {
                super::profile_images::assign(conn, owner, slot, Some(&t.target_id)).await?;
            }
        }

        match profile {
            Some(_) => {
                diesel::update(
                    schema::misskey_profile_assets::table
                        .filter(schema::misskey_profile_assets::media_id.eq(&t.target_id)),
                )
                .set(
                    schema::misskey_profile_assets::restore_started
                        .eq(Option::<chrono::DateTime<chrono::Utc>>::None),
                )
                .execute(conn)
                .await?
            }
            None if t.shortcode.is_some() => {
                diesel::update(
                    schema::misskey_emoji_assets::table
                        .filter(schema::misskey_emoji_assets::old_id.eq(&t.target_id)),
                )
                .set(
                    schema::misskey_emoji_assets::restore_started
                        .eq(Option::<chrono::DateTime<chrono::Utc>>::None),
                )
                .execute(conn)
                .await?
            }
            None => {
                diesel::update(
                    schema::misskey_note_attachments::table
                        .filter(schema::misskey_note_attachments::media_id.eq(&t.target_id)),
                )
                .set(
                    schema::misskey_note_attachments::restore_started
                        .eq(Option::<chrono::DateTime<chrono::Utc>>::None),
                )
                .execute(conn)
                .await?
            }
        };

        Ok("activated")
    })
    .await
}

pub async fn restore(root: &Path, check_only: bool) -> anyhow::Result<()> {
    use schema::{misskey_media_files as files, misskey_media_restore_targets as targets};

    let root = root
        .canonicalize()
        .map_err(|_| anyhow::anyhow!("Media root is unavailable"))?;
    anyhow::ensure!(root.is_dir(), "Media root must be a directory");
    let mut conn = db::connection().await?;
    let mut counts = BTreeMap::new();

    for kind in ["attachment", "emoji", "avatar", "banner"] {
        let mut after = String::new();
        loop {
            let batch = targets::table
                .inner_join(files::table)
                .filter(targets::kind.eq(kind))
                .filter(targets::target_id.gt(&after))
                .order(targets::target_id)
                .limit(128)
                .select((
                    targets::kind,
                    files::sensitive.assume_not_null(),
                    targets::target_id,
                    targets::object_key,
                    targets::media_type,
                    targets::size_bytes,
                    targets::md5,
                    targets::note_id,
                    targets::owner_id,
                    targets::alt,
                    targets::shortcode,
                ))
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

pub async fn cleanup() -> anyhow::Result<bool> {
    let mut conn = db::connection().await?;
    // `now() - interval '1 hour'` as a typed bound value, not a SQL fragment.
    let stale = chrono::Utc::now() - chrono::Duration::hours(1);

    let mut worked = false;
    for kind in ["attachment", "emoji", "profile"] {
        let emoji = kind == "emoji";
        let restored = conn
            .transaction::<_, anyhow::Error, _>(async |conn| {
                // Each legacy table carries its own id column; pick the typed row.
                let row: Option<(String, String)> = if kind == "profile" {
                    schema::misskey_profile_assets::table
                        .filter(schema::misskey_profile_assets::restore_started.lt(stale))
                        .order(schema::misskey_profile_assets::restore_started.asc())
                        .limit(1)
                        .for_update()
                        .skip_locked()
                        .select((
                            schema::misskey_profile_assets::media_id,
                            schema::misskey_profile_assets::media_id,
                        ))
                        .get_result(conn)
                        .await
                        .optional()?
                } else if emoji {
                    schema::misskey_emoji_assets::table
                        .filter(schema::misskey_emoji_assets::restore_started.lt(stale))
                        .order(schema::misskey_emoji_assets::restore_started.asc())
                        .limit(1)
                        .for_update()
                        .skip_locked()
                        .select((
                            schema::misskey_emoji_assets::old_id,
                            schema::misskey_emoji_assets::name,
                        ))
                        .get_result(conn)
                        .await
                        .optional()?
                } else {
                    schema::misskey_note_attachments::table
                        .filter(schema::misskey_note_attachments::restore_started.lt(stale))
                        .order(schema::misskey_note_attachments::restore_started.asc())
                        .limit(1)
                        .for_update()
                        .skip_locked()
                        .select((
                            schema::misskey_note_attachments::media_id,
                            schema::misskey_note_attachments::media_id,
                        ))
                        .get_result(conn)
                        .await
                        .optional()?
                };
                let Some((id, key)) = row else {
                    return Ok(false);
                };
                let (present, key) = if emoji {
                    emojis::lock_name(conn, &key).await?;
                    (
                        emojis::registered(conn, &key).await?,
                        format!("emojis/{key}.webp"),
                    )
                } else {
                    (
                        diesel::select(diesel::dsl::exists(schema::media::table.find(&id)))
                            .get_result(conn)
                            .await?,
                        format!("attachments/{key}.webp"),
                    )
                };

                if !present {
                    tokio::time::timeout(Duration::from_secs(5), media::storage().delete(&key))
                        .await??;
                }
                if kind == "profile" {
                    diesel::update(
                        schema::misskey_profile_assets::table
                            .filter(schema::misskey_profile_assets::media_id.eq(&id)),
                    )
                    .set(
                        schema::misskey_profile_assets::restore_started
                            .eq(Option::<chrono::DateTime<chrono::Utc>>::None),
                    )
                    .execute(conn)
                    .await?;
                } else if emoji {
                    diesel::update(
                        schema::misskey_emoji_assets::table
                            .filter(schema::misskey_emoji_assets::old_id.eq(&id)),
                    )
                    .set(
                        schema::misskey_emoji_assets::restore_started
                            .eq(Option::<chrono::DateTime<chrono::Utc>>::None),
                    )
                    .execute(conn)
                    .await?;
                } else {
                    diesel::update(
                        schema::misskey_note_attachments::table
                            .filter(schema::misskey_note_attachments::media_id.eq(&id)),
                    )
                    .set(
                        schema::misskey_note_attachments::restore_started
                            .eq(Option::<chrono::DateTime<chrono::Utc>>::None),
                    )
                    .execute(conn)
                    .await?;
                }
                Ok(true)
            })
            .await?;
        worked |= restored;
    }
    Ok(worked)
}
