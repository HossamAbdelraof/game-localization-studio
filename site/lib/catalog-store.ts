import { isPublishEnabled } from "./auth";
import { getReadyPool, hasDatabase, withTransaction } from "./db";
import { getDemoPacks, incrementDemoDownload } from "./demo-data";
import { MAX_ARCHIVE_BYTES, PackValidationError, validatePackZip } from "./pack-validator";
import type {
  LibraryListResponse,
  LibraryStatsResponse,
  PackDetailResponse,
  PackManifest,
  PackSummary,
  VersionEntry,
  WebPackItem,
} from "./types";

function toNum(value: unknown, fallback = 0): number {
  const n = typeof value === "number" ? value : Number(value);
  return Number.isFinite(n) ? n : fallback;
}

function toIso(value: unknown): string {
  if (value instanceof Date) return value.toISOString();
  if (typeof value === "string") return value;
  return new Date(0).toISOString();
}

function mapPackSummaryRow(row: Record<string, unknown>): PackSummary {
  return {
    pack_id: String(row.pack_id),
    game_id: String(row.game_id),
    game_title: String(row.game_title),
    locale: String(row.locale),
    title: String(row.title),
    latest_version: toNum(row.latest_version),
    sha256: String(row.sha256).trim(),
    archive_bytes: toNum(row.archive_bytes),
  };
}

function mapWebPackRow(row: Record<string, unknown>): WebPackItem {
  const manifest = (row.manifest ?? {}) as Partial<PackManifest>;
  const files = Array.isArray(manifest.files) ? manifest.files : [];
  const characters = Array.isArray(manifest.characters) ? manifest.characters : [];
  return {
    ...mapPackSummaryRow(row),
    engine: row.engine ? String(row.engine) : "Text / Custom",
    dialect: row.dialect ? String(row.dialect) : (manifest.dialect ?? null),
    description: row.description ? String(row.description) : "",
    author_name: row.author_name ? String(row.author_name) : null,
    tags: Array.isArray(row.tags) ? row.tags.map(String) : [],
    featured: Boolean(row.featured),
    download_count: toNum(row.download_count),
    release: typeof manifest.release === "string" ? manifest.release : "",
    game_build: typeof manifest.game_build === "string" ? manifest.game_build : null,
    file_count: files.length,
    patch_count: files.filter((f) => Boolean(f?.patch)).length,
    character_count: characters.length,
    version_count: toNum(row.version_count, 1),
    published_at: toIso(row.published_at),
    updated_at: toIso(row.updated_at ?? row.published_at),
  };
}

const LATEST_SUMMARY_SQL = `
  SELECT
    p.id AS pack_id,
    p.game_id,
    g.title AS game_title,
    p.locale,
    p.title,
    v.version AS latest_version,
    trim(v.sha256) AS sha256,
    v.archive_bytes
  FROM translation_packs p
  JOIN games g ON g.id = p.game_id
  JOIN LATERAL (
    SELECT version, sha256, archive_bytes
    FROM pack_versions
    WHERE pack_id = p.id
    ORDER BY version DESC
    LIMIT 1
  ) v ON TRUE
`;

const LATEST_WEB_SQL = `
  SELECT
    p.id AS pack_id,
    p.game_id,
    g.title AS game_title,
    g.engine,
    p.locale,
    p.dialect,
    p.title,
    p.description,
    p.author_name,
    p.tags,
    p.featured,
    p.download_count,
    p.updated_at,
    v.version AS latest_version,
    trim(v.sha256) AS sha256,
    v.archive_bytes,
    v.manifest,
    v.published_at,
    vc.version_count
  FROM translation_packs p
  JOIN games g ON g.id = p.game_id
  JOIN LATERAL (
    SELECT version, sha256, archive_bytes, manifest, published_at
    FROM pack_versions
    WHERE pack_id = p.id
    ORDER BY version DESC
    LIMIT 1
  ) v ON TRUE
  JOIN LATERAL (
    SELECT COUNT(*)::int AS version_count
    FROM pack_versions
    WHERE pack_id = p.id
  ) vc ON TRUE
`;

