-- M0029_controller_watch
-- Until when LocalSky has watched each controller. What a controller did after
-- that moment is read back from its own history (history/read_back.rs).
-- asked_epochs: when it was asked for that history in the last 24 hours, a JSON
-- list. The number of questions a day has a limit, which a restart must not lift.
CREATE TABLE controller_watch (
    controller_id TEXT    PRIMARY KEY,
    seen_epoch    INTEGER NOT NULL,
    asked_epochs  TEXT    NOT NULL DEFAULT '[]'
) WITHOUT ROWID;
