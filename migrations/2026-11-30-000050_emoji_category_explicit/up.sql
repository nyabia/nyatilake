ALTER TABLE custom_emojis
    ADD COLUMN category_explicit boolean NOT NULL DEFAULT false;

-- Native metadata takes priority. A restored image still inherits the
-- public archive category until an administrator explicitly changes it.
CREATE VIEW local_emoji_admin AS
SELECT c.name,
       CASE WHEN c.category_explicit THEN c.category
            ELSE coalesce(c.category, CASE WHEN p.name IS NOT NULL
                                     THEN nullif(btrim(e.category), '') END)
       END AS category,
       c.aliases, c.license, c.sensitive, c.local_only, c.allowed_roles, c.updated_at,
       CASE WHEN c.archive_override THEN ARRAY[]::text[]
            ELSE coalesce(e.aliases, ARRAY[]::text[]) END AS legacy_aliases,
       (c.archive_override OR e.name IS NULL OR p.name IS NOT NULL) AS has_preview
FROM custom_emojis c
LEFT JOIN misskey_emoji_assets e ON e.name = c.name AND e.host IS NULL
LEFT JOIN misskey_public_emojis p ON p.name = e.name
UNION ALL
SELECT e.name, nullif(btrim(e.category), ''),
       e.aliases, e.license, e.sensitive, e.local_only, e.allowed_roles, e.updated_at,
       ARRAY[]::text[], false
FROM misskey_emoji_assets e
WHERE e.host IS NULL AND e.name ~ '^[A-Za-z0-9_]{1,100}$'
  AND NOT EXISTS (SELECT FROM custom_emojis c WHERE c.name = e.name);

CREATE FUNCTION emoji_alias_matches(aliases text[], needle text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
RETURN EXISTS (SELECT FROM unnest(aliases) AS a(alias) WHERE strpos(lower(a.alias), needle) > 0);
