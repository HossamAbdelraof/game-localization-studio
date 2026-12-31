import { sanitizeWikiAvatarUrl } from "./pack-validator";

export const ALLOWED_RASTER_IMAGE_TYPES: ReadonlySet<string> = new Set([
  "image/png",
  "image/jpeg",
  "image/webp",
  "image/gif",
  "image/avif",
]);

export const MAX_WIKI_IMAGE_BYTES = 2 * 1024 * 1024;
export const WIKI_IMAGE_TIMEOUT_MS = 8_000;
export const WIKI_API_TIMEOUT_MS = 4_000;
export const WIKI_USER_AGENT =
  "GameTranslationLab/1.0 (+https://game-localization-studio.vercel.app)";
export const WIKI_IMAGE_ACCEPT =
  "image/avif,image/webp,image/png,image/jpeg,image/gif,*/*;q=0.5";

export const MAX_WIKI_QUERY_LENGTH = 120;
const FANDOM_SLUG_REGEX = /^[a-z0-9][a-z0-9-]{1,48}$/;
const MAX_FANDOM_SLUGS = 4;

const MAX_CACHE_ENTRIES = 500;
const CACHE_HIT_TTL_MS = 6 * 60 * 60 * 1000;
const CACHE_MISS_TTL_MS = 30 * 60 * 1000;

export interface WikiAvatarResult {
  avatar_url: string | null;
  proxy_url: string | null;
}

interface CacheEntry {
  value: WikiAvatarResult;
  expiresAt: number;
}

interface GlobalWithWikiCache {
  __gtlWikiAvatarCache?: Map<string, CacheEntry>;
}

const g = globalThis as typeof globalThis & GlobalWithWikiCache;

function getCache(): Map<string, CacheEntry> {
  if (!g.__gtlWikiAvatarCache) {
    g.__gtlWikiAvatarCache = new Map<string, CacheEntry>();
  }
  return g.__gtlWikiAvatarCache;
}

export function clearWikiAvatarCache(): void {
  getCache().clear();
}

function getCachedAvatar(key: string): WikiAvatarResult | undefined {
  const cache = getCache();
  const entry = cache.get(key);
  if (!entry) return undefined;
  if (Date.now() >= entry.expiresAt) {
    cache.delete(key);
    return undefined;
  }
  // Refresh LRU order on hit.
  cache.delete(key);
  cache.set(key, entry);
  return entry.value;
}

function setCachedAvatar(key: string, value: WikiAvatarResult): void {
  const cache = getCache();
  if (cache.has(key)) {
    cache.delete(key);
  }
  while (cache.size >= MAX_CACHE_ENTRIES) {
    const oldestKey = cache.keys().next().value;
    if (oldestKey === undefined) break;
    cache.delete(oldestKey);
  }
  const ttl = value.avatar_url ? CACHE_HIT_TTL_MS : CACHE_MISS_TTL_MS;
  cache.set(key, { value, expiresAt: Date.now() + ttl });
}

/**
 * Validates that a Content-Type header represents an allowed safe raster image.
 * Explicitly rejects image/svg+xml, text/html, and other non-raster MIME types.
 */
export function normalizeAllowedImageMime(
  contentType: string | null | undefined,
): string | null {
  if (typeof contentType !== "string") return null;
  const mime = contentType.split(";")[0]?.trim().toLowerCase() ?? "";
  if (!mime || !ALLOWED_RASTER_IMAGE_TYPES.has(mime)) return null;
  return mime;
}

/** Returns the same-origin proxy path for a trusted wiki avatar URL, or null if untrusted. */
export function buildWikiImageProxyUrl(rawUrl: unknown): string | null {
  const valid = sanitizeWikiAvatarUrl(rawUrl);
  if (!valid) return null;
  return `/api/wiki/image?url=${encodeURIComponent(valid)}`;
}

