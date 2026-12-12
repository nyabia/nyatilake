CREATE FUNCTION federation_reply_uri(object jsonb) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
SELECT CASE jsonb_typeof(object->'inReplyTo')
    WHEN 'string' THEN object->>'inReplyTo'
    WHEN 'object' THEN CASE WHEN jsonb_typeof(object#>'{inReplyTo,id}')='string' THEN object#>>'{inReplyTo,id}' END
END;
$$;

CREATE FUNCTION federation_note_web_url(object jsonb) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
SELECT url FROM (SELECT CASE jsonb_typeof(object->'url')
    WHEN 'string' THEN object->>'url'
    WHEN 'object' THEN CASE WHEN jsonb_typeof(object#>'{url,href}')='string' THEN object#>>'{url,href}' END
END AS url) candidate WHERE octet_length(url)<=2048;
$$;
CREATE INDEX federation_objects_web_url_idx ON federation_objects (federation_note_web_url(raw_json))
WHERE federation_note_web_url(raw_json) IS NOT NULL;

CREATE FUNCTION federation_reply_member(parent notes, viewer text) RETURNS boolean
LANGUAGE sql STABLE AS $$
SELECT ($1).visibility IN ('public','home') OR ($1).author_id=viewer
    OR (($1).visibility IN ('specified','followers') AND EXISTS (
        SELECT FROM misskey_note_recipients r WHERE r.note_id=($1).id AND r.account_id=viewer
    ))
    OR (($1).visibility='followers' AND (($1).audience_id=viewer OR EXISTS (
        SELECT FROM follows f WHERE f.follower_id=viewer AND f.followee_id=($1).audience_id
    )));
$$;

CREATE FUNCTION federation_reply_audience_allows(parent_id text, child_visibility text, recipients text[])
RETURNS boolean LANGUAGE sql STABLE AS $$
SELECT EXISTS (
    SELECT FROM notes parent WHERE parent.id=parent_id AND (
        parent.visibility IN ('public','home')
        OR (parent.visibility='followers' AND child_visibility='followers')
        OR (parent.visibility IN ('specified','followers') AND child_visibility='specified' AND NOT EXISTS (
            SELECT FROM unnest(recipients) AS recipient(id)
            WHERE NOT federation_reply_member(parent, recipient.id) OR EXISTS (
                SELECT FROM blocks b WHERE (b.blocker_id,b.blocked_id) IN (
                    (parent.author_id,recipient.id),(recipient.id,parent.author_id)
                )
            )
        ))
    )
);
$$;

DROP FUNCTION attach_public_federation_replies(text,text);
CREATE FUNCTION attach_federation_replies(parent_uri text, parent_id text)
RETURNS TABLE(id text, version bigint) LANGUAGE sql AS $$
WITH RECURSIVE waiting AS MATERIALIZED (
    SELECT p.note_id FROM federation_pending_replies p WHERE p.parent_uri=$1
), ancestors(id) AS (
    SELECT $2 WHERE EXISTS (SELECT FROM waiting)
    UNION
    SELECT n.reply_to FROM notes n JOIN ancestors a ON n.id=a.id WHERE n.reply_to IS NOT NULL
), attached AS (
    UPDATE notes child SET reply_to=parent.id, version=child.version+1
    FROM waiting w, notes parent, accounts author, accounts replier
    WHERE child.id=w.note_id AND child.reply_to IS NULL AND child.deleted_at IS NULL
        AND parent.id=$2 AND parent.deleted_at IS NULL AND NOT parent.pure_renote
        AND author.id=parent.author_id AND NOT author.is_suspended AND NOT federation_has_rule(author.host,'blocked')
        AND replier.id=child.author_id AND NOT replier.is_suspended AND NOT federation_has_rule(replier.host,'blocked')
        AND NOT EXISTS (SELECT FROM ancestors WHERE ancestors.id=child.id)
        AND NOT EXISTS (SELECT FROM blocks WHERE (blocker_id,blocked_id) IN
            ((parent.author_id,child.author_id),(child.author_id,parent.author_id)))
        AND federation_reply_member(parent, child.author_id)
        AND federation_reply_audience_allows(parent.id, child.visibility, ARRAY(
            SELECT r.account_id FROM misskey_note_recipients r
            WHERE child.visibility='specified' AND r.note_id=child.id
        ))
    RETURNING child.id, child.version
), cleared AS (
    DELETE FROM federation_pending_replies p USING attached WHERE p.note_id=attached.id
)
SELECT attached.id, attached.version FROM attached;
$$;

-- Revisit previously discarded late edges and embedded references from retained objects.
INSERT INTO federation_pending_replies(note_id,parent_uri)
SELECT n.id, parent.object_uri
FROM federation_objects child JOIN notes n ON n.id=child.note_id
JOIN federation_objects parent ON parent.object_uri=federation_reply_uri(child.raw_json)
WHERE n.reply_to IS NULL AND n.deleted_at IS NULL AND child.note_id<>parent.note_id
    AND octet_length(parent.object_uri)<=2048
ON CONFLICT DO NOTHING;

DO $$
DECLARE parent record;
BEGIN
    -- Each statement sees links created by the previous one for cycle detection.
    FOR parent IN SELECT DISTINCT p.parent_uri, o.note_id
        FROM federation_pending_replies p JOIN federation_objects o ON o.object_uri=p.parent_uri
        ORDER BY p.parent_uri
    LOOP
        PERFORM attach_federation_replies(parent.parent_uri, parent.note_id);
    END LOOP;
END;
$$;
