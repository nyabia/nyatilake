ALTER TABLE federation_follows ALTER COLUMN follow_uri DROP NOT NULL;
ALTER TABLE federation_reactions ALTER COLUMN activity_uri DROP NOT NULL;
