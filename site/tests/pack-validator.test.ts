import assert from "node:assert/strict";
import test from "node:test";
import zlib from "node:zlib";
import { buildZipArchive } from "../lib/demo-data";
import {
  BLOCKED_EXTENSIONS,
  MAX_ARCHIVE_BYTES,
  MAX_UNPACKED_BYTES,
  PackValidationError,
  gameIdFromTitle,
  inferEngine,
  sha256Hex,
  validatePackZip,
  validatePaths,
} from "../lib/pack-validator";
import type { PackManifest } from "../lib/types";

function makePack(
  files: { path: string; content: string | Buffer; compress?: boolean }[],
  overrides: Partial<PackManifest> = {},
): Buffer {
  const entries = files.map((f) => {
    const data = Buffer.isBuffer(f.content) ? f.content : Buffer.from(f.content, "utf8");
    return {
      name: f.path,
      data,
      compress: f.compress,
      meta: {
        path: f.path,
        sha256: sha256Hex(data),
        size: data.length,
      },
    };
  });

  const manifest: PackManifest = {
    schema_version: 1,
    game_id: "examplegame",
    game_title: "Example Game",
    locale: "ar",
    release: "1.0.0",
    files: entries.map((e) => e.meta),
    ...overrides,
  };

  return buildZipArchive([
    { name: "manifest.json", data: Buffer.from(JSON.stringify(manifest), "utf8") },
    ...entries.map((e) => ({ name: e.name, data: e.data, compress: e.compress })),
  ]);
}

test("valid ZIP pack passes validation (store and deflate)", () => {
  const longText = "مرحبا بالعالم! ".repeat(80);
  const zip = makePack([
    { path: "Localization/ar.json", content: '{"hi":"مرحبا"}', compress: false },
    { path: "Localization/dialogue.xml", content: longText, compress: true },
  ], {
    dialect: "egyptian_cairene",
    characters: [{ name: "Hero", dialect: "direct_arabic", group: "Party" }],
  });

  const result = validatePackZip(zip);
  assert.equal(result.manifest.game_id, "examplegame");
  assert.equal(result.manifest.files.length, 2);
  assert.equal(result.manifest.characters?.length, 1);
  assert.equal(result.archiveBytes, zip.length);
  assert.equal(result.sha256, sha256Hex(zip));
  assert.equal(result.inferredEngine, "Text / Custom");
});

test("rejects all 27 blocked executable/script extensions case-insensitively", () => {
  assert.equal(BLOCKED_EXTENSIONS.size, 27);
  for (const ext of BLOCKED_EXTENSIONS) {
    assert.throws(
      () => validatePaths([{ path: `payload/bad.${ext}` }]),
      PackValidationError,
      `expected .${ext} to be rejected`,
    );
    assert.throws(
      () => validatePaths([{ path: `payload/BAD.${ext.toUpperCase()}` }]),
      PackValidationError,
      `expected .${ext.toUpperCase()} to be rejected`,
    );
  }
});

test("enforces Ren'Py .rpy allowlist strictly", () => {
  assert.doesNotThrow(() =>
    validatePaths([
      { path: "game/tl/ar/lab_strings.rpy" },
      { path: "game/tl/ar_EG/lab_setup.rpy" },
    ]),
  );

  for (const badPath of [
    "game/script.rpy",
    "game/tl/ar/evil.rpy",
    "game/tl/ar/sub/lab_strings.rpy",
    "other/tl/ar/lab_strings.rpy",
    "game/tl/ar/lab_strings.rpyc",
  ]) {
    assert.throws(
      () => validatePaths([{ path: badPath }]),
      PackValidationError,
      `expected ${badPath} to be rejected`,
    );
  }
});

test("rejects path traversal, reserved segments, and case-insensitive duplicates", () => {
  for (const badPath of [
    "data/../../game.exe",
    "data/../escape.txt",
    "/abs.json",
    "C:/x.json",
    "a/b.json:stream",
    "manifest.json",
    "MANIFEST.JSON",
    "file.txt.",
    "file.txt ",
    "a//b.json",
    ".game-translation-lab-backup/original.txt",
    "sub/.game-translation-lab-backup-2/a.txt",
  ]) {
    assert.throws(
      () => validatePaths([{ path: badPath }]),
      PackValidationError,
      `expected unsafe path ${badPath} to be rejected`,
    );
  }

  assert.throws(
    () => validatePaths([{ path: "a.json" }, { path: "A.json" }]),
    /duplicate pack path/,
  );
  assert.throws(
    () => validatePaths([{ path: "a\\b.json" }, { path: "a/B.json" }]),
    /duplicate pack path/,
  );
});

test("rejects missing manifest, invalid schema, and unsafe game_id/locale", () => {
  const noManifest = buildZipArchive([{ name: "a.txt", data: Buffer.from("hi") }]);
  assert.throws(() => validatePackZip(noManifest), /manifest\.json is missing/);

  assert.throws(
    () => validatePackZip(makePack([{ path: "a.txt", content: "ok" }], { schema_version: 2 })),
    /unsupported pack schema version/,
  );

  assert.throws(
    () => validatePackZip(makePack([{ path: "a.txt", content: "ok" }], { game_id: "bad/id" })),
    /game_id/,
  );

  assert.throws(
    () => validatePackZip(makePack([{ path: "a.txt", content: "ok" }], { locale: "../ar" })),
    /locale/,
  );

  const emptyFilesZip = buildZipArchive([
    {
      name: "manifest.json",
      data: Buffer.from(
        JSON.stringify({
          schema_version: 1,
          game_id: "test",
          game_title: "Test",
          locale: "ar",
          release: "1",
          files: [],
        }),
      ),
    },
  ]);
  assert.throws(() => validatePackZip(emptyFilesZip), /required/);
});

