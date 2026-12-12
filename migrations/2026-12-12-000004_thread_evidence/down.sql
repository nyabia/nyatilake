DROP FUNCTION attach_federation_replies(text,text);
DROP FUNCTION federation_reply_audience_allows(text,text,text[]);
DROP FUNCTION federation_reply_member(notes,text);
DROP INDEX federation_objects_web_url_idx;
DROP FUNCTION federation_note_web_url(jsonb);
DROP FUNCTION federation_reply_uri(jsonb);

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
