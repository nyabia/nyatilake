CREATE TABLE site_icon_objects (
    version text PRIMARY KEY CHECK (version ~ '^[0-9a-f]{32}$'),
    remove_after timestamptz DEFAULT now() + interval '1 hour'
);
CREATE INDEX site_icon_objects_due ON site_icon_objects(remove_after)
    WHERE remove_after IS NOT NULL;

ALTER TABLE site_settings ADD COLUMN icon_version text REFERENCES site_icon_objects(version);
