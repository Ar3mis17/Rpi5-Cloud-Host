-- What the API needs beyond 001: sessions with rotating refresh tokens, a trash
-- that can be restored, resumable uploads, password recovery, and shares that
-- state exactly who may open them.
--
-- This runs in one transaction. Existing rows are converted. If one of them cannot
-- be converted safely, the migration fails and the database stays as it was.

-- Accounts ------------------------------------------------------------------------

-- An email address identifies one account, whatever its letter case.
CREATE UNIQUE INDEX users_email_lower_key ON users (lower(email));

ALTER TABLE users ADD CONSTRAINT users_role_check CHECK (role IN ('user', 'admin'));

INSERT INTO user_storage (user_id) SELECT id FROM users ON CONFLICT (user_id) DO NOTHING;

-- Sessions -----------------------------------------------------------------------

-- 001 stored the hash of a random value that no client ever received, so none of
-- those sessions can be continued.
UPDATE sessions SET revoked_at = NOW() WHERE revoked_at IS NULL;

ALTER TABLE sessions
    DROP COLUMN token_hash,
    -- Number of the only refresh token that is currently valid. Refresh tokens are
    -- signed and carry their number, so nothing secret has to be stored.
    ADD COLUMN refresh_generation BIGINT NOT NULL DEFAULT 1,
    ADD COLUMN rotated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    ADD COLUMN last_used_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    ADD COLUMN remember_me BOOLEAN NOT NULL DEFAULT false;

