CREATE TABLE abuse_reports (
    id BIGSERIAL PRIMARY KEY,
    reporter_id TEXT NOT NULL,
    target_account_id TEXT NOT NULL,
    note_id TEXT,
    reason TEXT NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 1000),
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved', 'dismissed')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (reporter_id <> target_account_id)
);
CREATE UNIQUE INDEX abuse_reports_open_account ON abuse_reports (reporter_id, target_account_id) WHERE status = 'open' AND note_id IS NULL;
CREATE UNIQUE INDEX abuse_reports_open_note ON abuse_reports (reporter_id, note_id) WHERE status = 'open' AND note_id IS NOT NULL;
CREATE INDEX abuse_reports_reporter_time ON abuse_reports (reporter_id, created_at DESC);
CREATE INDEX abuse_reports_status_page ON abuse_reports (status, id DESC);
CREATE TABLE abuse_report_actions (
    id BIGSERIAL PRIMARY KEY,
    report_id BIGINT NOT NULL REFERENCES abuse_reports(id) ON DELETE CASCADE,
    actor_id TEXT NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('resolved', 'dismissed')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX abuse_report_actions_report ON abuse_report_actions (report_id, id);
