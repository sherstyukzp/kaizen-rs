-- Server-wide settings, e.g. the stable server id announced over mDNS.
CREATE TABLE server_meta (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

-- Short-lived codes that sign a new device in to an existing account
-- (shown as a QR code by `kaizen-server pair`).
CREATE TABLE pair_codes (
    code_hash  TEXT PRIMARY KEY NOT NULL,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    used_at    TEXT
);
