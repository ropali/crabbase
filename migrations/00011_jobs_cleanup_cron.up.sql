-- Terminal `_jobs` rows (succeeded/failed/cancelled) otherwise accumulate
-- forever, including their payload and result JSON. Run daily, offset from the
-- 03:00/04:00 maintenance jobs.
INSERT INTO _crons (name, kind, schedule, payload, enabled) VALUES
    ('jobs.cleanup', 'jobs.cleanup', '30 3 * * *', '{"olderThanDays": 7}', TRUE)
ON CONFLICT (name) DO NOTHING;
