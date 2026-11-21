INSERT INTO misskey_media_origin (base_url)
SELECT rtrim("objectStorageBaseUrl",'/') FROM mk.meta WHERE "objectStorageBaseUrl" IS NOT NULL
ON CONFLICT (singleton) DO NOTHING;

CREATE TEMP TABLE mk_attachment_refs ON COMMIT DROP AS
SELECT m.id AS note_id, x.position::integer, x.file_id
FROM mk_note_map m
JOIN mk.note n ON n.id=m.old
CROSS JOIN LATERAL unnest(n."fileIds") WITH ORDINALITY AS x(file_id, position);

CREATE TEMP TABLE mk_selected_emojis ON COMMIT DROP AS
WITH used AS MATERIALIZED (
    SELECT DISTINCT emoji FROM mk_reactions WHERE emoji LIKE ':%@%:'
)
SELECT e.* FROM mk.emoji e
WHERE e.host IS NULL OR (':' || e.name || '@' || e.host || ':') IN (SELECT emoji FROM used);

CREATE TEMP TABLE mk_emoji_files ON COMMIT DROP AS
SELECT DISTINCT ON (e.id) e.id AS emoji_id, d.id AS file_id
FROM mk_selected_emojis e JOIN mk.drive_file d ON d.url=e."originalUrl"
WHERE e.host IS NULL
ORDER BY e.id, d."isLink", d.id;

INSERT INTO misskey_media_files
    (old_id, old_owner, owner_id, original_url, source_uri, source_url, object_key,
     thumbnail_url, thumbnail_key, webpublic_url, webpublic_key, media_type, size_bytes,
     md5, alt, sensitive, linked, stored_internal)
SELECT files.id, d."userId", u.id, d.url, d.uri, d.src, d."accessKey",
       d."thumbnailUrl", d."thumbnailAccessKey", d."webpublicUrl", d."webpublicAccessKey",
       d.type, d.size, d.md5, d.comment, d."isSensitive", d."isLink", d."storedInternal"
FROM (SELECT file_id AS id FROM mk_attachment_refs UNION SELECT file_id FROM mk_emoji_files) files
LEFT JOIN mk.drive_file d ON d.id=files.id
LEFT JOIN mk_user_map u ON u.old=d."userId"
ON CONFLICT (old_id) DO NOTHING;

INSERT INTO misskey_note_attachments (note_id, position, file_id, media_id)
SELECT r.note_id, r.position, r.file_id,
       md5(jsonb_build_array('nyatilake/misskey-attachment', n.old, r.position, r.file_id)::text)::uuid::text
FROM mk_attachment_refs r JOIN mk_note_map n ON n.id=r.note_id
ON CONFLICT (note_id, position) DO NOTHING;

INSERT INTO misskey_emoji_assets
    (old_id, name, host, original_url, public_url, source_uri, file_id, media_type, width,
     height, category, aliases, license, local_only, sensitive, allowed_roles, updated_at)
SELECT e.id, e.name, e.host, e."originalUrl", NULLIF(e."publicUrl",''), e.uri, d.file_id,
       e.type, (to_jsonb(e)->>'width')::integer, (to_jsonb(e)->>'height')::integer,
       e.category, e.aliases, e.license, e."localOnly", e."isSensitive",
       e."roleIdsThatCanBeUsedThisEmojiAsReaction", e."updatedAt"
FROM mk_selected_emojis e LEFT JOIN mk_emoji_files d ON d.emoji_id=e.id
ON CONFLICT (old_id) DO NOTHING;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM mk_attachment_refs r LEFT JOIN misskey_note_attachments m
        USING (note_id,position,file_id) WHERE m.note_id IS NULL
    ) OR EXISTS (
        SELECT 1 FROM misskey_media_files m JOIN mk.drive_file f ON f.id=m.old_id
        WHERE (m.old_owner,m.original_url,m.object_key,m.media_type,m.size_bytes,m.md5,m.alt)
            IS DISTINCT FROM (f."userId",f.url,f."accessKey",f.type,f.size,f.md5,f.comment)
    ) OR EXISTS (
        SELECT 1 FROM mk_selected_emojis e LEFT JOIN misskey_emoji_assets m ON m.old_id=e.id
        WHERE (m.name,m.host,m.original_url,m.public_url,m.license,m.local_only,m.sensitive,m.allowed_roles)
            IS DISTINCT FROM (e.name::text,e.host::text,e."originalUrl"::text,
                NULLIF(e."publicUrl",'')::text,e.license::text,e."localOnly",e."isSensitive",
                e."roleIdsThatCanBeUsedThisEmojiAsReaction"::text[])
    ) THEN
        RAISE EXCEPTION 'Misskey media metadata differs from the source';
    END IF;
END $$;

SELECT count(*) AS attachment_references, count(DISTINCT a.file_id) AS unique_attachments,
       count(*) FILTER (WHERE f.original_url IS NULL) AS missing_file_records,
       count(*) FILTER (WHERE f.linked) AS links,
       count(*) FILTER (WHERE f.object_key IS NOT NULL) AS object_keys
FROM mk_attachment_refs a JOIN misskey_media_files f ON f.old_id=a.file_id;
SELECT count(*) FILTER (WHERE host IS NULL) AS local_emojis,
       count(*) FILTER (WHERE host IS NULL AND file_id IS NOT NULL) AS local_emojis_with_file,
       count(*) FILTER (WHERE host IS NOT NULL) AS used_remote_emojis
FROM misskey_emoji_assets;
