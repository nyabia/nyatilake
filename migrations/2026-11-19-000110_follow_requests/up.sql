ALTER TABLE federation_follows ADD COLUMN request_id text;
UPDATE federation_follows SET request_id = md5(follower_id || ':' || followee_id)::uuid::text;
ALTER TABLE federation_follows ALTER COLUMN request_id SET DEFAULT uuidv7()::text,
    ALTER COLUMN request_id SET NOT NULL, ADD UNIQUE (request_id);
CREATE INDEX federation_pending_inbox_idx ON federation_follows(followee_id, request_id DESC) WHERE state = 'pending';
