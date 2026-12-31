import assert from "node:assert/strict";
import test from "node:test";
import {
  getCatalogHealth,
  getLibraryPackDetail,
  getLibraryStats,
  getPackArchive,
  listDesktopPacks,
  listLibraryPacks,
  publishPack,
} from "../lib/catalog-store";
import { getDemoPacks } from "../lib/demo-data";
import { PackValidationError, sha256Hex, validatePackZip } from "../lib/pack-validator";

test("all demo pack ZIP archives pass full validatePackZip round-trip", () => {
  const packs = getDemoPacks();
  assert.ok(packs.length >= 5);

  for (const pack of packs) {
    for (const ver of pack.versions) {
      const archive = pack.archives.get(ver.version);
      assert.ok(archive, `missing archive for ${pack.item.pack_id} v${ver.version}`);
      assert.equal(archive.bytes.length, ver.archive_bytes);
      assert.equal(sha256Hex(archive.bytes), ver.sha256);

      const validated = validatePackZip(archive.bytes);
      assert.equal(validated.manifest.game_id, pack.item.game_id);
      assert.equal(validated.manifest.locale, pack.item.locale);
      assert.equal(validated.sha256, ver.sha256);
    }
  }
});

test("catalog-store operates cleanly in demo mode when DATABASE_URL is unset", async () => {
  const prevDbUrl = process.env.DATABASE_URL;
  const prevPgUrl = process.env.POSTGRES_URL;
  delete process.env.DATABASE_URL;
  delete process.env.POSTGRES_URL;

  try {
    const health = await getCatalogHealth();
    assert.equal(health.ok, true);
    assert.equal(health.mode, "demo");
    assert.equal(health.publish_enabled, false);

    const desktopAll = await listDesktopPacks();
    assert.equal(desktopAll.length, 5);
    const silksong = await listDesktopPacks({ game_id: "hollowknightsilksong" });
    assert.equal(silksong.length, 1);
    assert.equal(silksong[0].latest_version, 2);

    const lib = await listLibraryPacks({ q: "silksong", page: 1, limit: 10 });
    assert.equal(lib.mode, "demo");
    assert.equal(lib.total, 1);
    assert.equal(lib.items[0].engine, "Unity");
    assert.ok(lib.facets.engines.includes("Unreal"));
    assert.ok(lib.facets.dialects.includes("egyptian_cairene"));

    const byLocale = await listLibraryPacks({ locale: "ar-EG" });
    assert.equal(byLocale.total, 1);
    assert.equal(byLocale.items[0].game_title, "Minecraft for Windows");

    const stats = await getLibraryStats();
    assert.equal(stats.mode, "demo");
    assert.equal(stats.total_packs, 5);
    assert.equal(stats.total_games, 5);
    assert.equal(stats.total_versions, 6);

    const detail = await getLibraryPackDetail("hollowknightsilksong--ar");
    assert.ok(detail);
    assert.equal(detail.versions.length, 2);
    assert.equal(detail.versions[0].version, 2);

    const archive = await getPackArchive("hollowknightsilksong--ar", 2);
    assert.ok(archive);
    assert.equal(sha256Hex(archive.bytes), archive.sha256);

    const updatedDetail = await getLibraryPackDetail("hollowknightsilksong--ar");
    assert.equal(updatedDetail?.pack.download_count, 1);

    await assert.rejects(
      () => publishPack({ zipBytes: archive.bytes }),
      (err: unknown) => err instanceof PackValidationError && err.status === 503,
    );
  } finally {
    if (prevDbUrl !== undefined) process.env.DATABASE_URL = prevDbUrl;
    if (prevPgUrl !== undefined) process.env.POSTGRES_URL = prevPgUrl;
  }
});
