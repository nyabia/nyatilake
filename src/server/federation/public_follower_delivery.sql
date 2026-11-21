SELECT EXISTS (
    SELECT FROM notes n
    JOIN accounts sender ON sender.id = n.author_id
    JOIN federation_object_recipients r ON r.note_id = n.id AND r.inbox_uri = $2
    JOIN accounts peer ON peer.id = r.account_id
    JOIN federation_actors f ON f.account_id = peer.id
    JOIN follows ON follows.follower_id = peer.id AND follows.followee_id = n.audience_id
    WHERE n.id = $3 AND n.author_id = $1 AND n.visibility = 'public' AND n.deleted_at IS NULL
      AND sender.host IS NULL AND NOT sender.is_suspended AND NOT peer.is_suspended
      AND ($2 = f.inbox_uri OR $2 = f.shared_inbox_uri)
      AND federation_contact_allowed(peer.host, true)
      AND NOT EXISTS (SELECT FROM blocks WHERE (blocker_id, blocked_id) IN (($1, peer.id), (peer.id, $1)))
) AS allowed
