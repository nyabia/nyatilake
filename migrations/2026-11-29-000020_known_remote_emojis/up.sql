-- Retained observations of remote emoji, one row per (host, name, source).
-- Capture triggers below project legacy assets, reaction icons, and stored
-- ActivityPub Emoji tags into this table, so listing never scans JSON and
-- every lookup is a primary-key or (host, name) index probe. A row exists
-- only while its source is eligible: note tags require an undeleted note
-- on a non-suspended host, actor tags require a non-suspended host, and
-- legacy/reaction rows are retained as stored. Note visibility is NOT a
-- filter: an Emoji tag names an emoji the remote server serves, and the
-- catalog never exposes the note, author, or audience. Preview bytes are
-- fetched into the restricted cache, so a restricted note's icon never
-- reaches an anonymous browser.
CREATE TABLE known_remote_emoji_sources (
    host text NOT NULL,
    name text NOT NULL,
    icon_url text NOT NULL,
    account_id text,
    category text,
    aliases text[] NOT NULL DEFAULT '{}',
    license text,
    sensitive boolean NOT NULL DEFAULT false,
    local_only boolean NOT NULL DEFAULT false,
    allowed_roles text[] NOT NULL DEFAULT '{}',
    source_rank smallint NOT NULL CHECK (source_rank BETWEEN 0 AND 3),
    source_id text NOT NULL,
    PRIMARY KEY (host, name, source_rank, source_id),
    CHECK (length(host) BETWEEN 1 AND 300),
    CHECK (name ~ '^[A-Za-z0-9_]{1,100}$')
);

-- Per-source deletion and per-account withdrawal are index probes, not scans.
CREATE INDEX known_remote_emoji_sources_source ON known_remote_emoji_sources (source_rank, source_id);
CREATE INDEX known_remote_emoji_sources_account ON known_remote_emoji_sources (account_id)
    WHERE account_id IS NOT NULL;

-- Canonical page rows, grouped by (host, name). The lowest-ranked retained
-- source wins, then the newest source id; a source change refreshes its pair.
-- `alias_text` is a lowercased joined copy so alias search stays a typed
-- Diesel predicate rather than a raw SQL array unnest.
CREATE TABLE known_remote_emojis (
    page_key text PRIMARY KEY,
    host text NOT NULL,
    name text NOT NULL,
    icon_url text NOT NULL,
    category text,
    alias_text text NOT NULL DEFAULT '',
    aliases text[] NOT NULL DEFAULT '{}',
    license text,
    sensitive boolean NOT NULL DEFAULT false,
    local_only boolean NOT NULL DEFAULT false,
    allowed_roles text[] NOT NULL DEFAULT '{}',
    source_rank smallint NOT NULL,
    source_id text NOT NULL,
    CHECK (page_key = host || '/' || name)
);

CREATE INDEX known_remote_emojis_host_name ON known_remote_emojis (host, name);

-- Every canonical write takes one advisory lock per host, so refreshes,
-- bulk host rebuilds, and account withdrawals serialize without deadlock.
CREATE OR REPLACE FUNCTION lock_known_remote_host(candidate_host text) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF candidate_host IS NOT NULL THEN
        PERFORM pg_advisory_xact_lock(hashtext('known-remote:' || lower(candidate_host)));
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION refresh_known_remote_emoji(candidate_host text, candidate_name text) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF candidate_host IS NULL OR candidate_name IS NULL THEN
        RETURN;
    END IF;
    PERFORM lock_known_remote_host(candidate_host);
    DELETE FROM known_remote_emojis
    WHERE page_key = lower(candidate_host) || '/' || candidate_name;

    INSERT INTO known_remote_emojis AS k (
        page_key, host, name, icon_url, category, alias_text, aliases, license,
        sensitive, local_only, allowed_roles, source_rank, source_id
    )
    SELECT lower(host) || '/' || name, host, name, icon_url, category,
        lower(array_to_string(aliases, ' ')), aliases, license,
        sensitive, local_only, allowed_roles, source_rank, source_id
    FROM known_remote_emoji_sources
    WHERE host = lower(candidate_host) AND name = candidate_name
    ORDER BY source_rank, source_id DESC
    LIMIT 1
    ON CONFLICT (page_key) DO UPDATE SET
        host = excluded.host, name = excluded.name, icon_url = excluded.icon_url,
        category = excluded.category, alias_text = excluded.alias_text,
        aliases = excluded.aliases, license = excluded.license,
        sensitive = excluded.sensitive, local_only = excluded.local_only,
        allowed_roles = excluded.allowed_roles, source_rank = excluded.source_rank,
        source_id = excluded.source_id;
