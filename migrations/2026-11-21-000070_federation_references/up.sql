ALTER TABLE notes ADD COLUMN reference_only boolean NOT NULL DEFAULT false;
CREATE TABLE federation_pending_replies (
    note_id text PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
    parent_uri text NOT NULL
);
CREATE INDEX federation_pending_replies_parent_idx ON federation_pending_replies(parent_uri);
INSERT INTO federation_pending_replies(note_id,parent_uri)
SELECT n.id, o.raw_json->>'inReplyTo'
FROM federation_objects o JOIN notes n ON n.id=o.note_id
WHERE n.reply_to IS NULL AND n.deleted_at IS NULL
    AND jsonb_typeof(o.raw_json->'inReplyTo')='string'
    AND octet_length(o.raw_json->>'inReplyTo') BETWEEN 1 AND 2048
    AND o.raw_json->>'inReplyTo'<>o.object_uri;

CREATE FUNCTION attach_public_federation_replies(text,text) RETURNS TABLE(id text, version bigint) LANGUAGE sql AS $$
WITH RECURSIVE waiting AS (
    DELETE FROM federation_pending_replies WHERE parent_uri=$1 RETURNING note_id
), ancestors(id) AS (
    SELECT $2::text WHERE EXISTS (SELECT FROM waiting)
    UNION
    SELECT n.reply_to FROM notes n JOIN ancestors a ON n.id=a.id WHERE n.reply_to IS NOT NULL
)
UPDATE notes child SET reply_to=parent.id, version=child.version+1
FROM waiting w, notes parent, accounts author, accounts replier
WHERE child.id=w.note_id AND child.reply_to IS NULL AND child.deleted_at IS NULL
    AND parent.id=$2 AND parent.visibility='public' AND parent.deleted_at IS NULL AND NOT parent.pure_renote
    AND author.id=parent.author_id AND NOT author.is_suspended AND NOT federation_has_rule(author.host,'blocked')
    AND replier.id=child.author_id AND NOT replier.is_suspended AND NOT federation_has_rule(replier.host,'blocked')
    AND NOT EXISTS (SELECT FROM ancestors WHERE ancestors.id=child.id)
    AND NOT EXISTS (SELECT FROM blocks WHERE (blocker_id,blocked_id) IN
        ((parent.author_id,child.author_id),(child.author_id,parent.author_id)))
RETURNING child.id, child.version;
$$;
SELECT attached.id FROM (
    SELECT DISTINCT p.parent_uri, o.note_id
    FROM federation_pending_replies p JOIN federation_objects o ON o.object_uri=p.parent_uri
) known CROSS JOIN LATERAL attach_public_federation_replies(known.parent_uri,known.note_id) attached;
