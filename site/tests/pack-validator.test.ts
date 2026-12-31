import assert from "node:assert/strict";
import test from "node:test";
import zlib from "node:zlib";
import { buildZipArchive } from "../lib/demo-data";
import {
  ALLOWED_EXTENSIONS,
  BLOCKED_EXTENSIONS,
  MAX_ARCHIVE_BYTES,
  MAX_UNPACKED_BYTES,
  PackValidationError,
  detectForbiddenMagic,
  gameIdFromTitle,
  inferEngine,
  sanitizeWikiAvatarUrl,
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
    "loc/ar\x00.json",
    "loc/ar\n.json",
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
    avatar_url: null,
    dialogue_samples: [],
  });
  assert.deepEqual(result.manifest.characters?.[1], {
    name: "Shakra",
    dialect: "saidi",
    group: null,
    notes: "formal-warrior",
    avatar_url: null,
    dialogue_samples: [],
  });
});

test("rejects unmanifested extra files in pack ZIP", () => {
  const manifestData = {
    schema_version: 1,
    game_id: "extrafile",
    game_title: "Extra File Test",
    locale: "ar",
    release: "1.0.0",
    files: [
      {
        path: "loc/ar.json",
        sha256: sha256Hex('{"ok":true}'),
        size: 11,
      },
    ],
  };

  const zip = buildZipArchive([
    { name: "manifest.json", data: Buffer.from(JSON.stringify(manifestData), "utf8") },
    { name: "loc/ar.json", data: Buffer.from('{"ok":true}', "utf8") },
    { name: "hidden/extra.txt", data: Buffer.from("sneaky", "utf8") },
  ]);

  assert.throws(
    () => validatePackZip(zip),
    (err: unknown) =>
      err instanceof PackValidationError &&
      err.status === 400 &&
      /unmanifested file/i.test(err.message),
  );
});

test("enforces strict extension allowlist including .bin patch rule", () => {
  assert.ok(ALLOWED_EXTENSIONS.has("json"));
  assert.ok(ALLOWED_EXTENSIONS.has("ttf"));
  assert.ok(ALLOWED_EXTENSIONS.has("locres"));
  assert.ok(!ALLOWED_EXTENSIONS.has("bin"));

  assert.throws(() => validatePaths([{ path: "data/unknown.xyz" }]), /disallowed pack file extension/);
  assert.throws(() => validatePaths([{ path: "data/README" }]), /disallowed pack file extension/);
  assert.throws(() => validatePaths([{ path: "data/payload.bin" }]), /\.bin requires patch metadata/);

  assert.doesNotThrow(() =>
    validatePaths([
      {
        path: "data/patch.bin",
        patch: {
          original_sha256: "a".repeat(64),
          result_sha256: "b".repeat(64),
          result_size: 128,
        },
      },
    ]),
  );
});

test("magic-byte scanner blocks disguised executables, shortcuts, shebangs, and nested ZIPs", () => {
  const cases: { label: string; path: string; bytes: Buffer }[] = [
    {
      label: "PE/MZ disguised as .json",
      path: "loc/fake.json",
      bytes: Buffer.from([0x4d, 0x5a, 0x90, 0x00, 0x03, 0x00]),
    },
    {
      label: "ELF disguised as .txt",
      path: "loc/fake.txt",
      bytes: Buffer.from([0x7f, 0x45, 0x4c, 0x46, 0x02, 0x01]),
    },
    {
      label: "Mach-O disguised as .txt",
      path: "loc/macho.txt",
      bytes: Buffer.from([0xcf, 0xfa, 0xed, 0xfe, 0x07, 0x00]),
    },
    {
      label: "Mach-O universal disguised as .dat",
      path: "loc/fat.dat",
      bytes: Buffer.from([0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00]),
    },
    {
      label: "Windows .lnk disguised as .txt",
      path: "loc/link.txt",
      bytes: Buffer.from([0x4c, 0x00, 0x00, 0x00, 0x01, 0x14, 0x02, 0x00]),
    },
    {
      label: "MSI/OLE compound binary disguised as .dat",
      path: "loc/msi.dat",
      bytes: Buffer.from([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]),
    },
    {
      label: "script shebang disguised as .txt",
      path: "loc/sh.txt",
      bytes: Buffer.from("#!/bin/sh\necho pwned\n", "utf8"),
    },
    {
      label: "nested ZIP disguised as .txt",
      path: "loc/nested.txt",
      bytes: Buffer.from([0x50, 0x4b, 0x03, 0x04, 0x14, 0x00]),
    },
  ];

  for (const tc of cases) {
    assert.ok(detectForbiddenMagic(tc.bytes), `expected magic detection for ${tc.label}`);
    const zip = makePack([{ path: tc.path, content: tc.bytes }]);
    assert.throws(
      () => validatePackZip(zip),
      (err: unknown) =>
        err instanceof PackValidationError &&
        err.status === 400 &&
        /forbidden executable or archive signature/i.test(err.message),
      `expected rejection for ${tc.label}`,
    );
  }
});