test("rejects checksum mismatch, truncated ZIP, and corrupt CRC", () => {
  const wrongHashZip = makePack([{ path: "a.txt", content: "hello" }], {
    files: [
      {
        path: "a.txt",
        sha256: "0".repeat(64),
        size: 5,
      },
    ],
  });
  assert.throws(() => validatePackZip(wrongHashZip), /checksum mismatch/);

  const valid = makePack([{ path: "a.txt", content: "hello world" }]);
  assert.throws(() => validatePackZip(valid.subarray(0, Math.floor(valid.length / 2))), /ZIP/);

  const corrupted = Buffer.from(valid);
  const idx = corrupted.indexOf(Buffer.from("hello world"));
  assert.ok(idx > 0);
  corrupted[idx] ^= 0xff;
  assert.throws(() => validatePackZip(corrupted), /CRC mismatch/);
});

test("blocks oversized archives (413), unpacked >1 GiB, and zip-bomb expansion", () => {
  const huge = Buffer.alloc(MAX_ARCHIVE_BYTES + 1);
  assert.throws(
    () => validatePackZip(huge),
    (err: unknown) => err instanceof PackValidationError && err.status === 413,
  );

  const overUnpacked = makePack([{ path: "a.txt", content: "tiny" }], {
    files: [
      {
        path: "a.txt",
        sha256: sha256Hex("tiny"),
        size: MAX_UNPACKED_BYTES + 1,
      },
    ],
  });
  assert.throws(() => validatePackZip(overUnpacked), /1 GiB/);

  const overPatched = makePack([{ path: "a.txt", content: "tiny" }], {
    files: [
      {
        path: "a.txt",
        sha256: sha256Hex("tiny"),
        size: 4,
        patch: {
          original_sha256: "1".repeat(64),
          result_sha256: "2".repeat(64),
          result_size: MAX_UNPACKED_BYTES + 1,
        },
      },
    ],
  });
  assert.throws(() => validatePackZip(overPatched), /1 GiB/);

  // Zip bomb test: compressed payload expands to 200 KiB while manifest claims size = 10.
  const bombData = Buffer.alloc(200_000, 0x41);
  const bombDeflated = zlib.deflateRawSync(bombData);
  assert.ok(bombDeflated.length < 1000);
  const bombZip = buildZipArchive([
    {
      name: "manifest.json",
      data: Buffer.from(
        JSON.stringify({
          schema_version: 1,
          game_id: "bomb",
          game_title: "Bomb",
          locale: "ar",
          release: "1",
          files: [{ path: "big.txt", sha256: sha256Hex(bombData), size: 10 }],
        }),
      ),
    },
    { name: "big.txt", data: bombData, compress: true },
  ]);
  assert.throws(() => validatePackZip(bombZip), /limit|size|checksum/i);
});

test("gameIdFromTitle and inferEngine match Rust conventions", () => {
  assert.equal(gameIdFromTitle("ItTakesTwo"), gameIdFromTitle("It Takes Two™"));
  assert.equal(
    gameIdFromTitle("Hollow Knight- Silksong"),
    gameIdFromTitle("Hollow Knight: Silksong"),
  );

  assert.equal(inferEngine([{ path: "Game/Content/Localization/ar/Game.locres" }]), "Unreal");
  assert.equal(inferEngine([{ path: "Game/Content/Paks/~mods/ar_P.pak" }]), "Unreal");
  assert.equal(inferEngine([{ path: "game/tl/ar/lab_strings.rpy" }]), "Ren'Py");
  assert.equal(inferEngine([{ path: "data/Map001.json" }]), "RPG Maker");
  assert.equal(
    inferEngine([{ path: "Game_Data/StreamingAssets/ar/dialog.xml" }]),
    "Unity",
  );
  assert.equal(inferEngine([{ path: "loc/ar.po" }]), "Godot");
  assert.equal(inferEngine([{ path: "texts/ar_EG.lang" }]), "Text / Custom");
});

test("accepts Rust CharacterProfile manifests without a name field", () => {
  const rustCharacterZip = makePack([{ path: "loc/ar.txt", content: "مرحبا" }], {
    characters: [
      {
        id: "hornet",
        source_names: ["Hornet"],
        localized_name: "هورنت",
        gender: "female",
        accent_id: "direct_arabic",
        groups: ["Heroes", "Pharloom"],
        place: "Bellhart",
        register: "direct",
        personality: "نبرة مباشرة وقوية",
        preferred_terms: [],
        avoid: [],
        examples: [],
      },
      {
        id: "shakra",
        source_names: ["Shakra"],
        localized_name: null,
        gender: "female",
        accent_id: "saidi",
        groups: [],
        register: "formal-warrior",
        personality: null,
      },
    ] as unknown as PackManifest["characters"],
  });

  const result = validatePackZip(rustCharacterZip);
  assert.equal(result.manifest.characters?.length, 2);
  assert.deepEqual(result.manifest.characters?.[0], {
    name: "هورنت",
    dialect: "direct_arabic",
    group: "Heroes",
    notes: "نبرة مباشرة وقوية",
  });
  assert.deepEqual(result.manifest.characters?.[1], {
    name: "Shakra",
    dialect: "saidi",
    group: null,
    notes: "formal-warrior",
  });
});
