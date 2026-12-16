CREATE INDEX outbox_pending_created_idx ON outbox(created_at, id) WHERE delivered_at IS NULL;
DROP INDEX outbox_pending_idx;