END;
$$;

CREATE OR REPLACE FUNCTION refresh_known_remote_emoji_names(candidate_host text, candidate_names text[]) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    candidate_name text;
BEGIN
    IF candidate_host IS NULL OR candidate_names IS NULL THEN
        RETURN;
    END IF;
    -- Sorted so concurrent triggers lock page rows in the same order.
    FOR candidate_name IN SELECT DISTINCT unnest(candidate_names) ORDER BY 1 LOOP
        IF candidate_name ~ '^[A-Za-z0-9_]{1,100}$' THEN
            PERFORM refresh_known_remote_emoji(candidate_host, candidate_name);
        END IF;
    END LOOP;
END;
$$;

-- Set-based rebuild of every canonical row for one host from retained
-- sources. Used by account withdrawals and host changes.
CREATE OR REPLACE FUNCTION rebuild_host_known_remote_emoji(candidate_host text) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF candidate_host IS NULL THEN
        RETURN;
    END IF;
    PERFORM lock_known_remote_host(candidate_host);
    DELETE FROM known_remote_emojis WHERE host = lower(candidate_host);
    INSERT INTO known_remote_emojis AS k (
        page_key, host, name, icon_url, category, alias_text, aliases, license,
        sensitive, local_only, allowed_roles, source_rank, source_id
    )
    SELECT DISTINCT ON (host || '/' || name)
        host || '/' || name, host, name, icon_url, category,
        lower(array_to_string(aliases, ' ')), aliases, license,
        sensitive, local_only, allowed_roles, source_rank, source_id
    FROM known_remote_emoji_sources
    WHERE host = lower(candidate_host)
    ORDER BY host || '/' || name, source_rank, source_id DESC
    ON CONFLICT (page_key) DO NOTHING;
END;
$$;

