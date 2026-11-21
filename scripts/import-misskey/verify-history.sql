DO $$
BEGIN
    IF EXISTS (
        SELECT FROM mk_note_map m JOIN mk.note n ON n.id=m.old
        LEFT JOIN note_history h ON h.note_id=m.id
        WHERE h.title IS DISTINCT FROM n.name
    ) OR EXISTS (
        SELECT FROM mk_note_map m JOIN mk.note n ON n.id=m.old
        LEFT JOIN mk.poll src ON src."noteId"=n.id
        LEFT JOIN note_polls dest ON dest.note_id=m.id
        WHERE n."hasPoll" IS DISTINCT FROM (dest.note_id IS NOT NULL) OR
          (n."hasPoll" AND (dest.choices,dest.votes,dest.multiple,dest.expires_at)
            IS DISTINCT FROM (src.choices::text[],src.votes,src.multiple,src."expiresAt"))
    ) OR EXISTS (
        SELECT FROM mk.poll_vote v JOIN mk_note_map m ON m.old=v."noteId" JOIN note_polls p ON p.note_id=m.id
        LEFT JOIN mk_user_map u ON u.old=v."userId" LEFT JOIN note_poll_votes b ON b.source_id=v.id
        WHERE u.id IS NULL OR v.choice NOT BETWEEN 0 AND cardinality(p.choices)-1
          OR (b.note_id,b.account_id,b.choice) IS DISTINCT FROM (m.id,u.id,v.choice)
    ) OR EXISTS (
        SELECT FROM mk_private_reply r JOIN mk_note_map m ON m.old=r.old JOIN notes n ON n.id=m.id
        LEFT JOIN note_history h ON h.note_id=n.id
        WHERE r.known AND (n.visibility<>'specified' OR h.source_visibility IS NULL OR EXISTS (
            SELECT FROM misskey_note_recipients dest JOIN mk_user_map u ON u.id=dest.account_id
            WHERE dest.note_id=n.id AND u.old<>r.parent_author AND u.old<>ALL(r.parent_recipients)
        ) OR EXISTS (
            SELECT FROM unnest(r.parent_recipients || ARRAY[r.parent_author]) allowed(old)
            JOIN mk_user_map u ON u.old=allowed.old WHERE NOT EXISTS (
                SELECT FROM misskey_note_recipients dest WHERE dest.note_id=n.id AND dest.account_id=u.id)
        ))
    ) THEN
        RAISE EXCEPTION 'Misskey historical title, poll, ballot or restricted reply audience differs';
    END IF;
END $$;
