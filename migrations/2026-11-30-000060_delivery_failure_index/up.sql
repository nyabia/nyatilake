-- Include retry backoff as well as terminal failures; successful rows leave this index.
CREATE INDEX federation_deliveries_failed_sequence_idx
    ON federation_deliveries (sequence DESC)
    WHERE delivered_at IS NULL AND last_error IS NOT NULL;
