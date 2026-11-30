WITH candidates AS (
    SELECT follower_id AS account_id, true AS follows, false AS explicit
    FROM follows WHERE followee_id = $1
    UNION ALL
    SELECT account_id, false, true FROM note_mentions WHERE note_id = $3
    UNION ALL
    SELECT unnest(reply_recipient_ids) AS account_id, false, true FROM notes WHERE id = $3
    UNION ALL
    SELECT author_id, false, true FROM notes WHERE id = $4
      AND (SELECT reply_recipient_ids IS NULL FROM notes WHERE id = $3)
), targets AS (
    SELECT account_id, bool_or(explicit) AS explicit FROM candidates
    GROUP BY account_id HAVING $5 <> 'followers' OR bool_or(follows)
)
SELECT t.account_id, f.inbox_uri, f.actor_uri, t.explicit, f.shared_inbox_uri, sent.inbox_uri AS previous_inbox
FROM targets t
JOIN accounts a ON a.id = t.account_id
JOIN federation_actors f ON f.account_id = t.account_id
LEFT JOIN federation_object_recipients sent ON sent.note_id = $3 AND sent.account_id = t.account_id
WHERE a.host IS NOT NULL AND NOT a.is_suspended AND federation_contact_allowed(a.host, true)
  AND NOT EXISTS (SELECT FROM blocks WHERE (blocker_id, blocked_id) IN ((a.id, $2), ($2, a.id)))
