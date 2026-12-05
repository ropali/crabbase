-- `otp.cleanup` now purges expired refresh tokens. Its leaf check
-- (`NOT EXISTS (SELECT 1 FROM _refresh_tokens c WHERE c.parent_id = t.id)`)
-- needs an index on `parent_id`; without one, every expired candidate scans
-- the whole table.
CREATE INDEX IF NOT EXISTS idx_refresh_tokens_parent
    ON _refresh_tokens (parent_id)
    WHERE parent_id IS NOT NULL;
