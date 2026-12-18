CREATE TABLE plugins (
    plugin_id TEXT PRIMARY KEY,
    source TEXT NOT NULL CHECK(source IN ('builtin','local')),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    pinned INTEGER NOT NULL CHECK(pinned IN (0,1)),
    error_count INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    config_json TEXT NOT NULL DEFAULT '{}',
    source_code TEXT,
    sha256 TEXT NOT NULL DEFAULT '',
    installed_at INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE plugin_permissions (
    plugin_id TEXT NOT NULL REFERENCES plugins(plugin_id) ON DELETE CASCADE,
    permission TEXT NOT NULL,
    scope TEXT NOT NULL DEFAULT '',
    decision TEXT NOT NULL CHECK(decision IN ('deny','allow_once','allow_always')),
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(plugin_id, permission, scope)
) STRICT;
CREATE TABLE plugin_audit_log (
    id INTEGER PRIMARY KEY,
    timestamp INTEGER NOT NULL,
    plugin_id TEXT NOT NULL,
    action TEXT NOT NULL,
    decision TEXT NOT NULL,
    target_summary TEXT NOT NULL
) STRICT;
CREATE INDEX plugin_audit_by_time ON plugin_audit_log(timestamp DESC, id DESC);
CREATE INDEX plugin_audit_by_plugin ON plugin_audit_log(plugin_id, timestamp DESC, id DESC);
PRAGMA user_version=3;