export async function getCatalogHealth(): Promise<{
  ok: boolean;
  mode: "postgres" | "demo";
  publish_enabled: boolean;
  max_archive_bytes: number;
}> {
  if (!hasDatabase()) {
    return {
      ok: true,
      mode: "demo",
      publish_enabled: false,
      max_archive_bytes: MAX_ARCHIVE_BYTES,
    };
  }
  const pool = await getReadyPool();
  await pool.query("SELECT 1");
  return {
    ok: true,
    mode: "postgres",
    publish_enabled: isPublishEnabled(),
    max_archive_bytes: MAX_ARCHIVE_BYTES,
  };
}

export async function listDesktopPacks(filters?: {
  game_id?: string;
  locale?: string;
}): Promise<PackSummary[]> {
  const gameId = filters?.game_id?.trim() || null;
  const locale = filters?.locale?.trim() || null;

  if (!hasDatabase()) {
    return getDemoPacks()
      .map((r) => r.item)
      .filter((item) => (!gameId || item.game_id === gameId) && (!locale || item.locale === locale))
      .sort((a, b) => a.game_title.localeCompare(b.game_title) || a.locale.localeCompare(b.locale))
      .map((item) => ({
        pack_id: item.pack_id,
        game_id: item.game_id,
        game_title: item.game_title,
        locale: item.locale,
        title: item.title,
        latest_version: item.latest_version,
        sha256: item.sha256,
        archive_bytes: item.archive_bytes,
      }));
  }

  const pool = await getReadyPool();
  const result = await pool.query(
    `${LATEST_SUMMARY_SQL}
     WHERE ($1::text IS NULL OR p.game_id = $1)
       AND ($2::text IS NULL OR p.locale = $2)
     ORDER BY g.title, p.locale`,
    [gameId, locale],
  );
  return result.rows.map(mapPackSummaryRow);
}

