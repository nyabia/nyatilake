CREATE INDEX outbox_pending_idx ON outbox(id) WHERE delivered_at IS NULL;
DROP INDEX outbox_pending_created_idx;
