-- Sensor readings without their names in every row. `sensor_series` holds each
-- source and key once; a reading is its series, its time and its value, in one
-- tree in that order. The table of M0004 and its three indexes held both names
-- in every entry and took about thirteen times the space.
--
-- Nothing moves here: a start must not wait for millions of rows. The names are
-- listed, by stepping from channel to channel through idx_sh_source_key_epoch;
-- the readings follow in the background (src/persistence/sensor_history.rs).

CREATE TABLE sensor_series (
    id        INTEGER PRIMARY KEY,
    source_id TEXT    NOT NULL,
    key       TEXT    NOT NULL,
    UNIQUE (source_id, key)
);

CREATE TABLE sensor_readings (
    series_id INTEGER NOT NULL,
    epoch     INTEGER NOT NULL,
    value     REAL    NOT NULL,
    PRIMARY KEY (series_id, epoch)
) WITHOUT ROWID;

INSERT INTO sensor_series(source_id, key)
WITH RECURSIVE
  source(id) AS (
    SELECT MIN(source_id) FROM sensor_history
    UNION ALL
    SELECT (SELECT MIN(source_id) FROM sensor_history WHERE source_id > source.id)
    FROM source WHERE source.id IS NOT NULL),
  channel(source_id, key) AS (
    SELECT id, (SELECT MIN(key) FROM sensor_history WHERE source_id = source.id)
    FROM source WHERE id IS NOT NULL
    UNION ALL
    SELECT source_id, (SELECT MIN(key) FROM sensor_history
                       WHERE source_id = channel.source_id AND key > channel.key)
    FROM channel WHERE key IS NOT NULL)
SELECT source_id, key FROM channel WHERE key IS NOT NULL;
