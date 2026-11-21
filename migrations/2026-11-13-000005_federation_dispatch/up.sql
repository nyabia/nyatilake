-- PG stores immutable delivery intent/results; JetStream transports execution tokens.
-- Separate dispatch and execution leases recover either side of a publish crash.
ALTER TABLE federation_deliveries
    ADD COLUMN dispatch_generation BIGINT NOT NULL DEFAULT 0 CHECK (dispatch_generation >= 0),
    ADD COLUMN dispatch_until TIMESTAMPTZ;
CREATE INDEX federation_deliveries_ordered_pending_idx
    ON federation_deliveries (actor_id, inbox_uri, sequence)
    WHERE delivered_at IS NULL AND failed_at IS NULL;
CREATE INDEX federation_deliveries_terminal_idx
    ON federation_deliveries (COALESCE(delivered_at, failed_at), id)
    WHERE delivered_at IS NOT NULL OR failed_at IS NOT NULL;