/** Strictly validates a Fandom subdomain slug (no dots, slashes, query strings, or IPs). */
export function isValidFandomSlug(slug: string): boolean {
  if (typeof slug !== "string") return false;
  return FANDOM_SLUG_REGEX.test(slug);
}

function toCompactSlug(input: string): string {
  return input.toLowerCase().replace(/[^a-z0-9]/g, "");
}

function toHyphenSlug(input: string): string {
  return input
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

/**
 * Derives candidate Fandom wiki subdomain slugs from a game title.
 * Example: "Hollow Knight: Silksong" -> ["hollowknight", "hollow-knight-silksong", ...]
 */
export function deriveFandomSlugs(gameTitle: string): string[] {
  const trimmed = gameTitle.trim();
  if (!trimmed) return [];
  if (trimmed.includes("://") || /^[\d.]+$/.test(trimmed)) return [];

  const firstSegment = trimmed.split(":")[0]?.trim() ?? "";
  const rawCandidates = [
    firstSegment ? toCompactSlug(firstSegment) : "",
    toHyphenSlug(trimmed),
    toCompactSlug(trimmed),
    firstSegment ? toHyphenSlug(firstSegment) : "",
  ];

  const unique: string[] = [];
  const seen = new Set<string>();
  for (const candidate of rawCandidates) {
    if (!candidate || seen.has(candidate) || !isValidFandomSlug(candidate)) continue;
    seen.add(candidate);
    unique.push(candidate);
    if (unique.length >= MAX_FANDOM_SLUGS) break;
  }
  return unique;
}

function toAvatarResult(rawUrl: string | null): WikiAvatarResult {
  const avatarUrl = sanitizeWikiAvatarUrl(rawUrl);
  if (!avatarUrl) return { avatar_url: null, proxy_url: null };
  return {
    avatar_url: avatarUrl,
    proxy_url: buildWikiImageProxyUrl(avatarUrl),
  };
}

interface MediaWikiPage {
  index?: number;
  thumbnail?: {
    source?: unknown;
  };
}

interface MediaWikiQueryResponse {
  query?: {
    pages?: Record<string, MediaWikiPage>;
  };
}

/** Extracts the best valid trusted thumbnail URL from a MediaWiki pageimages JSON payload. */
export function extractMediaWikiThumbnail(payload: unknown): string | null {
  if (!payload || typeof payload !== "object") return null;
  const pagesObj = (payload as MediaWikiQueryResponse).query?.pages;
  if (!pagesObj || typeof pagesObj !== "object") return null;

  const pages = Object.values(pagesObj).filter(
    (p): p is MediaWikiPage => Boolean(p && typeof p === "object"),
  );
  pages.sort((a, b) => (a.index ?? Number.MAX_SAFE_INTEGER) - (b.index ?? Number.MAX_SAFE_INTEGER));

  for (const page of pages) {
    const source = page.thumbnail?.source;
    const sanitized = sanitizeWikiAvatarUrl(source);
    if (sanitized) return sanitized;
  }
  return null;
}

function isAllowedWikiApiOrigin(rawUrl: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  if (parsed.protocol !== "https:") return false;
  if (parsed.username !== "" || parsed.password !== "" || parsed.port !== "") return false;
  const host = parsed.hostname.toLowerCase();
  if (host === "en.wikipedia.org" && parsed.pathname === "/w/api.php") return true;
  if (host.endsWith(".fandom.com") && parsed.pathname === "/api.php") {
    const slug = host.slice(0, -".fandom.com".length);
    return isValidFandomSlug(slug);
  }
  return false;
}

async function fetchWikiJson(
  url: string,
  fetchImpl: typeof fetch,
): Promise<{ ok: boolean; data: unknown | null }> {
  if (!isAllowedWikiApiOrigin(url)) {
    return { ok: false, data: null };
  }
  try {
    const res = await fetchImpl(url, {
      method: "GET",
      redirect: "error",
      signal: AbortSignal.timeout(WIKI_API_TIMEOUT_MS),
      headers: {
        "User-Agent": WIKI_USER_AGENT,
        Accept: "application/json",
      },
    });
    if (!res.ok) return { ok: false, data: null };
    const data: unknown = await res.json();
    return { ok: true, data };
  } catch {
    return { ok: false, data: null };
  }
}

async function lookupFandomWiki(
  slug: string,
  character: string,
  fetchImpl: typeof fetch,
): Promise<string | null> {
  if (!isValidFandomSlug(slug)) return null;
  const base = `https://${slug}.fandom.com/api.php`;

  const titleUrl =
    `${base}?action=query&prop=pageimages&piprop=thumbnail&pithumbsize=320` +
    `&redirects=1&format=json&titles=${encodeURIComponent(character)}`;
  const titleRes = await fetchWikiJson(titleUrl, fetchImpl);
  if (!titleRes.ok) {
    // Skip search if the wiki host itself failed / returned non-OK.
    return null;
  }
  const directHit = extractMediaWikiThumbnail(titleRes.data);
  if (directHit) return directHit;

  const searchUrl =
    `${base}?action=query&generator=search&gsrsearch=${encodeURIComponent(character)}` +
    `&gsrlimit=3&prop=pageimages&piprop=thumbnail&pithumbsize=320&format=json`;
  const searchRes = await fetchWikiJson(searchUrl, fetchImpl);
  if (!searchRes.ok) return null;
  return extractMediaWikiThumbnail(searchRes.data);
}

async function lookupWikipedia(
  game: string,
  character: string,
  fetchImpl: typeof fetch,
): Promise<string | null> {
  const base = "https://en.wikipedia.org/w/api.php";

  const titleUrl =
    `${base}?action=query&prop=pageimages&piprop=thumbnail&pithumbsize=320` +
    `&redirects=1&format=json&titles=${encodeURIComponent(character)}`;
  const titleRes = await fetchWikiJson(titleUrl, fetchImpl);
  if (titleRes.ok) {
    const directHit = extractMediaWikiThumbnail(titleRes.data);
    if (directHit) return directHit;
  }

  const searchQuery = game ? `${character} ${game}` : character;
  const searchUrl =
    `${base}?action=query&generator=search&gsrsearch=${encodeURIComponent(searchQuery)}` +
    `&gsrlimit=3&prop=pageimages&piprop=thumbnail&pithumbsize=320&format=json`;
  const searchRes = await fetchWikiJson(searchUrl, fetchImpl);
  if (!searchRes.ok) return null;
  return extractMediaWikiThumbnail(searchRes.data);
}

export async function resolveWikiAvatar(
  rawGame: string,
  rawCharacter: string,
  options?: { fetchImpl?: typeof fetch; skipCache?: boolean },
): Promise<WikiAvatarResult> {
  const game = rawGame.trim().slice(0, MAX_WIKI_QUERY_LENGTH);
  const character = rawCharacter.trim().slice(0, MAX_WIKI_QUERY_LENGTH);
  if (!character) return { avatar_url: null, proxy_url: null };

  const cacheKey = `${game.toLowerCase()}\0${character.toLowerCase()}`;
  if (!options?.skipCache) {
    const cached = getCachedAvatar(cacheKey);
    if (cached !== undefined) return cached;
  }

  const fetchImpl = options?.fetchImpl ?? fetch;
  let foundUrl: string | null = null;

  const slugs = deriveFandomSlugs(game);
  for (const slug of slugs) {
    foundUrl = await lookupFandomWiki(slug, character, fetchImpl);
    if (foundUrl) break;
  }

  if (!foundUrl) {
    foundUrl = await lookupWikipedia(game, character, fetchImpl);
  }

  const result = toAvatarResult(foundUrl);
  if (!options?.skipCache) {
    setCachedAvatar(cacheKey, result);
  }
  return result;
}
