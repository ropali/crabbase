-- Hourly outbox maintenance: roll today's partition forward and drop
-- partitions older than `[realtime].retention_days` (the handler reads the
-- retention setting from the running config; the payload is informational).
INSERT INTO _crons (name, kind, schedule, payload, enabled) VALUES
    ('realtime.maintenance', 'realtime.maintenance', '0 * * * *', '{}', TRUE)
ON CONFLICT (name) DO NOTHING;
