import assert from "node:assert/strict";
import test from "node:test";
import { sanitizeWikiAvatarUrl } from "../lib/pack-validator";
import {
  buildWikiImageProxyUrl,
  clearWikiAvatarCache,
  deriveFandomSlugs,
  extractMediaWikiThumbnail,
  isValidFandomSlug,
  normalizeAllowedImageMime,
  resolveWikiAvatar,
} from "../lib/wiki-avatar";

test("deriveFandomSlugs produces expected slugs for game titles and rejects URLs/IPs", () => {
  const silksong = deriveFandomSlugs("Hollow Knight: Silksong");
  assert.ok(silksong.includes("hollowknight"), `missing hollowknight in ${silksong}`);
  assert.ok(
    silksong.includes("hollow-knight-silksong"),
    `missing hollow-knight-silksong in ${silksong}`,
  );
  assert.equal(silksong[0], "hollowknight");
  assert.equal(silksong[1], "hollow-knight-silksong");

  const hades = deriveFandomSlugs("Hades");
  assert.deepEqual(hades, ["hades"]);

  const itTakesTwo = deriveFandomSlugs("It Takes Two");
  assert.ok(itTakesTwo.includes("ittakestwo"));
  assert.ok(itTakesTwo.includes("it-takes-two"));

  assert.deepEqual(deriveFandomSlugs(""), []);
  assert.deepEqual(deriveFandomSlugs("https://evil.com/path"), []);
  assert.deepEqual(deriveFandomSlugs("127.0.0.1"), []);
});

test("isValidFandomSlug strictly rejects dots, slashes, query strings, ports, and IPs", () => {
  assert.equal(isValidFandomSlug("hollowknight"), true);
  assert.equal(isValidFandomSlug("hollow-knight-silksong"), true);
  assert.equal(isValidFandomSlug("h2"), true);

  for (const bad of [
    "",
    "a",
    "-leading",
    "UPPER",
    "evil.com",
    "evil/path",
    "slug?query=1",
    "slug#frag",
    "slug:443",
    "127.0.0.1",
    "169.254.169.254",
    "[::1]",
    "a".repeat(50),
    "has space",
  ]) {
    assert.equal(isValidFandomSlug(bad), false, `expected slug to be rejected: ${bad}`);
  }
});

test("normalizeAllowedImageMime accepts only safe raster image types", () => {
  assert.equal(normalizeAllowedImageMime("image/png"), "image/png");
  assert.equal(normalizeAllowedImageMime("image/jpeg; charset=utf-8"), "image/jpeg");
  assert.equal(normalizeAllowedImageMime("IMAGE/WEBP"), "image/webp");
  assert.equal(normalizeAllowedImageMime("image/gif"), "image/gif");
  assert.equal(normalizeAllowedImageMime("image/avif; quality=80"), "image/avif");

  for (const bad of [
    null,
    undefined,
    "",
    "image/svg+xml",
    "image/svg+xml; charset=utf-8",
    "text/html",
    "application/javascript",
    "application/octet-stream",
    "image/x-icon",
  ]) {
    assert.equal(normalizeAllowedImageMime(bad), null, `expected MIME to be rejected: ${bad}`);
  }
});

test("sanitizeWikiAvatarUrl and buildWikiImageProxyUrl enforce strict host/scheme/port rules", () => {
  const wikimedia =
    "https://upload.wikimedia.org/wikipedia/commons/thumb/a/a9/Example.jpg/320px-Example.jpg";
  const thumbWikimedia =
    "https://thumb.wikimedia.org/wikipedia/commons/thumb/3/39/Persephone_Hades_BM_Vase_E82_%28cropped%29.jpg/330px-Persephone_Hades_BM_Vase_E82_%28cropped%29.jpg?utm_source=en.wikipedia.org&utm_campaign=api&utm_content=thumbnail";
  const fandom =
    "https://static.wikia.nocookie.net/hollowknight/images/a/a1/Hornet.png/revision/latest";

  assert.equal(sanitizeWikiAvatarUrl(wikimedia), wikimedia);
  assert.equal(sanitizeWikiAvatarUrl(thumbWikimedia), thumbWikimedia);
  assert.equal(
    buildWikiImageProxyUrl(wikimedia),
    `/api/wiki/image?url=${encodeURIComponent(wikimedia)}`,
  );
  assert.equal(
    buildWikiImageProxyUrl(thumbWikimedia),
    `/api/wiki/image?url=${encodeURIComponent(thumbWikimedia)}`,
  );
  assert.equal(
    buildWikiImageProxyUrl(fandom),
    `/api/wiki/image?url=${encodeURIComponent(fandom)}`,
  );

  for (const bad of [
    "http://upload.wikimedia.org/a.png",
    "https://evil.com/a.png",
    "https://upload.wikimedia.org:8443/a.png",
    "https://user:pass@upload.wikimedia.org/a.png",
    "https://upload.wikimedia.org.evil.com/a.png",
    "https://127.0.0.1/a.png",
    "javascript:alert(1)",
    "data:image/png;base64,AAAA",
    `https://upload.wikimedia.org/${"a".repeat(520)}`,
  ]) {
    assert.equal(sanitizeWikiAvatarUrl(bad), null, `expected URL to be rejected: ${bad}`);
    assert.equal(buildWikiImageProxyUrl(bad), null, `expected proxy URL to be null: ${bad}`);
  }
});

