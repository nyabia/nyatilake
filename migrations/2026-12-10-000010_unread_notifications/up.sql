CREATE INDEX notifications_account_unread_idx ON notifications (account_id) WHERE read_at IS NULL;
