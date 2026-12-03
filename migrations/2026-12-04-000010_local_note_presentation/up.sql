-- Older servers update the package digest without knowing this declaration.
-- A stale sidecar is inert unless it matches the currently installed package.
ALTER TABLE extension_packages ADD COLUMN local_note_text_digest text;