CREATE TABLE password_reset_tokens (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX password_reset_tokens_user_idx ON password_reset_tokens (user_id);

-- Files and folders ---------------------------------------------------------------

-- Deleting rows must go through the application, which also removes the bytes. A
-- cascade from folder to content would leave them behind on the disk.
ALTER TABLE files DROP CONSTRAINT files_parent_id_fkey;
ALTER TABLE files ADD CONSTRAINT files_parent_id_fkey FOREIGN KEY (parent_id) REFERENCES files(id);

-- Folders have no content.
ALTER TABLE files
    ALTER COLUMN storage_key DROP NOT NULL,
    ALTER COLUMN checksum DROP NOT NULL,
    ALTER COLUMN checksum DROP DEFAULT;
UPDATE files SET storage_key = NULL, checksum = NULL, size_bytes = 0 WHERE is_folder;
UPDATE files SET checksum = NULL WHERE checksum = '';
ALTER TABLE files
    ADD CONSTRAINT files_storage_key_check CHECK (is_folder = (storage_key IS NULL)),
    ADD CONSTRAINT files_size_check CHECK (size_bytes >= 0);
CREATE UNIQUE INDEX files_storage_key_key ON files (storage_key);

-- Deleting a folder puts everything inside it in the trash with it. All of these
-- rows name the item that was deleted, so that restoring brings back exactly them.
ALTER TABLE files ADD COLUMN trash_root_id BIGINT;

-- 001 only marked the deleted item itself. Its content follows it now. Nothing was
-- ever removed before, so the time until final removal starts today.
WITH RECURSIVE tree AS (
    SELECT id, CASE WHEN deleted_at IS NOT NULL THEN id END AS trash_root_id
    FROM files
    WHERE parent_id IS NULL
    UNION ALL
    SELECT child.id, COALESCE(tree.trash_root_id, CASE WHEN child.deleted_at IS NOT NULL THEN child.id END)
    FROM files child
    JOIN tree ON child.parent_id = tree.id
)
UPDATE files
SET deleted_at = NOW(), trash_root_id = tree.trash_root_id
FROM tree
WHERE files.id = tree.id AND tree.trash_root_id IS NOT NULL;

ALTER TABLE files ADD CONSTRAINT files_trash_check CHECK ((deleted_at IS NULL) = (trash_root_id IS NULL));

-- A folder cannot hold two items with the same name. 001 allowed it, so later
-- duplicates get their ID added to the name: "report.pdf" becomes "report (17).pdf".
WITH numbered AS (
    SELECT id, row_number() OVER (PARTITION BY owner_id, parent_id, name ORDER BY id) AS position
    FROM files
    WHERE deleted_at IS NULL
)
UPDATE files
SET name = regexp_replace(left(files.name, 230), '^(.+?)(\.[^.]*)?$', '\1 (' || files.id || ')\2')
FROM numbered
WHERE files.id = numbered.id AND numbered.position > 1;

CREATE UNIQUE INDEX files_active_name_key ON files (owner_id, COALESCE(parent_id, 0), name)
    WHERE deleted_at IS NULL;
CREATE INDEX files_parent_idx ON files (parent_id);
CREATE INDEX files_trash_idx ON files (owner_id, trash_root_id) WHERE deleted_at IS NOT NULL;
-- Its columns lead the unique index above.
DROP INDEX idx_files_owner_parent;

-- Usage counts everything that takes up space, including the trash.
UPDATE user_storage
SET used_bytes = (SELECT COALESCE(SUM(size_bytes), 0) FROM files WHERE owner_id = user_storage.user_id);
ALTER TABLE user_storage ADD CONSTRAINT user_storage_used_check CHECK (used_bytes >= 0);

-- Bytes that have to be removed from the disk. A row is added in the transaction
-- that deletes the file and removed once the object is gone, so an interruption in
-- between cannot leave an object behind.
CREATE TABLE object_deletions (
    storage_key TEXT PRIMARY KEY,
    owner_id BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Uploads -------------------------------------------------------------------------

CREATE TABLE upload_sessions (
    id UUID PRIMARY KEY,
    owner_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- Not a foreign key: the folder may be removed while the upload is running, and
    -- finishing the upload then has to report that instead of picking another one.
    parent_id BIGINT,
    filename VARCHAR(255) NOT NULL,
    mime_type VARCHAR(255) NOT NULL,
    size_bytes BIGINT NOT NULL CHECK (size_bytes >= 0),
    chunk_size_bytes BIGINT NOT NULL CHECK (chunk_size_bytes > 0),
    on_conflict TEXT NOT NULL CHECK (on_conflict IN ('fail', 'rename')),
    -- Chosen in advance, so repeating an interrupted completion replaces the object
    -- of the first attempt instead of adding a second one.
    storage_key TEXT NOT NULL UNIQUE,
    file_id BIGINT REFERENCES files(id) ON DELETE SET NULL,
    completed_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX upload_sessions_owner_idx ON upload_sessions (owner_id) WHERE completed_at IS NULL;
CREATE INDEX upload_sessions_file_idx ON upload_sessions (file_id);

-- A row exists only while the bytes of the chunk are safely on the disk.
CREATE TABLE upload_chunks (
    upload_id UUID NOT NULL REFERENCES upload_sessions(id) ON DELETE CASCADE,
    chunk_number BIGINT NOT NULL CHECK (chunk_number >= 1),
    size_bytes BIGINT NOT NULL CHECK (size_bytes > 0),
    sha256 TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (upload_id, chunk_number)
);

-- Shares --------------------------------------------------------------------------

ALTER TABLE shares
    -- 'public': anyone with the link. 'recipient': only this account, signed in.
    ADD COLUMN access TEXT,
    ADD COLUMN recipient_user_id BIGINT REFERENCES users(id) ON DELETE CASCADE,
    ADD COLUMN revoked_at TIMESTAMPTZ;

-- 001 did not record who a link was meant for in a way that could be enforced, and
-- no version ever served one. They are kept as revoked rather than opened to more
-- people than their owner had in mind.
UPDATE shares
SET access = CASE WHEN recipient_email IS NULL THEN 'public' ELSE 'recipient' END,
    permissions = 'read',
    revoked_at = NOW();

ALTER TABLE shares
    ALTER COLUMN access SET NOT NULL,
    ADD CONSTRAINT shares_access_check CHECK (access IN ('public', 'recipient')),
    ADD CONSTRAINT shares_permissions_check CHECK (permissions = 'read'),
    ADD CONSTRAINT shares_recipient_check
        CHECK (revoked_at IS NOT NULL OR (access = 'recipient') = (recipient_user_id IS NOT NULL));

CREATE INDEX shares_file_idx ON shares (file_id);
CREATE INDEX shares_owner_idx ON shares (owner_id) WHERE revoked_at IS NULL;
CREATE INDEX shares_recipient_idx ON shares (recipient_user_id) WHERE revoked_at IS NULL;
-- The UNIQUE constraint on share_token already provides this index.
DROP INDEX idx_shares_token;

-- Other ---------------------------------------------------------------------------

-- The FastAPI version recorded some actions without a user.
ALTER TABLE activity_log ALTER COLUMN user_id DROP NOT NULL;

CREATE TABLE app_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Also written to a file in the storage directory. If the two do not match, the
-- disk is not mounted or belongs to another installation, and the API will not
-- start on it.
INSERT INTO app_meta (key, value) VALUES ('storage_id', gen_random_uuid()::text);
