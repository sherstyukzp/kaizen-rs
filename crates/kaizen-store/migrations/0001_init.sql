-- Kaizen schema v1. Timestamps are RFC 3339 UTC strings.

CREATE TABLE users (
    id            TEXT PRIMARY KEY NOT NULL,
    email         TEXT NOT NULL UNIQUE COLLATE NOCASE,
    password_hash TEXT NOT NULL,
    display_name  TEXT,
    is_admin      INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL
);

-- Device sessions and API keys. The secret is stored only as a SHA-256 hash.
CREATE TABLE tokens (
    id           TEXT PRIMARY KEY NOT NULL,
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('device', 'api_key')),
    name         TEXT NOT NULL,
    secret_hash  TEXT NOT NULL UNIQUE,
    scopes       TEXT NOT NULL DEFAULT '',
    created_at   TEXT NOT NULL,
    last_used_at TEXT,
    expires_at   TEXT,
    revoked_at   TEXT
);
CREATE INDEX tokens_user ON tokens(user_id);

-- One-time invitations to register on this server.
CREATE TABLE invites (
    code_hash  TEXT PRIMARY KEY NOT NULL,
    created_by TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    used_by    TEXT REFERENCES users(id) ON DELETE SET NULL,
    used_at    TEXT
);

-- Server-wide revision counter (a single row).
CREATE TABLE sync_counter (
    id  INTEGER PRIMARY KEY CHECK (id = 1),
    rev INTEGER NOT NULL
);
INSERT INTO sync_counter (id, rev) VALUES (1, 0);

-- Every synced entity. `data` is the entity JSON, NULL for tombstones.
CREATE TABLE records (
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id         TEXT NOT NULL,
    kind       TEXT NOT NULL,
    version    INTEGER NOT NULL,
    rev        INTEGER NOT NULL UNIQUE,
    deleted    INTEGER NOT NULL DEFAULT 0,
    data       TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    updated_by TEXT,
    PRIMARY KEY (user_id, id)
) WITHOUT ROWID;
CREATE INDEX records_user_rev ON records(user_id, rev);
CREATE INDEX records_user_kind ON records(user_id, kind) WHERE deleted = 0;

-- Results of applied mutations, so retries are answered without writing.
CREATE TABLE mutations (
    user_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    mutation_id TEXT NOT NULL,
    result      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    PRIMARY KEY (user_id, mutation_id)
) WITHOUT ROWID;