test("extractMediaWikiThumbnail picks lowest index trusted URL and ignores untrusted hosts", () => {
  const trusted = "https://static.wikia.nocookie.net/hollowknight/images/h/h1/Hornet.png";
  const payload = {
    query: {
      pages: {
        "2": { index: 2, thumbnail: { source: trusted } },
        "1": { index: 1, thumbnail: { source: "https://evil.example/hornet.png" } },
        "3": { index: 3, thumbnail: { source: "http://upload.wikimedia.org/insecure.png" } },
      },
    },
  };
  assert.equal(extractMediaWikiThumbnail(payload), trusted);
  assert.equal(extractMediaWikiThumbnail({ query: { pages: {} } }), null);
  assert.equal(extractMediaWikiThumbnail(null), null);
});

test("resolveWikiAvatar uses Fandom first, caches results, and falls back to Wikipedia", async () => {
  clearWikiAvatarCache();
  const fandomImg = "https://static.wikia.nocookie.net/hollowknight/images/1/12/Hornet.png";
  const calls: string[] = [];

  const mockFandomFetch: typeof fetch = async (input) => {
    const url = String(input);
    calls.push(url);
    return new Response(
      JSON.stringify({
        query: {
          pages: {
            "10": { pageid: 10, title: "Hornet", thumbnail: { source: fandomImg } },
          },
        },
      }),
      { status: 200, headers: { "Content-Type": "application/json" } },
    );
  };

  const first = await resolveWikiAvatar("Hollow Knight: Silksong", "Hornet", {
    fetchImpl: mockFandomFetch,
  });
  assert.deepEqual(first, {
    avatar_url: fandomImg,
    proxy_url: `/api/wiki/image?url=${encodeURIComponent(fandomImg)}`,
  });
  assert.equal(calls.length, 1);
  assert.ok(calls[0].startsWith("https://hollowknight.fandom.com/api.php?"));

  // Second call should hit cache without calling fetch again.
  const cached = await resolveWikiAvatar("Hollow Knight: Silksong", "Hornet", {
    fetchImpl: mockFandomFetch,
  });
  assert.deepEqual(cached, first);
  assert.equal(calls.length, 1);

  // Missing Fandom results should fall back to English Wikipedia.
  const wikiImg = "https://upload.wikimedia.org/wikipedia/commons/thumb/a/a9/Example.jpg/320px-Example.jpg";
  const fallbackCalls: string[] = [];
  const mockFallbackFetch: typeof fetch = async (input) => {
    const url = String(input);
    fallbackCalls.push(url);
    if (url.startsWith("https://en.wikipedia.org/w/api.php?")) {
      return new Response(
        JSON.stringify({
          query: { pages: { "99": { thumbnail: { source: wikiImg } } } },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    }
    return new Response("Not Found", { status: 404 });
  };

  const fallback = await resolveWikiAvatar("Unknown Indie Game", "Hero", {
    fetchImpl: mockFallbackFetch,
    skipCache: true,
  });
  assert.deepEqual(fallback, {
    avatar_url: wikiImg,
    proxy_url: `/api/wiki/image?url=${encodeURIComponent(wikiImg)}`,
  });
  assert.ok(fallbackCalls.some((u) => u.startsWith("https://en.wikipedia.org/w/api.php?")));
});
