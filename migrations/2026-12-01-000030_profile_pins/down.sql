DROP INDEX federation_actor_key_lookup_idx;
DROP INDEX federation_featured_removals_idx;
ALTER TABLE federation_receipts DROP COLUMN featured_removed_object;
DROP TABLE federation_featured;
DROP TABLE profile_pins;
