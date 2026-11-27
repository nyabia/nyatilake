-- Constant defaults do not rewrite the table. The ALTER's table lock lasts
-- through the seed and trigger installation, so no legacy write can fall
-- between the seed and the start of synchronization.
ALTER TABLE accounts
    ADD COLUMN extension_properties jsonb NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN extension_revision bigint NOT NULL DEFAULT 0;

UPDATE accounts
SET extension_properties = jsonb_build_object('https://misskey-hub.net/ns#isCat', is_cat)
WHERE host IS NULL OR is_cat;

-- A legacy false on a remote row may mean either false or absent. Keep false
-- only when the cached actor actually supplied that boolean.
UPDATE accounts a
SET extension_properties = jsonb_build_object('https://misskey-hub.net/ns#isCat', false)
FROM federation_actors f
WHERE a.id = f.account_id AND a.host IS NOT NULL AND NOT a.is_cat
    AND f.raw_json -> 'isCat' = 'false'::jsonb;

CREATE FUNCTION bridge_account_extension_properties() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    cat_iri CONSTANT text := 'https://misskey-hub.net/ns#isCat';
BEGIN
    IF TG_OP = 'INSERT' THEN
        -- A legacy insert can seed true; an explicit JSON value takes precedence.
        IF NEW.is_cat AND NOT (NEW.extension_properties ? cat_iri) THEN
            NEW.extension_properties := NEW.extension_properties || jsonb_build_object(cat_iri, true);
        END IF;
        NEW.extension_revision := 0;
    ELSE
        -- A legacy update changes the column without changing the JSON map.
        -- Preserve unrelated properties and distinguish false from removal.
        IF NEW.extension_properties IS NOT DISTINCT FROM OLD.extension_properties
           AND NEW.is_cat IS DISTINCT FROM OLD.is_cat THEN
            NEW.extension_properties := NEW.extension_properties || jsonb_build_object(cat_iri, NEW.is_cat);
        END IF;
        NEW.extension_revision := OLD.extension_revision
            + CASE WHEN NEW.extension_properties IS DISTINCT FROM OLD.extension_properties THEN 1 ELSE 0 END;
    END IF;

    IF jsonb_typeof(NEW.extension_properties) IS DISTINCT FROM 'object'
       OR ((NEW.extension_properties ? cat_iri)
           AND jsonb_typeof(NEW.extension_properties -> cat_iri) <> 'boolean') THEN
        RAISE EXCEPTION 'invalid account extension properties' USING ERRCODE = '23514';
    END IF;
    NEW.is_cat := COALESCE(NEW.extension_properties -> cat_iri = 'true'::jsonb, false);
    RETURN NEW;
END;
$$;

CREATE TRIGGER accounts_bridge_extension_properties
BEFORE INSERT OR UPDATE OF is_cat, extension_properties, extension_revision ON accounts
FOR EACH ROW EXECUTE FUNCTION bridge_account_extension_properties();
