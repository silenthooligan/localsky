-- M0030_morning_plan
-- The plan of an automatic morning, written before its first valve opens, and
-- what became of each segment of it. After a restart LocalSky reads it and
-- waters what is still owed (src/scheduler/smart_morning/resume.rs).
-- One plan for each day: the date is the key.
-- finish_epoch: when the plan as it was made is over.
-- note: what a person reads about it: that it went on after a restart, or why
-- it was closed before all of it was watered.
CREATE TABLE morning_plans (
    date_local    TEXT    PRIMARY KEY,
    created_epoch INTEGER NOT NULL,
    finish_epoch  INTEGER NOT NULL,
    state         TEXT    NOT NULL DEFAULT 'open'
                  CHECK (state IN ('open', 'finished', 'closed')),
    note          TEXT
) WITHOUT ROWID;

-- seq is the order of watering. started_epoch and end_epoch belong to the last
-- command, end_epoch as the controller announced it. delivered_s is what the
-- plan counts as watered so far.
CREATE TABLE morning_segments (
    date_local    TEXT    NOT NULL REFERENCES morning_plans(date_local),
    seq           INTEGER NOT NULL,
    zone_slug     TEXT    NOT NULL,
    controller_id TEXT    NOT NULL,
    cycle_index   INTEGER NOT NULL,
    cycle_count   INTEGER NOT NULL,
    run_s         INTEGER NOT NULL,
    soak_s        INTEGER NOT NULL,
    state         TEXT    NOT NULL DEFAULT 'waiting'
                  CHECK (state IN ('waiting', 'running', 'done', 'given_up')),
    started_epoch INTEGER,
    end_epoch     INTEGER,
    delivered_s   INTEGER NOT NULL DEFAULT 0,
    reason        TEXT,
    PRIMARY KEY (date_local, seq)
) WITHOUT ROWID;
