-- Answers of outside services, kept so a restart asks for nothing that is
-- still good. A cache, never a record: any row may be deleted at any time.
CREATE TABLE upstream_cache (
    kind          TEXT    NOT NULL,
    key           TEXT    NOT NULL,
    fetched_epoch INTEGER NOT NULL,
    body          TEXT    NOT NULL,
    PRIMARY KEY (kind, key)
);
