-- ============================================================
-- Realtime CDC outbox
-- ============================================================
-- One row per committed change to a collection table. Written in the SAME
-- transaction as the change itself, so the event cannot exist without the row
-- and the row cannot exist without the event.

CREATE TABLE IF NOT EXISTS _crabbase_outbox (
    id           BIGSERIAL,
    collection   TEXT        NOT NULL,
    op           TEXT        NOT NULL CHECK (op IN ('INSERT','UPDATE','DELETE')),
    record_id    TEXT,
    record       JSONB,
    old_record   JSONB,
    committed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    origin       TEXT        NOT NULL DEFAULT 'api',
    -- NOTE: a partitioned table's primary key MUST include the partition key.
    CONSTRAINT _crabbase_outbox_pkey PRIMARY KEY (id, committed_at)
) PARTITION BY RANGE (committed_at);

-- The reader's hot path: "give me the next batch".
CREATE INDEX IF NOT EXISTS _crabbase_outbox_id_idx
    ON _crabbase_outbox (id);

-- Keep (collection, id) lookups cheap for admin/filtered readers.
CREATE INDEX IF NOT EXISTS _crabbase_outbox_collection_id_idx
    ON _crabbase_outbox (collection, id);

-- Default partition catches rows if a daily partition is missing.
CREATE TABLE IF NOT EXISTS _crabbase_outbox_default
    PARTITION OF _crabbase_outbox DEFAULT;

-- Retention helper. Drops only daily partitions whose YYYYMMDD suffix is strictly
-- older than (now - retain), in the current schema. DROP PARTITION is O(1).
CREATE OR REPLACE FUNCTION crabbase_realtime_purge(retain INTERVAL)
RETURNS INTEGER
LANGUAGE plpgsql
AS $$
DECLARE
    dropped INTEGER := 0;
    cutoff  TEXT;
    p       RECORD;
BEGIN
    cutoff := to_char((now() - retain)::date, 'YYYYMMDD');
    FOR p IN
        SELECT ns.nspname AS schema_name, c.relname
        FROM pg_class c
        JOIN pg_inherits i ON i.inhrelid = c.oid
        JOIN pg_class parent ON parent.oid = i.inhparent
        JOIN pg_namespace ns ON ns.oid = c.relnamespace
        JOIN pg_namespace pns ON pns.oid = parent.relnamespace
        WHERE parent.relname = '_crabbase_outbox'
          AND pns.nspname = current_schema()
          AND ns.nspname = current_schema()
          AND c.relname ~ '^_crabbase_outbox_[0-9]{8}$'
    LOOP
        IF substring(p.relname from '_crabbase_outbox_([0-9]{8})$') < cutoff THEN
            EXECUTE format('DROP TABLE IF EXISTS %I.%I', p.schema_name, p.relname);
            dropped := dropped + 1;
        END IF;
    END LOOP;
    RETURN dropped;
END;
$$;

COMMENT ON FUNCTION crabbase_realtime_purge(INTERVAL) IS
  'Drops _crabbase_outbox daily partitions older than the cutoff. Creates no new partitions; the daemon does that.';

-- Convenience writer so raw SQL can emit an event too (hooks, admin scripts,
-- and the Supabase-style realtime.send() equivalent).
CREATE OR REPLACE FUNCTION crabbase_notify(collection TEXT)
RETURNS VOID
LANGUAGE plpgsql
AS $$
BEGIN
    PERFORM pg_notify('crabbase_cdc', collection);
END;
$$;