test("Ren'Py static scanner blocks Python injection and allows clean dialogue", () => {
  const cleanRpy = [
    "translate arabic start_abc123:",
    '    old "I came from the village."',
    '    new "جئت من القرية."',
  ].join("\n");
  assert.doesNotThrow(() =>
    validatePackZip(makePack([{ path: "game/tl/ar/lab_strings.rpy", content: cleanRpy }])),
  );

  // Clean Studio-generated lab_setup.rpy uses `init 999 python:` / `translate <lang> python:`
  const cleanSetupRpy = [
    "init 999 python:",
    '    style.default.font = "gui/Amiri-Regular.ttf"',
    "translate ar python:",
    '    config.language = "ar"',
  ].join("\n");
  assert.doesNotThrow(() =>
    validatePackZip(makePack([{ path: "game/tl/ar/lab_setup.rpy", content: cleanSetupRpy }])),
  );

  const badStringsSnippets = [
    "init python:\n    x = 1",
    "init -1 python:\n    x = 1",
    "init 999 python:\n    x = 1",
    "translate ar python:\n    x = 1",
    'translate ar x:\n    $ x = "pwned"',
    "python:\n    pass",
    "python early:\n    pass",
    "python hide:\n    pass",
    'translate arabic x:\n    $ __import__("os")',
    "translate arabic x:\n    import os",
    "translate arabic x:\n    from subprocess import Popen",
    'translate arabic x:\n    $ os.system("whoami")',
    'translate arabic x:\n    $ eval("1+1")',
    'translate arabic x:\n    $ open("secret.txt")',
    'translate arabic x:\n    $ renpy.open_url("https://evil.example")',
    "translate arabic x:\n    $ renpy.run(None)",
  ];

  for (const bad of badStringsSnippets) {
    const zip = makePack([{ path: "game/tl/ar/lab_strings.rpy", content: bad }]);
    assert.throws(
      () => validatePackZip(zip),
      (err: unknown) =>
        err instanceof PackValidationError &&
        err.status === 400 &&
        /unsafe Python\/Ren'Py construct/i.test(err.message),
      `expected malicious lab_strings.rpy to be rejected: ${bad}`,
    );
  }

  const badSetupSnippets = [
    'init 999 python:\n    getattr(__builtins__, "eval")("1+1")',
    "init 999 python:\n    x = ().__class__.__base__.__subclasses__()",
    "translate ar python:\n    x = fn.__globals__",
    "translate ar python:\n    x = subprocess",
    "translate ar python:\n    x = globals()",
  ];

  for (const bad of badSetupSnippets) {
    const zip = makePack([{ path: "game/tl/ar/lab_setup.rpy", content: bad }]);
    assert.throws(
      () => validatePackZip(zip),
      (err: unknown) =>
        err instanceof PackValidationError &&
        err.status === 400 &&
        /unsafe Python\/Ren'Py construct/i.test(err.message),
      `expected malicious lab_setup.rpy to be rejected: ${bad}`,
    );
  }
});

function findCentralEntryOffset(zip: Buffer, targetName: string): number {
  const eocdOffset = zip.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  const cdOffset = zip.readUInt32LE(eocdOffset + 16);
  const total = zip.readUInt16LE(eocdOffset + 10);
  let pos = cdOffset;
  for (let i = 0; i < total; i++) {
    const nameLen = zip.readUInt16LE(pos + 28);
    const extraLen = zip.readUInt16LE(pos + 30);
    const commentLen = zip.readUInt16LE(pos + 32);
    const name = zip.subarray(pos + 46, pos + 46 + nameLen).toString("utf8");
    if (name === targetName) return pos;
    pos += 46 + nameLen + extraLen + commentLen;
  }
  throw new Error(`entry ${targetName} not found`);
}