export async function listLibraryPacks(params?: {
  q?: string;
  locale?: string;
  dialect?: string;
  engine?: string;
  sort?: "updated" | "downloads" | "title" | "newest";
  page?: number;
  limit?: number;
}): Promise<LibraryListResponse> {
  const q = params?.q?.trim() || "";
  const locale = params?.locale?.trim() || "";
  const dialect = params?.dialect?.trim() || "";
  const engine = params?.engine?.trim() || "";
  const sort = params?.sort ?? "updated";
  const page = Math.max(1, Math.floor(params?.page ?? 1));
  const limit = Math.min(100, Math.max(1, Math.floor(params?.limit ?? 24)));
  const offset = (page - 1) * limit;

  if (!hasDatabase()) {
    const all = getDemoPacks().map((r) => r.item);
    const locales = [...new Set(all.map((p) => p.locale))].sort();
    const dialects = [...new Set(all.map((p) => p.dialect).filter((d): d is string => Boolean(d)))].sort();
    const engines = [...new Set(all.map((p) => p.engine))].sort();

    const needle = q.toLowerCase();
    const filtered = all.filter((item) => {
      if (locale && item.locale !== locale) return false;
      if (dialect && item.dialect !== dialect) return false;
      if (engine && item.engine !== engine) return false;
      if (needle) {
        const haystack = [
          item.game_title,
          item.game_id,
          item.title,
          item.description,
          item.dialect ?? "",
          item.engine,
          ...item.tags,
        ]
          .join(" ")
          .toLowerCase();
        if (!haystack.includes(needle)) return false;
      }
      return true;
    });

    filtered.sort((a, b) => {
      if (sort === "downloads") {
        return b.download_count - a.download_count || b.updated_at.localeCompare(a.updated_at);
      }
      if (sort === "title") {
        return a.game_title.localeCompare(b.game_title) || a.locale.localeCompare(b.locale);
      }
      if (sort === "newest") {
        return b.published_at.localeCompare(a.published_at);
      }
      return (
        Number(b.featured) - Number(a.featured) ||
        b.updated_at.localeCompare(a.updated_at) ||
        a.game_title.localeCompare(b.game_title)
      );
    });

    return {
      items: filtered.slice(offset, offset + limit),
      total: filtered.length,
      page,
      limit,
      facets: { locales, dialects, engines },
      mode: "demo",
    };
  }

  const pool = await getReadyPool();
  const conditions: string[] = [];
  const values: unknown[] = [];

  if (q) {
    values.push(`%${q}%`);
    const idx = values.length;
    conditions.push(
      `(g.title ILIKE $${idx}
        OR p.game_id ILIKE $${idx}
        OR p.title ILIKE $${idx}
        OR COALESCE(p.description, '') ILIKE $${idx}
        OR COALESCE(p.dialect, '') ILIKE $${idx}
        OR EXISTS (SELECT 1 FROM unnest(p.tags) AS t WHERE t ILIKE $${idx}))`,
    );
  }
  if (locale) {
    values.push(locale);
    conditions.push(`p.locale = $${values.length}`);
  }
  if (dialect) {
    values.push(dialect);
    conditions.push(`p.dialect = $${values.length}`);
  }
  if (engine) {
    values.push(engine);
    conditions.push(`COALESCE(g.engine, 'Text / Custom') = $${values.length}`);
  }

  const whereClause = conditions.length > 0 ? `WHERE ${conditions.join(" AND ")}` : "";
  const orderBy =
    sort === "downloads"
      ? "p.download_count DESC, p.updated_at DESC"
      : sort === "title"
        ? "g.title ASC, p.locale ASC"
        : sort === "newest"
          ? "v.published_at DESC"
          : "p.featured DESC, p.updated_at DESC, g.title ASC";

  const countResult = await pool.query<{ total: number }>(
    `SELECT COUNT(*)::int AS total
     FROM translation_packs p
     JOIN games g ON g.id = p.game_id
     ${whereClause}`,
    values,
  );
  const total = toNum(countResult.rows[0]?.total, 0);

  const listValues = [...values, limit, offset];
  const itemsResult = await pool.query(
    `${LATEST_WEB_SQL}
     ${whereClause}
     ORDER BY ${orderBy}
     LIMIT $${values.length + 1} OFFSET $${values.length + 2}`,
    listValues,
  );

  const facetsResult = await pool.query<{
    locales: string[] | null;
    dialects: string[] | null;
    engines: string[] | null;
  }>(`
    SELECT
      ARRAY(SELECT DISTINCT locale FROM translation_packs WHERE locale IS NOT NULL ORDER BY locale) AS locales,
      ARRAY(SELECT DISTINCT dialect FROM translation_packs WHERE dialect IS NOT NULL AND dialect <> '' ORDER BY dialect) AS dialects,
      ARRAY(SELECT DISTINCT COALESCE(g.engine, 'Text / Custom') AS eng FROM translation_packs p JOIN games g ON g.id = p.game_id ORDER BY eng) AS engines
  `);

  const facets = facetsResult.rows[0];
  return {
    items: itemsResult.rows.map(mapWebPackRow),
    total,
    page,
    limit,
    facets: {
      locales: facets?.locales ?? [],
      dialects: facets?.dialects ?? [],
      engines: facets?.engines ?? [],
    },
    mode: "postgres",
  };
}

export async function getLibraryPackDetail(packId: string): Promise<PackDetailResponse | null> {
  if (!hasDatabase()) {
    const record = getDemoPacks().find((p) => p.item.pack_id === packId);
    if (!record) return null;
    return {
      pack: { ...record.item },
      manifest: record.manifest,
      versions: record.versions.map((v) => ({ ...v })),
      mode: "demo",
    };
  }

  const pool = await getReadyPool();
  const packResult = await pool.query(`${LATEST_WEB_SQL} WHERE p.id = $1`, [packId]);
  const row = packResult.rows[0];
  if (!row) return null;

  const versionsResult = await pool.query(
    `SELECT
       v.version,
       v.sha256,
       v.archive_bytes,
       v.manifest,
       v.published_at,
       COALESCE(s.download_count, 0) AS download_count
     FROM pack_versions v
     LEFT JOIN pack_version_stats s ON s.pack_version_id = v.id
     WHERE v.pack_id = $1
     ORDER BY v.version DESC`,
    [packId],
  );

  const versions: VersionEntry[] = versionsResult.rows.map((v) => {
    const m = (v.manifest ?? {}) as Partial<PackManifest>;
    const version = toNum(v.version);
    return {
      version,
      release: typeof m.release === "string" ? m.release : "",
      game_build: typeof m.game_build === "string" ? m.game_build : null,
      sha256: String(v.sha256).trim(),
      archive_bytes: toNum(v.archive_bytes),
      file_count: Array.isArray(m.files) ? m.files.length : 0,
      download_count: toNum(v.download_count),
      published_at: toIso(v.published_at),
      download_url: `/v1/packs/${encodeURIComponent(packId)}/versions/${version}/archive`,
    };
  });

  const manifest = row.manifest as PackManifest;
  return {
    pack: mapWebPackRow(row),
    manifest,
    versions,
    mode: "postgres",
  };
}

