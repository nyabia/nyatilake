CREATE TEMP TABLE mk_profile_assets ON COMMIT DROP AS
SELECT k.account_id,x.kind,x.file_id,x.source_url,
       md5(jsonb_build_array('nyatilake/misskey-profile',u.id,x.kind,x.file_id)::text)::uuid::text AS media_id
FROM mk."user" u JOIN public.federation_local_keys k ON k.misskey_id=u.id
CROSS JOIN LATERAL (VALUES ('avatar',u."avatarId",u."avatarUrl"),('banner',u."bannerId",u."bannerUrl")) x(kind,file_id,source_url)
WHERE u.host IS NULL AND x.file_id IS NOT NULL;
INSERT INTO misskey_media_files
    (old_id,old_owner,owner_id,original_url,source_uri,source_url,object_key,
     thumbnail_url,thumbnail_key,webpublic_url,webpublic_key,media_type,size_bytes,
     md5,alt,sensitive,linked,stored_internal)
SELECT DISTINCT p.file_id,d."userId",owner.id,d.url,d.uri,d.src,d."accessKey",
       d."thumbnailUrl",d."thumbnailAccessKey",d."webpublicUrl",d."webpublicAccessKey",
       d.type,d.size,d.md5,d.comment,d."isSensitive",d."isLink",d."storedInternal"
FROM mk_profile_assets p LEFT JOIN mk.drive_file d ON d.id=p.file_id
LEFT JOIN public.accounts owner ON owner.id=pg_temp.mk_id('user',d."userId",pg_temp.mk_created(d."userId"))
ON CONFLICT(old_id) DO NOTHING;
INSERT INTO misskey_profile_assets(account_id,kind,file_id,media_id,source_url)
SELECT account_id,kind,file_id,media_id,source_url FROM mk_profile_assets
ON CONFLICT(account_id,kind) DO NOTHING;
DO $$
BEGIN
    IF EXISTS(SELECT FROM mk."user" u WHERE u.host IS NULL AND (u."avatarId" IS NOT NULL OR u."bannerId" IS NOT NULL)
              AND NOT EXISTS(SELECT FROM federation_local_keys k WHERE k.misskey_id=u.id AND k.account_id=pg_temp.mk_id('user',u.id,pg_temp.mk_created(u.id))))
       OR EXISTS(SELECT FROM mk_profile_assets p
            JOIN misskey_media_files f ON f.old_id=p.file_id LEFT JOIN mk.drive_file d ON d.id=p.file_id
            WHERE (f.old_owner,f.original_url,f.object_key,f.webpublic_url,f.webpublic_key,f.thumbnail_url,
                   f.thumbnail_key,f.media_type,f.size_bytes,f.md5,f.sensitive,f.linked) IS DISTINCT FROM
                  (d."userId",d.url,d."accessKey",d."webpublicUrl",d."webpublicAccessKey",d."thumbnailUrl",
                   d."thumbnailAccessKey",d.type,d.size,d.md5,d."isSensitive",d."isLink"))
       OR EXISTS(SELECT FROM misskey_profile_assets a WHERE NOT EXISTS(
            SELECT FROM mk_profile_assets p WHERE (p.account_id,p.kind)=(a.account_id,a.kind)))
       OR EXISTS(SELECT FROM mk_profile_assets p LEFT JOIN misskey_profile_assets a ON a.account_id=p.account_id AND a.kind=p.kind
            WHERE (a.media_id,a.file_id,a.source_url) IS DISTINCT FROM (p.media_id,p.file_id,p.source_url)) THEN
       RAISE EXCEPTION 'Profile asset identities differ from the original local accounts';
    END IF;
END $$;