test("rejects encrypted entries, UNIX symlinks, and high-ratio zip bombs", () => {
  const baseZip = makePack([{ path: "loc/ar.txt", content: "hello" }]);

  // Encrypted flag (bit 0) in central directory
  const encrypted = Buffer.from(baseZip);
  const encPos = findCentralEntryOffset(encrypted, "loc/ar.txt");
  encrypted.writeUInt16LE(encrypted.readUInt16LE(encPos + 8) | 0x1, encPos + 8);
  assert.throws(() => validatePackZip(encrypted), /encrypted/i);

  // Encrypted flag (bit 0) in local file header only
  const localEncrypted = Buffer.from(baseZip);
  const localEncCdPos = findCentralEntryOffset(localEncrypted, "loc/ar.txt");
  const localOffset = localEncrypted.readUInt32LE(localEncCdPos + 42);
  localEncrypted.writeUInt16LE(localEncrypted.readUInt16LE(localOffset + 6) | 0x1, localOffset + 6);
  assert.throws(() => validatePackZip(localEncrypted), /encrypted/i);

  // UNIX symlink (S_IFLNK = 0o120000 in upper 16 bits of external attributes)
  const symlinked = Buffer.from(baseZip);
  const symPos = findCentralEntryOffset(symlinked, "loc/ar.txt");
  symlinked.writeUInt32LE((0o120777 << 16) >>> 0, symPos + 38);
  assert.throws(() => validatePackZip(symlinked), /symlink/i);

  // High compression ratio zip bomb (>1 MB uncompressed, >100x ratio)
  const hugeZeros = Buffer.alloc(1_200_000, 0x41);
  const bombZip = makePack([{ path: "loc/bomb.txt", content: hugeZeros, compress: true }]);
  assert.ok(bombZip.length < 10_000);
  assert.throws(() => validatePackZip(bombZip), /zip bomb|compression ratio/i);

  // Zero compressed size with huge uncompressed size header
  const zeroCompBomb = Buffer.from(baseZip);
  const zcPos = findCentralEntryOffset(zeroCompBomb, "loc/ar.txt");
  zeroCompBomb.writeUInt32LE(0, zcPos + 20);
  zeroCompBomb.writeUInt32LE(2_000_000, zcPos + 24);
  assert.throws(() => validatePackZip(zeroCompBomb), /zip bomb|compression ratio/i);

  // Unmanifested directory entry carrying payload bytes
  const okManifest = {
    schema_version: 1,
    game_id: "dirtest",
    game_title: "Dir Test",
    locale: "ar",
    release: "1.0.0",
    files: [{ path: "loc/ar.txt", sha256: sha256Hex("ok"), size: 2 }],
  };
  const dirWithPayload = buildZipArchive([
    { name: "manifest.json", data: Buffer.from(JSON.stringify(okManifest), "utf8") },
    { name: "loc/ar.txt", data: Buffer.from("ok", "utf8") },
    { name: "sneaky/", data: Buffer.from("payload", "utf8") },
  ]);
  assert.throws(() => validatePackZip(dirWithPayload), /unmanifested directory|unsafe/i);

  // Directory entry with traversal
  const dirTraversal = buildZipArchive([
    { name: "manifest.json", data: Buffer.from(JSON.stringify(okManifest), "utf8") },
    { name: "loc/ar.txt", data: Buffer.from("ok", "utf8") },
    { name: "../escape/", data: Buffer.alloc(0) },
  ]);
  assert.throws(() => validatePackZip(dirTraversal), /unmanifested directory|unsafe/i);
});

test("sanitizes wiki avatar_url and caps dialogue_samples", () => {
  const trusted =
    "https://upload.wikimedia.org/wikipedia/commons/thumb/a/a9/Example.jpg/320px-Example.jpg";
  const fandom =
    "https://static.wikia.nocookie.net/hollowknight/images/a/a1/Hornet.png/revision/latest";

  assert.equal(sanitizeWikiAvatarUrl(trusted), trusted);
  assert.equal(sanitizeWikiAvatarUrl(fandom), fandom);
  assert.equal(sanitizeWikiAvatarUrl("https://images.wikia.com/a/b.png"), "https://images.wikia.com/a/b.png");
  assert.equal(
    sanitizeWikiAvatarUrl("https://vignette.wikia.nocookie.net/a/b.png"),
    "https://vignette.wikia.nocookie.net/a/b.png",
  );

  // Untrusted / dangerous URLs are silently stripped to null
  assert.equal(sanitizeWikiAvatarUrl("javascript:alert(1)"), null);
  assert.equal(sanitizeWikiAvatarUrl("data:image/png;base64,AAAA"), null);
  assert.equal(sanitizeWikiAvatarUrl("http://upload.wikimedia.org/a.png"), null);
  assert.equal(sanitizeWikiAvatarUrl("https://evil-tracker.example/pixel.png"), null);
  assert.equal(sanitizeWikiAvatarUrl("https://upload.wikimedia.org/" + "a".repeat(520)), null);
  assert.equal(sanitizeWikiAvatarUrl("https://user:pass@upload.wikimedia.org/a.png"), null);

  const manySamples = Array.from({ length: 14 }, (_, i) => ({
    scene: `  Scene ${i}  `,
    source: `  ${"S".repeat(650)}  `,
    translated: `  ${"م".repeat(650)}  `,
  }));

  const zip = makePack([{ path: "loc/ar.txt", content: "مرحبا" }], {
    characters: [
      {
        name: "Hornet",
        dialect: "direct_arabic",
        avatar_url: trusted,
        dialogue_samples: manySamples,
      },
      {
        name: "TrackerTest",
        dialect: "modern_standard",
        avatar_url: "https://tracker.invalid/x.png",
        dialogue_samples: [
          { source: "hi", translated: "   " },
          { source: "   ", translated: "  أهلاً  ", scene: "Intro" },
        ],
      },
    ],
  });

  const validated = validatePackZip(zip);
  const first = validated.manifest.characters?.[0];
  assert.equal(first?.avatar_url, trusted);
  assert.equal(first?.dialogue_samples?.length, 10);
  assert.equal(first?.dialogue_samples?.[0].scene, "Scene 0");
  assert.equal(first?.dialogue_samples?.[0].source?.length, 600);
  assert.equal(first?.dialogue_samples?.[0].translated.length, 600);

  const second = validated.manifest.characters?.[1];
  assert.equal(second?.avatar_url, null);
  assert.deepEqual(second?.dialogue_samples, [
    { source: null, translated: "أهلاً", scene: "Intro" },
  ]);
});
