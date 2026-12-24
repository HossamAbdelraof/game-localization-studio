-- Archives are small (binary patches and text), so they live next to their
-- metadata and publishing stays a single transaction.
CREATE TABLE pack_archives (
    archive_key text PRIMARY KEY REFERENCES pack_versions(archive_key) ON DELETE RESTRICT,
    archive bytea NOT NULL
);