export async function getLibraryStats(): Promise<LibraryStatsResponse> {
  if (!hasDatabase()) {
    const all = getDemoPacks().map((r) => r.item);
    const engineCounts = new Map<string, number>();
    for (const item of all) {
      engineCounts.set(item.engine, (engineCounts.get(item.engine) ?? 0) + 1);
    }
    return {
      total_packs: all.length,
      total_games: new Set(all.map((p) => p.game_id)).size,
      total_versions: all.reduce((sum, p) => sum + p.version_count, 0),
      total_downloads: all.reduce((sum, p) => sum + p.download_count, 0),
      locales_count: new Set(all.map((p) => p.locale)).size,
      engines: [...engineCounts.entries()]
        .map(([engine, count]) => ({ engine, count }))
        .sort((a, b) => b.count - a.count || a.engine.localeCompare(b.engine)),
      mode: "demo",
    };
  }

  const pool = await getReadyPool();
  const [summaryRes, enginesRes] = await Promise.all([
    pool.query(`
      SELECT
        (SELECT COUNT(*)::int FROM translation_packs) AS total_packs,
        (SELECT COUNT(DISTINCT game_id)::int FROM translation_packs) AS total_games,
        (SELECT COUNT(*)::int FROM pack_versions) AS total_versions,
        (SELECT COALESCE(SUM(download_count), 0)::bigint FROM translation_packs) AS total_downloads,
        (SELECT COUNT(DISTINCT locale)::int FROM translation_packs) AS locales_count
    `),
    pool.query(`
      SELECT COALESCE(g.engine, 'Text / Custom') AS engine, COUNT(*)::int AS count
      FROM translation_packs p
      JOIN games g ON g.id = p.game_id
      GROUP BY 1
      ORDER BY count DESC, engine ASC
    `),
  ]);

  const s = summaryRes.rows[0];
  return {
    total_packs: toNum(s?.total_packs),
    total_games: toNum(s?.total_games),
    total_versions: toNum(s?.total_versions),
    total_downloads: toNum(s?.total_downloads),
    locales_count: toNum(s?.locales_count),
    engines: enginesRes.rows.map((r) => ({
      engine: String(r.engine),
      count: toNum(r.count),
    })),
    mode: "postgres",
  };
}

export async function getPackArchive(
  packId: string,
  version: number,
): Promise<{ bytes: Buffer; sha256: string; filename: string } | null> {
  if (!Number.isSafeInteger(version) || version < 1) {
    return null;
  }

  if (!hasDatabase()) {
    const record = getDemoPacks().find((p) => p.item.pack_id === packId);
    const archive = record?.archives.get(version);
    if (!archive) return null;
    incrementDemoDownload(packId, version);
    return {
      bytes: Buffer.from(archive.bytes),
      sha256: archive.sha256,
      filename: archive.filename,
    };
  }

  const pool = await getReadyPool();
  const result = await pool.query<{
    pack_version_id: string;
    sha256: string;
    archive: Buffer;
  }>(
    `SELECT v.id AS pack_version_id, trim(v.sha256) AS sha256, a.archive
     FROM pack_archives a
     JOIN pack_versions v USING (archive_key)
     WHERE v.pack_id = $1 AND v.version = $2`,
    [packId, version],
  );
  const row = result.rows[0];
  if (!row) return null;

  // Atomically update mutable counters without touching immutable pack_versions.
  await Promise.all([
    pool.query(
      `UPDATE translation_packs
       SET download_count = download_count + 1
       WHERE id = $1`,
      [packId],
    ),
    pool.query(
      `INSERT INTO pack_version_stats (pack_version_id, download_count, last_downloaded_at)
       VALUES ($1, 1, now())
       ON CONFLICT (pack_version_id)
       DO UPDATE SET
         download_count = pack_version_stats.download_count + 1,
         last_downloaded_at = now()`,
      [row.pack_version_id],
    ),
  ]).catch((err) => {
    console.error("failed to increment pack download counter:", err);
  });

  const safeBase = packId.replace(/[^A-Za-z0-9._-]/g, "_");
  return {
    bytes: row.archive,
    sha256: row.sha256.trim(),
    filename: `${safeBase}-v${version}.zip`,
  };
}

