ALTER TABLE federation_reactions ALTER COLUMN activity_uri SET NOT NULL;
ALTER TABLE federation_follows ALTER COLUMN follow_uri SET NOT NULL;
