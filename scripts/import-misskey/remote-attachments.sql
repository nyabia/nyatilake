SELECT current_setting('max_parallel_workers_per_gather') AS mk_attachment_workers \gset
SET LOCAL max_parallel_workers_per_gather=0;

CREATE TEMP TABLE mk_linked_attachments ON COMMIT DROP AS
SELECT a.note_id,a.position,a.media_id,f.source_uri,f.media_type,coalesce(f.alt,'') AS alt,f.sensitive,
       CASE
       WHEN f.owner_id IS DISTINCT FROM n.author_id OR f.old_owner IS NULL
          OR o.actor_id IS DISTINCT FROM n.author_id OR actor.actor_uri IS NULL
          OR o.object_uri !~* '^https://' OR actor.actor_uri !~* '^https://'
          OR regexp_replace(lower(split_part(o.object_uri,'/',3)),':443$','')<>regexp_replace(lower(split_part(actor.actor_uri,'/',3)),':443$','')
          OR f.source_uri IS NULL OR f.source_uri IS DISTINCT FROM f.original_url THEN 'unverified_source'
       WHEN f.sensitive IS NULL OR a.position NOT BETWEEN 1 AND 32767 THEN 'unverified_metadata'
       WHEN f.media_type IS NULL OR f.media_type NOT IN (
           'image/jpeg','image/webp','image/png','image/apng','image/gif',
           'audio/ogg','audio/opus','audio/mpeg','audio/mp3','application/ogg',
           'video/webm','video/mp4','video/x-m4v','video/quicktime','video/x-matroska','video/matroska','application/x-matroska'
       ) THEN 'unsupported_mime'
       WHEN length(f.source_uri)>2048 OR f.source_uri ~ '[[:space:][:cntrl:]#]' OR strpos(f.source_uri,chr(92))>0
          OR f.source_uri !~* '^https://([a-z0-9]([a-z0-9-]*[a-z0-9])?[.])+[a-z][a-z0-9-]*[a-z0-9](:443)?([/?]|$)'
          OR regexp_replace(lower(split_part(f.source_uri,'/',3)),':443$','') =
             regexp_replace(lower(split_part(current_setting('nyatilake.import_origin'),'/',3)),':443$','')
          OR EXISTS(SELECT FROM misskey_media_origin origin WHERE starts_with(f.source_uri,origin.base_url || '/'))
          THEN 'unsupported_url'
       WHEN installed.id IS NOT NULL THEN 'restored_file'
       WHEN prior.id IS NOT NULL AND (prior.id<>a.media_id OR prior.source_url IS NULL OR prior.imported_sensitive IS NULL)
          THEN 'existing_remote_record'
       ELSE 'proxy' END AS disposition
FROM misskey_note_attachments a JOIN misskey_media_files f ON f.old_id=a.file_id AND f.linked
JOIN notes n ON n.id=a.note_id AND n.misskey_id IS NOT NULL AND n.deleted_at IS NULL
JOIN accounts author ON author.id=n.author_id AND author.host IS NOT NULL
LEFT JOIN federation_objects o ON o.note_id=n.id
LEFT JOIN federation_actors actor ON actor.account_id=n.author_id
LEFT JOIN media installed ON installed.id=a.media_id
LEFT JOIN remote_attachments prior ON prior.note_id=a.note_id AND prior.position=a.position;
ANALYZE mk_linked_attachments;

INSERT INTO remote_attachments(id,note_id,position,source_url,declared_mime,alt,imported_sensitive)
SELECT media_id,note_id,position,source_uri,media_type,alt,sensitive
FROM mk_linked_attachments WHERE disposition='proxy'
ON CONFLICT DO NOTHING;

DO $$
BEGIN
    IF EXISTS (SELECT FROM mk_linked_attachments m LEFT JOIN remote_attachments r ON r.id=m.media_id
        WHERE m.disposition='proxy' AND (r.note_id,r.position,r.source_url,r.declared_mime,r.alt,r.imported_sensitive)
              IS DISTINCT FROM (m.note_id,m.position,m.source_uri,m.media_type,m.alt,m.sensitive)) THEN
        RAISE EXCEPTION 'Imported remote attachment identity or source metadata differs';
    END IF;
END $$;
SELECT disposition,count(*) AS attachment_references FROM mk_linked_attachments GROUP BY disposition ORDER BY disposition;

SELECT set_config('max_parallel_workers_per_gather', :'mk_attachment_workers', true) AS mk_attachment_workers \gset
\unset mk_attachment_workers
