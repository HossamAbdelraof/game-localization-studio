-- Additive migration for the web translation library and release portal.
-- All new columns are nullable or defaulted so crates/catalog-api continues
-- inserting rows without modification. Immutable pack_versions is untouched.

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

-- Mutable per-version counters kept outside pack_versions to preserve
-- the pack_versions_immutable trigger.
CREATE TABLE IF NOT EXISTS pack_version_stats (
    pack_version_id text PRIMARY KEY REFERENCES pack_versions(id) ON DELETE RESTRICT,
    download_count bigint NOT NULL DEFAULT 0 CHECK (download_count >= 0),
    last_downloaded_at timestamptz
);

CREATE INDEX IF NOT EXISTS games_engine_idx ON games (engine);
CREATE INDEX IF NOT EXISTS translation_packs_dialect_idx ON translation_packs (dialect);
CREATE INDEX IF NOT EXISTS translation_packs_downloads_idx ON translation_packs (download_count DESC);
CREATE INDEX IF NOT EXISTS translation_packs_updated_idx ON translation_packs (updated_at DESC);
