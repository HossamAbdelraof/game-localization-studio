/**
 * Embedded SQL migrations mirroring ../migrations/0001..0003.sql.
 * Bundled here so Vercel builds work with Root Directory = site.
 */

export const MIGRATION_ADVISORY_LOCK_ID = "7205759403792793";

export const MIGRATION_0001_TRANSLATION_CATALOG = `
CREATE TABLE games (
    id text PRIMARY KEY,
    slug text NOT NULL UNIQUE,
    title text NOT NULL CHECK (length(trim(title)) > 0),
    engine text,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE translation_packs (
    id text PRIMARY KEY,
    game_id text NOT NULL REFERENCES games(id) ON DELETE RESTRICT,
    locale text NOT NULL CHECK (length(trim(locale)) > 0),
    title text NOT NULL CHECK (length(trim(title)) > 0),
    description text,
    publisher_id text NOT NULL CHECK (length(trim(publisher_id)) > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (game_id, locale)
);

CREATE TABLE pack_versions (
    id text PRIMARY KEY,
    pack_id text NOT NULL REFERENCES translation_packs(id) ON DELETE RESTRICT,
    version bigint NOT NULL CHECK (version > 0),
    archive_key text NOT NULL UNIQUE CHECK (length(trim(archive_key)) > 0),
    sha256 char(64) NOT NULL CHECK (sha256 ~ '^[0-9a-fA-F]{64}$'),
    archive_bytes bigint NOT NULL CHECK (archive_bytes > 0),
    manifest jsonb NOT NULL,
    published_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (pack_id, version)
);

CREATE INDEX pack_versions_latest_idx ON pack_versions (pack_id, version DESC);
CREATE INDEX translation_packs_game_locale_idx ON translation_packs (game_id, locale);

CREATE FUNCTION reject_pack_version_mutation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'published pack versions are immutable';
END;
$$;

CREATE TRIGGER pack_versions_immutable
BEFORE UPDATE OR DELETE ON pack_versions
FOR EACH ROW EXECUTE FUNCTION reject_pack_version_mutation();
`;

export const MIGRATION_0002_PACK_ARCHIVES = `
CREATE TABLE pack_archives (
    archive_key text PRIMARY KEY REFERENCES pack_versions(archive_key) ON DELETE RESTRICT,
    archive bytea NOT NULL
);
`;

export const MIGRATION_0003_WEB_LIBRARY = `
ALTER TABLE games
    ADD COLUMN IF NOT EXISTS cover_url text,
    ADD COLUMN IF NOT EXISTS tags text[] NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS updated_at timestamptz NOT NULL DEFAULT now();

ALTER TABLE translation_packs
    ADD COLUMN IF NOT EXISTS dialect text,
    ADD COLUMN IF NOT EXISTS author_name text,
    ADD COLUMN IF NOT EXISTS tags text[] NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS featured boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS download_count bigint NOT NULL DEFAULT 0 CHECK (download_count >= 0),
    ADD COLUMN IF NOT EXISTS updated_at timestamptz NOT NULL DEFAULT now();

CREATE TABLE IF NOT EXISTS pack_version_stats (
    pack_version_id text PRIMARY KEY REFERENCES pack_versions(id) ON DELETE RESTRICT,
    download_count bigint NOT NULL DEFAULT 0 CHECK (download_count >= 0),
    last_downloaded_at timestamptz
);

CREATE INDEX IF NOT EXISTS games_engine_idx ON games (engine);
CREATE INDEX IF NOT EXISTS translation_packs_dialect_idx ON translation_packs (dialect);
CREATE INDEX IF NOT EXISTS translation_packs_downloads_idx ON translation_packs (download_count DESC);
CREATE INDEX IF NOT EXISTS translation_packs_updated_idx ON translation_packs (updated_at DESC);
`;