-- Note tags: recapture one note after a scope, deletion, author, or object
-- change. The old host is read from retained sources before deletion.
CREATE OR REPLACE FUNCTION capture_note_emoji_sources_for(note text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    old_host text;
    old_names text[];
    new_host text;
    new_account text;
    new_names text[];
BEGIN
    SELECT max(host), coalesce(array_agg(DISTINCT name), '{}'::text[])
    INTO old_host, old_names
    FROM known_remote_emoji_sources
    WHERE source_rank = 2
        AND source_id IN (SELECT object_uri FROM federation_objects WHERE note_id = note);

    SELECT a.host, a.id INTO new_host, new_account
    FROM notes n
    JOIN accounts a ON a.id = n.author_id
    WHERE n.id = note
        AND n.deleted_at IS NULL
        AND a.host IS NOT NULL
        AND NOT a.is_suspended;

    IF old_host IS NOT NULL AND new_host IS NOT NULL AND lower(old_host) <> lower(new_host) THEN
        IF lower(old_host) < lower(new_host) THEN
            PERFORM lock_known_remote_host(old_host);
            PERFORM lock_known_remote_host(new_host);
        ELSE
            PERFORM lock_known_remote_host(new_host);
            PERFORM lock_known_remote_host(old_host);
        END IF;
    ELSIF old_host IS NOT NULL THEN
        PERFORM lock_known_remote_host(old_host);
    ELSIF new_host IS NOT NULL THEN
        PERFORM lock_known_remote_host(new_host);
    END IF;

    DELETE FROM known_remote_emoji_sources
    WHERE source_rank = 2
        AND source_id IN (SELECT object_uri FROM federation_objects WHERE note_id = note);

    IF new_host IS NOT NULL THEN
        -- One row per shortcode: duplicate tags for a name resolve to the
        -- first declaration, so ON CONFLICT never affects a row twice.
        INSERT INTO known_remote_emoji_sources AS s
            (host, name, icon_url, account_id, source_rank, source_id)
        SELECT DISTINCT ON (trim(both ':' from t.item->>'name'))
            lower(new_host), trim(both ':' from t.item->>'name'),
            t.item->'icon'->>'url', new_account, 2::smallint, o.object_uri
        FROM federation_objects o
        CROSS JOIN LATERAL (
            SELECT item, ordinal
            FROM jsonb_array_elements(CASE jsonb_typeof(o.raw_json->'tag')
                    WHEN 'array' THEN o.raw_json->'tag'
                    WHEN 'object' THEN jsonb_build_array(o.raw_json->'tag')
                    ELSE '[]'::jsonb END) WITH ORDINALITY AS t(item, ordinal)
            WHERE ordinal <= 256
                AND item->>'type' = 'Emoji'
                AND item->'icon'->>'type' = 'Image'
        ) t
        WHERE o.note_id = note
            AND trim(both ':' from t.item->>'name') ~ '^[A-Za-z0-9_]{1,100}$'
            AND t.item->'icon'->>'url' ~ '^https?://[^/?#[:space:]]+'
        ORDER BY trim(both ':' from t.item->>'name'), t.ordinal
        ON CONFLICT (host, name, source_rank, source_id) DO UPDATE
            SET icon_url = excluded.icon_url, account_id = excluded.account_id;

        SELECT coalesce(array_agg(DISTINCT name), '{}'::text[]) INTO new_names
        FROM known_remote_emoji_sources
        WHERE source_rank = 2
            AND source_id IN (SELECT object_uri FROM federation_objects WHERE note_id = note)
            AND host = lower(new_host);
    END IF;

    PERFORM refresh_known_remote_emoji_names(old_host, old_names);
    PERFORM refresh_known_remote_emoji_names(new_host, new_names);
END;
$$;

CREATE OR REPLACE FUNCTION remove_object_emoji_sources(object_uri text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    old_host text;
    old_names text[];
BEGIN
    SELECT max(host), coalesce(array_agg(DISTINCT name), '{}'::text[])
    INTO old_host, old_names
    FROM known_remote_emoji_sources
    WHERE source_rank = 2 AND source_id = object_uri;
    IF old_host IS NULL THEN
        RETURN;
    END IF;
    PERFORM lock_known_remote_host(old_host);
    DELETE FROM known_remote_emoji_sources WHERE source_rank = 2 AND source_id = object_uri;
    PERFORM refresh_known_remote_emoji_names(old_host, old_names);
END;
$$;

-- Actor profile tags: recapture one actor. Old host is read from sources.
CREATE OR REPLACE FUNCTION capture_actor_emoji_sources_for(account text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    old_host text;
    old_names text[];
    new_host text;
    new_names text[];
BEGIN
    SELECT max(host), coalesce(array_agg(DISTINCT name), '{}'::text[])
    INTO old_host, old_names
    FROM known_remote_emoji_sources
    WHERE source_rank = 3 AND account_id = account;

    SELECT host INTO new_host
    FROM accounts
    WHERE id = account AND host IS NOT NULL AND NOT is_suspended;

    IF old_host IS NOT NULL AND new_host IS NOT NULL AND lower(old_host) <> lower(new_host) THEN
        IF lower(old_host) < lower(new_host) THEN
            PERFORM lock_known_remote_host(old_host);
            PERFORM lock_known_remote_host(new_host);
        ELSE
            PERFORM lock_known_remote_host(new_host);
            PERFORM lock_known_remote_host(old_host);
        END IF;
    ELSIF old_host IS NOT NULL THEN
        PERFORM lock_known_remote_host(old_host);
    ELSIF new_host IS NOT NULL THEN
        PERFORM lock_known_remote_host(new_host);
    END IF;

    DELETE FROM known_remote_emoji_sources WHERE source_rank = 3 AND account_id = account;

    IF new_host IS NOT NULL THEN
        INSERT INTO known_remote_emoji_sources AS s
            (host, name, icon_url, account_id, source_rank, source_id)
        SELECT DISTINCT ON (trim(both ':' from t.item->>'name'))
            lower(new_host), trim(both ':' from t.item->>'name'),
            t.item->'icon'->>'url', account, 3::smallint, fa.actor_uri
        FROM federation_actors fa
        CROSS JOIN LATERAL (
            SELECT item, ordinal
            FROM jsonb_array_elements(CASE jsonb_typeof(fa.raw_json->'tag')
                    WHEN 'array' THEN fa.raw_json->'tag'
                    WHEN 'object' THEN jsonb_build_array(fa.raw_json->'tag')
                    ELSE '[]'::jsonb END) WITH ORDINALITY AS t(item, ordinal)
            WHERE ordinal <= 256
                AND item->>'type' = 'Emoji'
                AND item->'icon'->>'type' = 'Image'
        ) t
        WHERE fa.account_id = account
            AND trim(both ':' from t.item->>'name') ~ '^[A-Za-z0-9_]{1,100}$'
            AND t.item->'icon'->>'url' ~ '^https?://[^/?#[:space:]]+'
        ORDER BY trim(both ':' from t.item->>'name'), t.ordinal
        ON CONFLICT (host, name, source_rank, source_id) DO UPDATE
            SET icon_url = excluded.icon_url, account_id = excluded.account_id;

        SELECT coalesce(array_agg(DISTINCT name), '{}'::text[]) INTO new_names
        FROM known_remote_emoji_sources
        WHERE source_rank = 3 AND account_id = account AND host = lower(new_host);
    END IF;

    PERFORM refresh_known_remote_emoji_names(old_host, old_names);
    PERFORM refresh_known_remote_emoji_names(new_host, new_names);
END;
$$;

CREATE OR REPLACE FUNCTION remove_actor_emoji_sources(account text) RETURNS void
LANGUAGE plpgsql AS $$
DECLARE
    old_host text;
    old_names text[];
BEGIN
    SELECT max(host), coalesce(array_agg(DISTINCT name), '{}'::text[])
    INTO old_host, old_names
    FROM known_remote_emoji_sources
    WHERE source_rank = 3 AND account_id = account;
    IF old_host IS NULL THEN
        RETURN;
    END IF;
    PERFORM lock_known_remote_host(old_host);
    DELETE FROM known_remote_emoji_sources WHERE source_rank = 3 AND account_id = account;
    PERFORM refresh_known_remote_emoji_names(old_host, old_names);
END;
$$;

-- Account suspension or host change: withdraw every retained source for the
-- account (actor tags and note tags), optionally recapture, and rebuild the
-- affected hosts' canonical rows.
CREATE OR REPLACE FUNCTION rebuild_account_emoji_sources(
    account text,
    old_host text,
    new_host text,
    suspended boolean
) RETURNS void
LANGUAGE plpgsql AS $$
BEGIN
    IF old_host IS NOT NULL AND new_host IS NOT NULL AND lower(old_host) <> lower(new_host) THEN
        IF lower(old_host) < lower(new_host) THEN
            PERFORM lock_known_remote_host(old_host);
            PERFORM lock_known_remote_host(new_host);
        ELSE
            PERFORM lock_known_remote_host(new_host);
            PERFORM lock_known_remote_host(old_host);
        END IF;
    ELSIF old_host IS NOT NULL THEN
        PERFORM lock_known_remote_host(old_host);
    ELSIF new_host IS NOT NULL THEN
        PERFORM lock_known_remote_host(new_host);
    END IF;

    DELETE FROM known_remote_emoji_sources WHERE account_id = account;

    IF NOT suspended AND new_host IS NOT NULL THEN
        INSERT INTO known_remote_emoji_sources AS s
            (host, name, icon_url, account_id, source_rank, source_id)
        SELECT DISTINCT ON (fa.actor_uri, trim(both ':' from t.item->>'name'))
            lower(new_host), trim(both ':' from t.item->>'name'),
            t.item->'icon'->>'url', account, 3::smallint, fa.actor_uri
        FROM federation_actors fa
        CROSS JOIN LATERAL (
            SELECT item, ordinal
            FROM jsonb_array_elements(CASE jsonb_typeof(fa.raw_json->'tag')
                    WHEN 'array' THEN fa.raw_json->'tag'
                    WHEN 'object' THEN jsonb_build_array(fa.raw_json->'tag')
                    ELSE '[]'::jsonb END) WITH ORDINALITY AS t(item, ordinal)
            WHERE ordinal <= 256
                AND item->>'type' = 'Emoji'
                AND item->'icon'->>'type' = 'Image'
        ) t
        WHERE fa.account_id = account
            AND trim(both ':' from t.item->>'name') ~ '^[A-Za-z0-9_]{1,100}$'
            AND t.item->'icon'->>'url' ~ '^https?://[^/?#[:space:]]+'
        ORDER BY fa.actor_uri, trim(both ':' from t.item->>'name'), t.ordinal
        ON CONFLICT (host, name, source_rank, source_id) DO UPDATE
            SET icon_url = excluded.icon_url, account_id = excluded.account_id;

        INSERT INTO known_remote_emoji_sources AS s
            (host, name, icon_url, account_id, source_rank, source_id)
        SELECT DISTINCT ON (o.object_uri, trim(both ':' from t.item->>'name'))
            lower(new_host), trim(both ':' from t.item->>'name'),
            t.item->'icon'->>'url', n.author_id, 2::smallint, o.object_uri
        FROM federation_objects o
        JOIN notes n ON n.id = o.note_id
        CROSS JOIN LATERAL (
            SELECT item, ordinal
            FROM jsonb_array_elements(CASE jsonb_typeof(o.raw_json->'tag')
                    WHEN 'array' THEN o.raw_json->'tag'
                    WHEN 'object' THEN jsonb_build_array(o.raw_json->'tag')
                    ELSE '[]'::jsonb END) WITH ORDINALITY AS t(item, ordinal)
            WHERE ordinal <= 256
                AND item->>'type' = 'Emoji'
                AND item->'icon'->>'type' = 'Image'
        ) t
        WHERE n.author_id = account
            AND n.deleted_at IS NULL
            AND trim(both ':' from t.item->>'name') ~ '^[A-Za-z0-9_]{1,100}$'
            AND t.item->'icon'->>'url' ~ '^https?://[^/?#[:space:]]+'
        ORDER BY o.object_uri, trim(both ':' from t.item->>'name'), t.ordinal
        ON CONFLICT (host, name, source_rank, source_id) DO UPDATE
            SET icon_url = excluded.icon_url, account_id = excluded.account_id;
    END IF;

    PERFORM rebuild_host_known_remote_emoji(old_host);
    IF new_host IS NOT NULL AND (old_host IS NULL OR lower(new_host) <> lower(old_host)) THEN
        PERFORM rebuild_host_known_remote_emoji(new_host);
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION capture_note_emoji_sources() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM remove_object_emoji_sources(OLD.object_uri);
    ELSE
        PERFORM capture_note_emoji_sources_for(NEW.note_id);
        IF TG_OP = 'UPDATE' AND OLD.note_id IS DISTINCT FROM NEW.note_id THEN
            PERFORM capture_note_emoji_sources_for(OLD.note_id);
        END IF;
    END IF;
    RETURN NULL;
END;
$$;

CREATE OR REPLACE FUNCTION capture_actor_emoji_sources() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM remove_actor_emoji_sources(OLD.account_id);
    ELSE
        PERFORM capture_actor_emoji_sources_for(NEW.account_id);
    END IF;
    RETURN NULL;
END;
$$;

CREATE OR REPLACE FUNCTION capture_note_scope_emoji_sources() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM capture_note_emoji_sources_for(NEW.id);
    RETURN NULL;
END;
$$;

CREATE OR REPLACE FUNCTION capture_account_emoji_sources() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        PERFORM rebuild_account_emoji_sources(OLD.id, OLD.host, NULL, true);
    ELSE
        PERFORM rebuild_account_emoji_sources(NEW.id, OLD.host, NEW.host, NEW.is_suspended);
    END IF;
    RETURN NULL;
END;
$$;

CREATE OR REPLACE FUNCTION capture_asset_emoji_sources() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    old_host text;
    old_name text;
    new_host text;
    new_icon text;
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        old_host := lower(OLD.host);
        old_name := OLD.name;
        DELETE FROM known_remote_emoji_sources WHERE source_rank = 0 AND source_id = OLD.old_id;
    END IF;

    IF TG_OP IN ('INSERT', 'UPDATE') AND NEW.host IS NOT NULL
        AND NEW.name ~ '^[A-Za-z0-9_]{1,100}$' THEN
        new_host := lower(NEW.host);
        -- Either stored address may be missing; an empty or null choice is
        -- skipped rather than inserted as a NOT NULL icon_url.
        new_icon := coalesce(nullif(NEW.public_url, ''), NEW.original_url);
        IF new_icon IS NOT NULL AND new_icon ~ '^https?://[^/?#[:space:]]+' THEN
            INSERT INTO known_remote_emoji_sources AS s (
                host, name, icon_url, category, aliases, license,
                sensitive, local_only, allowed_roles, source_rank, source_id
            )
            VALUES (
                new_host, NEW.name, new_icon,
                nullif(btrim(NEW.category), ''), coalesce(NEW.aliases, '{}'::text[]),
                nullif(btrim(NEW.license), ''), NEW.sensitive, NEW.local_only,
                coalesce(NEW.allowed_roles, '{}'::text[]), 0::smallint, NEW.old_id
            )
            ON CONFLICT (host, name, source_rank, source_id) DO UPDATE SET
                icon_url = excluded.icon_url, category = excluded.category,
                aliases = excluded.aliases, license = excluded.license,
                sensitive = excluded.sensitive, local_only = excluded.local_only,
                allowed_roles = excluded.allowed_roles;
        END IF;
    END IF;

    IF old_host IS NOT NULL THEN
        PERFORM refresh_known_remote_emoji(old_host, old_name);
    END IF;
    IF new_host IS NOT NULL THEN
        PERFORM refresh_known_remote_emoji(new_host, NEW.name);
    END IF;
    RETURN NULL;
END;
$$;

CREATE OR REPLACE FUNCTION capture_reaction_emoji_sources() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    old_host text;
    old_name text;
    new_host text;
    new_name text;
BEGIN
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        old_name := split_part(substr(OLD.reaction_key, 2), '@', 1);
        old_host := lower(trim(trailing ':' from split_part(substr(OLD.reaction_key, 2), '@', 2)));
        DELETE FROM known_remote_emoji_sources WHERE source_rank = 1 AND source_id = OLD.icon_id;
    END IF;

    IF TG_OP IN ('INSERT', 'UPDATE') THEN
        new_name := split_part(substr(NEW.reaction_key, 2), '@', 1);
        new_host := lower(trim(trailing ':' from split_part(substr(NEW.reaction_key, 2), '@', 2)));
        IF NEW.reaction_key LIKE ':%@%:' AND new_host <> ''
            AND new_name ~ '^[A-Za-z0-9_]{1,100}$'
            AND NEW.icon_url ~ '^https?://[^/?#[:space:]]+' THEN
            INSERT INTO known_remote_emoji_sources AS s
                (host, name, icon_url, source_rank, source_id)
            VALUES (new_host, new_name, NEW.icon_url, 1::smallint, NEW.icon_id)
            ON CONFLICT (host, name, source_rank, source_id) DO UPDATE
                SET icon_url = excluded.icon_url;
        END IF;
    END IF;

    IF old_host IS NOT NULL AND old_host <> '' THEN
        PERFORM refresh_known_remote_emoji(old_host, old_name);
    END IF;
    IF new_host IS NOT NULL AND new_host <> '' THEN
        PERFORM refresh_known_remote_emoji(new_host, new_name);
    END IF;
    RETURN NULL;
END;
$$;

CREATE TRIGGER known_remote_emoji_sources_note
    AFTER INSERT OR DELETE OR UPDATE OF raw_json, note_id ON federation_objects
    FOR EACH ROW EXECUTE FUNCTION capture_note_emoji_sources();

CREATE TRIGGER known_remote_emoji_scope_note
    AFTER INSERT OR UPDATE OF deleted_at, author_id ON notes
    FOR EACH ROW EXECUTE FUNCTION capture_note_scope_emoji_sources();

CREATE TRIGGER known_remote_emoji_sources_actor
    AFTER INSERT OR DELETE OR UPDATE OF raw_json ON federation_actors
    FOR EACH ROW EXECUTE FUNCTION capture_actor_emoji_sources();

CREATE TRIGGER known_remote_emoji_account
    AFTER UPDATE OF is_suspended, host ON accounts
    FOR EACH ROW EXECUTE FUNCTION capture_account_emoji_sources();

CREATE TRIGGER known_remote_emoji_account_delete
    AFTER DELETE ON accounts
    FOR EACH ROW EXECUTE FUNCTION capture_account_emoji_sources();

CREATE TRIGGER known_remote_emoji_sources_asset
    AFTER INSERT OR DELETE OR UPDATE OF host, name, public_url, original_url, category,
        aliases, license, sensitive, local_only, allowed_roles ON misskey_emoji_assets
    FOR EACH ROW EXECUTE FUNCTION capture_asset_emoji_sources();

CREATE TRIGGER known_remote_emoji_sources_reaction
    AFTER INSERT OR DELETE OR UPDATE OF reaction_key, icon_url ON remote_reaction_emojis
    FOR EACH ROW EXECUTE FUNCTION capture_reaction_emoji_sources();

-- Historic rows: the same projection, with the same eligibility and
-- dedupe rules as the live triggers. Private, deleted, and suspended
-- sources are never captured.
INSERT INTO known_remote_emoji_sources (
    host, name, icon_url, category, aliases, license,
    sensitive, local_only, allowed_roles, source_rank, source_id
)
SELECT lower(e.host::text), e.name::text,
    coalesce(nullif(e.public_url, ''), e.original_url),
    nullif(btrim(e.category), ''), coalesce(e.aliases, '{}'::text[]),
    nullif(btrim(e.license), ''), e.sensitive, e.local_only,
    coalesce(e.allowed_roles, '{}'::text[]), 0::smallint, e.old_id
FROM misskey_emoji_assets e
WHERE e.host IS NOT NULL
    AND e.name ~ '^[A-Za-z0-9_]{1,100}$'
    AND coalesce(nullif(e.public_url, ''), e.original_url) ~ '^https?://[^/?#[:space:]]+'
ON CONFLICT DO NOTHING;

INSERT INTO known_remote_emoji_sources (
    host, name, icon_url, source_rank, source_id
)
SELECT lower(trim(trailing ':' from split_part(substr(reaction_key, 2), '@', 2))),
    split_part(substr(reaction_key, 2), '@', 1), icon_url, 1::smallint, icon_id
FROM remote_reaction_emojis
WHERE reaction_key LIKE ':%@%:'
    AND split_part(substr(reaction_key, 2), '@', 1) ~ '^[A-Za-z0-9_]{1,100}$'
    AND lower(trim(trailing ':' from split_part(substr(reaction_key, 2), '@', 2))) <> ''
    AND icon_url ~ '^https?://[^/?#[:space:]]+'
ON CONFLICT DO NOTHING;

INSERT INTO known_remote_emoji_sources (
    host, name, icon_url, account_id, source_rank, source_id
)
SELECT DISTINCT ON (o.object_uri, trim(both ':' from t.item->>'name'))
    lower(a.host), trim(both ':' from t.item->>'name'),
    t.item->'icon'->>'url', n.author_id, 2::smallint, o.object_uri
FROM federation_objects o
JOIN notes n ON n.id = o.note_id
JOIN accounts a ON a.id = n.author_id
CROSS JOIN LATERAL (
    SELECT item, ordinal
    FROM jsonb_array_elements(CASE jsonb_typeof(o.raw_json->'tag')
        WHEN 'array' THEN o.raw_json->'tag'
        WHEN 'object' THEN jsonb_build_array(o.raw_json->'tag')
        ELSE '[]'::jsonb END) WITH ORDINALITY AS t(item, ordinal)
    WHERE ordinal <= 256
        AND item->>'type' = 'Emoji'
        AND item->'icon'->>'type' = 'Image'
) t
WHERE n.deleted_at IS NULL
    AND a.host IS NOT NULL
    AND NOT a.is_suspended
    AND trim(both ':' from t.item->>'name') ~ '^[A-Za-z0-9_]{1,100}$'
    AND t.item->'icon'->>'url' ~ '^https?://[^/?#[:space:]]+'
ORDER BY o.object_uri, trim(both ':' from t.item->>'name'), t.ordinal
ON CONFLICT DO NOTHING;

INSERT INTO known_remote_emoji_sources (
    host, name, icon_url, account_id, source_rank, source_id
)
SELECT DISTINCT ON (fa.actor_uri, trim(both ':' from t.item->>'name'))
    lower(a.host), trim(both ':' from t.item->>'name'),
    t.item->'icon'->>'url', a.id, 3::smallint, fa.actor_uri
FROM federation_actors fa
JOIN accounts a ON a.id = fa.account_id
CROSS JOIN LATERAL (
    SELECT item, ordinal
    FROM jsonb_array_elements(CASE jsonb_typeof(fa.raw_json->'tag')
        WHEN 'array' THEN fa.raw_json->'tag'
        WHEN 'object' THEN jsonb_build_array(fa.raw_json->'tag')
        ELSE '[]'::jsonb END) WITH ORDINALITY AS t(item, ordinal)
    WHERE ordinal <= 256
        AND item->>'type' = 'Emoji'
        AND item->'icon'->>'type' = 'Image'
) t
WHERE a.host IS NOT NULL
    AND NOT a.is_suspended
    AND trim(both ':' from t.item->>'name') ~ '^[A-Za-z0-9_]{1,100}$'
    AND t.item->'icon'->>'url' ~ '^https?://[^/?#[:space:]]+'
ORDER BY fa.actor_uri, trim(both ':' from t.item->>'name'), t.ordinal
ON CONFLICT DO NOTHING;

INSERT INTO known_remote_emojis AS k (
    page_key, host, name, icon_url, category, alias_text, aliases, license,
    sensitive, local_only, allowed_roles, source_rank, source_id
)
SELECT DISTINCT ON (host || '/' || name)
    host || '/' || name, host, name, icon_url, category,
    lower(array_to_string(aliases, ' ')), aliases, license,
    sensitive, local_only, allowed_roles, source_rank, source_id
FROM known_remote_emoji_sources
ORDER BY host || '/' || name, source_rank, source_id DESC
ON CONFLICT DO NOTHING;
