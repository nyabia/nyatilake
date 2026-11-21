WITH original AS (
    SELECT id, author_id, visibility, reply_to, created_at FROM notes
    WHERE id = $1 AND misskey_id IS NOT NULL
), recipients(account_id) AS (
    SELECT mr.account_id FROM original n JOIN misskey_note_recipients mr ON mr.note_id = n.id
    UNION
    SELECT f.follower_id FROM original n JOIN follows f ON f.followee_id = n.author_id
    WHERE n.visibility IN ('public','home','followers') AND f.created_at < n.created_at
    UNION
    SELECT m.account_id FROM original n JOIN note_mentions m ON m.note_id = n.id
    WHERE n.visibility IN ('public','home')
    UNION
    SELECT p.author_id FROM original n JOIN notes p ON p.id = n.reply_to
    WHERE n.visibility IN ('public','home')
    UNION
    SELECT r.account_id FROM original n JOIN reactions r ON r.note_id = n.id
    WHERE n.visibility IN ('public','home')
    UNION
    SELECT p.author_id FROM original n JOIN notes p ON p.reply_to = n.id
    WHERE n.visibility IN ('public','home')
)
INSERT INTO federation_object_recipients(note_id, account_id, inbox_uri)
SELECT $1, f.account_id, f.inbox_uri FROM recipients r
JOIN federation_actors f ON f.account_id = r.account_id
JOIN accounts a ON a.id = f.account_id AND a.host IS NOT NULL
WHERE federation_contact_allowed(a.host,true)
ON CONFLICT (note_id, account_id) DO NOTHING;
