CREATE FUNCTION search_terms(text) RETURNS tsquery LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT to_tsquery('pg_catalog.simple', string_agg(quote_literal(term) || ':*', ' & '))
    FROM unnest(tsvector_to_array(to_tsvector('pg_catalog.simple', $1))) AS term
$$;
CREATE INDEX notes_search_text ON notes USING gin
    (to_tsvector('pg_catalog.simple', text || ' ' || coalesce(cw, '')))
    WHERE deleted_at IS NULL AND NOT pure_renote;
CREATE INDEX accounts_search_name ON accounts (lower(display_name) text_pattern_ops) WHERE NOT is_suspended;
CREATE INDEX accounts_search_handle ON accounts (lower(username) text_pattern_ops) WHERE NOT is_suspended;
