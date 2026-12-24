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

-- Published version metadata is append-only. Upload code writes a new version
-- row after validating the archive checksum and object-storage key.
CREATE FUNCTION reject_pack_version_mutation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'published pack versions are immutable';
END;
$$;

CREATE TRIGGER pack_versions_immutable
BEFORE UPDATE OR DELETE ON pack_versions
FOR EACH ROW EXECUTE FUNCTION reject_pack_version_mutation();
