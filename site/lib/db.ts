import { Pool, type PoolClient } from "pg";
import {
  MIGRATION_0001_TRANSLATION_CATALOG,
  MIGRATION_0002_PACK_ARCHIVES,
  MIGRATION_0003_WEB_LIBRARY,
  MIGRATION_ADVISORY_LOCK_ID,
} from "./schema";

interface GlobalWithCatalogDb {
  __gtlCatalogPool?: Pool;
  __gtlCatalogPoolUrl?: string;
  __gtlCatalogMigrationPromise?: Promise<void>;
}

const g = globalThis as typeof globalThis & GlobalWithCatalogDb;

export function getDatabaseUrl(): string | null {
  const url = (process.env.DATABASE_URL || process.env.POSTGRES_URL || "").trim();
  return url.length > 0 ? url : null;
}

export function hasDatabase(): boolean {
  return getDatabaseUrl() !== null;
}

function shouldUseSsl(connectionString: string): boolean {
  try {
    const parsed = new URL(connectionString);
    const sslMode = parsed.searchParams.get("sslmode")?.toLowerCase();
    if (sslMode === "disable") return false;
    if (sslMode === "require" || sslMode === "verify-full" || sslMode === "verify-ca") {
      return true;
    }
    const host = parsed.hostname.toLowerCase();
    return host !== "localhost" && host !== "127.0.0.1" && host !== "::1" && host !== "[::1]";
  } catch {
    return false;
  }
}

export function getPool(): Pool {
  const url = getDatabaseUrl();
  if (!url) {
    throw new Error("DATABASE_URL is not configured");
  }
  if (!g.__gtlCatalogPool || g.__gtlCatalogPoolUrl !== url) {
    g.__gtlCatalogPool = new Pool({
      connectionString: url,
      max: 5,
      idleTimeoutMillis: 10_000,
      connectionTimeoutMillis: 10_000,
      ssl: shouldUseSsl(url) ? { rejectUnauthorized: false } : undefined,
    });
    g.__gtlCatalogPoolUrl = url;
    g.__gtlCatalogMigrationPromise = undefined;
  }
  return g.__gtlCatalogPool;
}

async function runMigrations(pool: Pool): Promise<void> {
  const client = await pool.connect();
  try {
    await client.query("BEGIN");
    await client.query(`SELECT pg_advisory_xact_lock(${MIGRATION_ADVISORY_LOCK_ID})`);

    const v1 = await client.query<{ exists: boolean }>(
      "SELECT to_regclass('pack_versions') IS NOT NULL AS exists",
    );
    if (!v1.rows[0]?.exists) {
      await client.query(MIGRATION_0001_TRANSLATION_CATALOG);
    }

    const v2 = await client.query<{ exists: boolean }>(
      "SELECT to_regclass('pack_archives') IS NOT NULL AS exists",
    );
    if (!v2.rows[0]?.exists) {
      await client.query(MIGRATION_0002_PACK_ARCHIVES);
    }

    const v3 = await client.query<{ exists: boolean }>(
      "SELECT to_regclass('pack_version_stats') IS NOT NULL AS exists",
    );
    const hasDialectCol = await client.query<{ exists: boolean }>(
      `SELECT EXISTS (
         SELECT 1 FROM information_schema.columns
         WHERE table_schema = current_schema()
           AND table_name = 'translation_packs'
           AND column_name = 'dialect'
       ) AS exists`,
    );
    if (!v3.rows[0]?.exists || !hasDialectCol.rows[0]?.exists) {
      await client.query(MIGRATION_0003_WEB_LIBRARY);
    }

    await client.query("COMMIT");
  } catch (err) {
    await client.query("ROLLBACK").catch(() => undefined);
    throw err;
  } finally {
    client.release();
  }
}

export async function getReadyPool(): Promise<Pool> {
  const pool = getPool();
  if (!g.__gtlCatalogMigrationPromise) {
    g.__gtlCatalogMigrationPromise = runMigrations(pool).catch((err) => {
      // Allow retry on the next request if a transient error occurred.
      g.__gtlCatalogMigrationPromise = undefined;
      throw err;
    });
  }
  await g.__gtlCatalogMigrationPromise;
  return pool;
}

export async function withTransaction<T>(fn: (client: PoolClient) => Promise<T>): Promise<T> {
  const pool = await getReadyPool();
  const client = await pool.connect();
  try {
    await client.query("BEGIN");
    const result = await fn(client);
    await client.query("COMMIT");
    return result;
  } catch (err) {
    await client.query("ROLLBACK").catch(() => undefined);
    throw err;
  } finally {
    client.release();
  }
}