export async function publishPack(input: {
  zipBytes: Buffer;
  engine?: string;
  description?: string;
  author_name?: string;
  tags?: string[];
  publisher_id?: string;
}): Promise<PackSummary> {
  if (!hasDatabase()) {
    throw new PackValidationError(
      "DATABASE_URL is not configured; persistent publishing is disabled in demo mode",
      503,
    );
  }

  const validated = validatePackZip(input.zipBytes);
  const { manifest, sha256, archiveBytes, inferredEngine } = validated;

  const packId = `${manifest.game_id}--${manifest.locale}`;
  const title = `${manifest.game_title} (${manifest.locale})`;
  const explicitEngine = input.engine?.trim() || "";
  const engine = explicitEngine || inferredEngine;
  const description = input.description?.trim() || null;
  const authorName = input.author_name?.trim() || null;
  const tags = Array.isArray(input.tags)
    ? input.tags.map((t) => t.trim()).filter(Boolean).slice(0, 12)
    : [];
  const publisherId = input.publisher_id?.trim() || "owner";

  return withTransaction(async (client) => {
    await client.query(
      `INSERT INTO games (id, slug, title, engine, updated_at)
       VALUES ($1, $1, $2, $3, now())
       ON CONFLICT (id) DO UPDATE SET
         engine = CASE
           WHEN $4 <> '' THEN $4
           WHEN $3 <> 'Text / Custom' THEN $3
           ELSE COALESCE(NULLIF(games.engine, ''), $3)
         END,
         updated_at = now()`,
      [manifest.game_id, manifest.game_title, engine, explicitEngine],
    );

    // Row lock serializes concurrent uploads for the same (game_id, locale).
    await client.query(
      `INSERT INTO translation_packs (
         id, game_id, locale, title, description, publisher_id,
         dialect, author_name, tags, updated_at
       )
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now())
       ON CONFLICT (id) DO UPDATE SET
         title = EXCLUDED.title,
         description = COALESCE(EXCLUDED.description, translation_packs.description),
         dialect = COALESCE(EXCLUDED.dialect, translation_packs.dialect),
         author_name = COALESCE(EXCLUDED.author_name, translation_packs.author_name),
         tags = CASE WHEN array_length(EXCLUDED.tags, 1) > 0 THEN EXCLUDED.tags ELSE translation_packs.tags END,
         updated_at = now()`,
      [
        packId,
        manifest.game_id,
        manifest.locale,
        title,
        description,
        publisherId,
        manifest.dialect ?? null,
        authorName,
        tags,
      ],
    );

    const verRes = await client.query<{ next_version: string }>(
      `SELECT COALESCE(MAX(version), 0) + 1 AS next_version
       FROM pack_versions
       WHERE pack_id = $1`,
      [packId],
    );
    const version = Number(verRes.rows[0]?.next_version ?? 1);
    const versionId = `${packId}--${version}`;
    const archiveKey = `packs/${packId}/${version}.zip`;

    await client.query(
      `INSERT INTO pack_versions (
         id, pack_id, version, archive_key, sha256, archive_bytes, manifest
       )
       VALUES ($1, $2, $3, $4, $5::text, $6, $7::jsonb)`,
      [
        versionId,
        packId,
        version,
        archiveKey,
        sha256,
        archiveBytes,
        JSON.stringify(manifest),
      ],
    );

    await client.query(
      `INSERT INTO pack_archives (archive_key, archive)
       VALUES ($1, $2)`,
      [archiveKey, input.zipBytes],
    );

    await client.query(
      `INSERT INTO pack_version_stats (pack_version_id, download_count)
       VALUES ($1, 0)
       ON CONFLICT (pack_version_id) DO NOTHING`,
      [versionId],
    );

    const latestRes = await client.query(`${LATEST_SUMMARY_SQL} WHERE p.id = $1`, [packId]);
    return mapPackSummaryRow(latestRes.rows[0]);
  });
}
