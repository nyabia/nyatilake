CREATE TABLE federation_parent_lookup_pace (
    singleton boolean PRIMARY KEY CHECK (singleton),
    next_claim_at timestamptz NOT NULL DEFAULT now()
);
INSERT INTO federation_parent_lookup_pace(singleton) VALUES (true);

-- Keep the URI's retry/cooldown state even if the representative child goes away.
CREATE TABLE federation_parent_lookups (
    parent_uri text PRIMARY KEY CHECK (octet_length(parent_uri) BETWEEN 1 AND 2048),
    child_id text NOT NULL,
    attempt_count integer NOT NULL DEFAULT 0 CHECK (attempt_count BETWEEN 0 AND 3),
    next_attempt_at timestamptz DEFAULT now(),
    lease_until timestamptz,
    expires_at timestamptz NOT NULL DEFAULT now() + interval '1 hour'
);
CREATE INDEX federation_parent_lookups_ready_idx
    ON federation_parent_lookups(next_attempt_at, parent_uri) WHERE next_attempt_at IS NOT NULL;
CREATE INDEX federation_parent_lookups_expiry_idx ON federation_parent_lookups(expires_at);

-- Legacy reference_only has no import kind. Seed only independent evidence of interest,
-- not every earlier parent-only fetch. The worker still validates each candidate before GET.
INSERT INTO federation_parent_lookups(parent_uri, child_id)
SELECT DISTINCT ON (p.parent_uri) p.parent_uri, n.id
FROM federation_pending_replies p
JOIN notes n ON n.id = p.note_id
JOIN federation_objects o ON o.note_id = n.id AND o.actor_id = n.author_id
JOIN accounts a ON a.id = n.author_id
JOIN federation_actors actor ON actor.account_id = a.id
LEFT JOIN (
    SELECT DISTINCT renote_of AS note_id FROM notes
    WHERE renote_of IS NOT NULL AND deleted_at IS NULL AND NOT reference_only
) renote ON renote.note_id = n.id
WHERE n.reference_only AND NOT n.local_author AND NOT n.pure_renote AND n.visibility = 'public'
    AND n.deleted_at IS NULL AND n.reply_to IS NULL
    AND a.host IS NOT NULL AND NOT a.is_suspended AND NOT federation_has_rule(a.host, 'blocked')
    AND o.raw_json->'id' = to_jsonb(o.object_uri)
    AND o.raw_json->'attributedTo' = to_jsonb(actor.actor_uri)
    AND o.raw_json->>'type' IN ('Note', 'Question')
    AND (o.raw_json->'to' = '"https://www.w3.org/ns/activitystreams#Public"'::jsonb
        OR o.raw_json->'to' @> '["https://www.w3.org/ns/activitystreams#Public"]'::jsonb)
    AND coalesce(o.raw_json->'bto', '[]'::jsonb) = '[]'::jsonb
    AND coalesce(o.raw_json->'bcc', '[]'::jsonb) = '[]'::jsonb
    AND p.parent_uri = federation_reply_uri(o.raw_json) AND p.parent_uri <> o.object_uri
    AND (jsonb_typeof(o.raw_json->'inReplyTo') = 'string' OR (
        (o.raw_json#>'{inReplyTo,to}' = '"https://www.w3.org/ns/activitystreams#Public"'::jsonb
            OR o.raw_json#>'{inReplyTo,to}' @> '["https://www.w3.org/ns/activitystreams#Public"]'::jsonb)
        AND coalesce(o.raw_json#>'{inReplyTo,bto}', '[]'::jsonb) = '[]'::jsonb
        AND coalesce(o.raw_json#>'{inReplyTo,bcc}', '[]'::jsonb) = '[]'::jsonb
    ))
    AND octet_length(p.parent_uri) BETWEEN 1 AND 2048
    AND p.parent_uri ~ '^https?://[^/?#@[:space:]]+([/?][^#[:space:]]*)?$'
    AND NOT EXISTS (SELECT FROM federation_objects parent WHERE parent.object_uri = p.parent_uri)
    AND (renote.note_id IS NOT NULL
        OR EXISTS (SELECT FROM reactions r WHERE r.note_id = n.id)
        OR EXISTS (SELECT FROM profile_pins pin WHERE pin.note_id = n.id))
ORDER BY p.parent_uri, n.id
LIMIT 256;
