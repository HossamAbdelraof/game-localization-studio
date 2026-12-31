import crypto from "node:crypto";
import zlib from "node:zlib";
import type { PackCharacterEntry, PackFileEntry, PackFilePatch, PackManifest } from "./types";

/** Mirrors crates/catalog-core MAX_ARCHIVE_BYTES (under Vercel's 4.5 MB limit). */
export const MAX_ARCHIVE_BYTES = 4_400_000;

/** Mirrors crates/pack-format manifest.json cap (16 MiB). */
export const MAX_MANIFEST_BYTES = 16 * 1024 * 1024;

/** Mirrors crates/pack-format MAX_UNPACKED_BYTES (1 GiB). */
export const MAX_UNPACKED_BYTES = 1_073_741_824;

/** Folder inside a game where the installer stores backups. */
export const BACKUP_FOLDER = ".game-translation-lab-backup";

/** All 27 blocked executable/script/archive extensions from crates/pack-format. */
export const BLOCKED_EXTENSIONS: ReadonlySet<string> = new Set([
  "exe",
  "dll",
  "com",
  "bat",
  "cmd",
  "ps1",
  "vbs",
  "vbe",
  "js",
  "jse",
  "wsf",
  "hta",
  "msi",
  "msp",
  "reg",
  "scr",
  "sys",
  "ocx",
  "cpl",
  "lnk",
  "asi",
  "jar",
  "py",
  "pyc",
  "pyd",
  "rpyc",
  "rpa",
]);

const ALLOWED_LAB_RPY_FILES: ReadonlySet<string> = new Set(["lab_strings.rpy", "lab_setup.rpy"]);

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let j = 0; j < 8; j++) {
      c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[i] = c >>> 0;
  }
  return table;
})();

export function crc32(bytes: Buffer): number {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    crc = CRC32_TABLE[(crc ^ bytes[i]) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

export function sha256Hex(bytes: Buffer | Uint8Array | string): string {
  return crypto.createHash("sha256").update(bytes).digest("hex");
}

/** Store-independent identifier matching Rust game_id_from_title. */
export function gameIdFromTitle(title: string): string {
  let out = "";
  for (const ch of title) {
    if (/[\p{L}\p{N}]/u.test(ch)) {
      out += ch.toLowerCase();
    }
  }
  return out;
}

export class PackValidationError extends Error {
  status: number;

  constructor(message: string, status = 400) {
    super(message);
    this.name = "PackValidationError";
    this.status = status;
  }
}

interface ZipEntry {
  name: string;
  flags: number;
  method: number;
  crc32: number;
  compressedSize: number;
  uncompressedSize: number;
  localHeaderOffset: number;
}

function findEocdOffset(zip: Buffer): number {
  const minOffset = Math.max(0, zip.length - 65535 - 22);
  for (let offset = zip.length - 22; offset >= minOffset; offset--) {
    if (zip.readUInt32LE(offset) === 0x06054b50) {
      const commentLen = zip.readUInt16LE(offset + 20);
      if (offset + 22 + commentLen === zip.length) {
        return offset;
      }
    }
  }
  throw new PackValidationError("corrupt ZIP archive: end of central directory not found");
}

function parseZipDirectory(zip: Buffer): Map<string, ZipEntry> {
  if (zip.length < 22) {
    throw new PackValidationError("corrupt ZIP archive: file is too small");
  }
  const eocdOffset = findEocdOffset(zip);
  const diskNumber = zip.readUInt16LE(eocdOffset + 4);
  const cdDisk = zip.readUInt16LE(eocdOffset + 6);
  const entriesOnDisk = zip.readUInt16LE(eocdOffset + 8);
  const totalEntries = zip.readUInt16LE(eocdOffset + 10);
  const cdSize = zip.readUInt32LE(eocdOffset + 12);
  const cdOffset = zip.readUInt32LE(eocdOffset + 16);

  if (
    diskNumber !== 0 ||
    cdDisk !== 0 ||
    entriesOnDisk !== totalEntries ||
    entriesOnDisk === 0xffff ||
    cdSize === 0xffffffff ||
    cdOffset === 0xffffffff
  ) {
    throw new PackValidationError("unsupported ZIP archive (multi-disk or ZIP64)");
  }
  if (cdOffset + cdSize > eocdOffset) {
    throw new PackValidationError("corrupt ZIP archive: central directory out of bounds");
  }

  const entries = new Map<string, ZipEntry>();
  let pos = cdOffset;
  for (let i = 0; i < totalEntries; i++) {
    if (pos + 46 > cdOffset + cdSize || zip.readUInt32LE(pos) !== 0x02014b50) {
      throw new PackValidationError("corrupt ZIP archive: invalid central directory entry");
    }
    const flags = zip.readUInt16LE(pos + 8);
    const method = zip.readUInt16LE(pos + 10);
    const entryCrc = zip.readUInt32LE(pos + 16);
    const compressedSize = zip.readUInt32LE(pos + 20);
    const uncompressedSize = zip.readUInt32LE(pos + 24);
    const nameLen = zip.readUInt16LE(pos + 28);
    const extraLen = zip.readUInt16LE(pos + 30);
    const commentLen = zip.readUInt16LE(pos + 32);
    const localHeaderOffset = zip.readUInt32LE(pos + 42);

    const recordEnd = pos + 46 + nameLen + extraLen + commentLen;
    if (recordEnd > cdOffset + cdSize) {
      throw new PackValidationError("corrupt ZIP archive: truncated central directory entry");
    }
    if (
      compressedSize === 0xffffffff ||
      uncompressedSize === 0xffffffff ||
      localHeaderOffset === 0xffffffff
    ) {
      throw new PackValidationError("unsupported ZIP64 entry in archive");
    }
    if ((flags & 0x1) !== 0) {
      throw new PackValidationError("encrypted ZIP entries are not supported");
    }

    const name = zip.subarray(pos + 46, pos + 46 + nameLen).toString("utf8");
    if (entries.has(name)) {
      throw new PackValidationError(`duplicate ZIP entry: ${name}`);
    }
    entries.set(name, {
      name,
      flags,
      method,
      crc32: entryCrc,
      compressedSize,
      uncompressedSize,
      localHeaderOffset,
    });
    pos = recordEnd;
  }

  return entries;
}

function readZipEntry(zip: Buffer, entry: ZipEntry, maxOutputLength: number): Buffer {
  const offset = entry.localHeaderOffset;
  if (offset + 30 > zip.length || zip.readUInt32LE(offset) !== 0x04034b50) {
    throw new PackValidationError(`corrupt ZIP archive: invalid local header for ${entry.name}`);
  }
  const nameLen = zip.readUInt16LE(offset + 26);
  const extraLen = zip.readUInt16LE(offset + 28);
  const dataStart = offset + 30 + nameLen + extraLen;
  const dataEnd = dataStart + entry.compressedSize;
  if (dataEnd > zip.length) {
    throw new PackValidationError(`corrupt ZIP archive: truncated data for ${entry.name}`);
  }
  const compressed = zip.subarray(dataStart, dataEnd);

  let data: Buffer;
  if (entry.method === 0) {
    if (compressed.length > maxOutputLength) {
      throw new PackValidationError(`entry exceeds allowed size: ${entry.name}`);
    }
    data = Buffer.from(compressed);
  } else if (entry.method === 8) {
    try {
      data = zlib.inflateRawSync(compressed, { maxOutputLength });
    } catch (err) {
      const code = (err as { code?: string })?.code;
      if (code === "ERR_BUFFER_TOO_LARGE" || err instanceof RangeError) {
        throw new PackValidationError(`entry expands beyond allowed limit: ${entry.name}`);
      }
      throw new PackValidationError(`corrupt compressed data for ${entry.name}`);
    }
  } else {
    throw new PackValidationError(
      `unsupported ZIP compression method ${entry.method} for ${entry.name}`,
    );
  }

  if (crc32(data) !== entry.crc32) {
    throw new PackValidationError(`CRC mismatch in ZIP entry: ${entry.name}`);
  }

  return data;
}

export function validatePaths(files: Pick<PackFileEntry, "path">[]): void {
  const seen = new Set<string>();
  for (const file of files) {
    if (typeof file.path !== "string") {
      throw new PackValidationError("pack file path must be a string");
    }
    const normalized = file.path.replaceAll("\\", "/");
    const isUnsafePart = (part: string) =>
      part.length === 0 ||
      part.endsWith(".") ||
      part.endsWith(" ") ||
      part.includes(":") ||
      part.toLowerCase().startsWith(BACKUP_FOLDER);

    if (normalized.toLowerCase() === "manifest.json" || normalized.split("/").some(isUnsafePart)) {
      throw new PackValidationError(`unsafe pack path: ${file.path}`);
    }

    const lower = normalized.toLowerCase();
    const parts = lower.split(/[./]/);
    const extension = parts[parts.length - 1] ?? "";
    const segments = lower.split("/");
    const isAllowedLabRpy =
      segments.length === 4 &&
      segments[0] === "game" &&
      segments[1] === "tl" &&
      ALLOWED_LAB_RPY_FILES.has(segments[3]);

    if (BLOCKED_EXTENSIONS.has(extension) || (extension === "rpy" && !isAllowedLabRpy)) {
      throw new PackValidationError(`packs may not contain executables: ${file.path}`);
    }
    if (seen.has(lower)) {
      throw new PackValidationError(`duplicate pack path: ${file.path}`);
    }
    seen.add(lower);
  }
}

function isSafeNonNegativeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isSafeUrlIdentifier(value: string): boolean {
  if (!value || value.trim().length === 0) return false;
  if (value !== value.trim()) return false;
  if (value.includes("/") || value.includes("\\") || value.includes("..")) return false;
  if (/[\x00-\x1f\x7f]/.test(value)) return false;
  if (value === ".") return false;
  return true;
}

function checkTotalSize(sizes: number[]): void {
  let total = 0;
  for (const size of sizes) {
    if (!isSafeNonNegativeInteger(size)) {
      throw new PackValidationError("invalid file size in manifest");
    }
    if (size > MAX_UNPACKED_BYTES || total > MAX_UNPACKED_BYTES - size) {
      throw new PackValidationError(
        "pack is too large: its files add up to more than 1 GiB",
      );
    }
    total += size;
  }
}

function parsePatch(raw: unknown, filePath: string): PackFilePatch | null {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== "object" || Array.isArray(raw)) {
    throw new PackValidationError(`invalid patch metadata for ${filePath}`);
  }
  const obj = raw as Record<string, unknown>;
  if (typeof obj.original_sha256 !== "string" || !/^[0-9a-fA-F]{64}$/.test(obj.original_sha256)) {
    throw new PackValidationError(`invalid patch.original_sha256 for ${filePath}`);
  }
  if (typeof obj.result_sha256 !== "string" || !/^[0-9a-fA-F]{64}$/.test(obj.result_sha256)) {
    throw new PackValidationError(`invalid patch.result_sha256 for ${filePath}`);
  }
  if (!isSafeNonNegativeInteger(obj.result_size)) {
    throw new PackValidationError(`invalid patch.result_size for ${filePath}`);
  }
  return {
    original_sha256: obj.original_sha256,
    result_sha256: obj.result_sha256,
    result_size: obj.result_size,
  };
}

function firstNonEmptyString(...values: unknown[]): string | null {
  for (const val of values) {
    if (typeof val === "string" && val.trim().length > 0) {
      return val.trim();
    }
  }
  return null;
}

function parseCharacters(raw: unknown): PackCharacterEntry[] {
  if (raw === undefined || raw === null) return [];
  if (!Array.isArray(raw)) {
    throw new PackValidationError("manifest.characters must be an array");
  }
  return raw.map((item, idx) => {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      throw new PackValidationError(`invalid character entry at index ${idx}`);
    }
    const obj = item as Record<string, unknown>;
    const sourceNames = Array.isArray(obj.source_names) ? obj.source_names : [];
    const groups = Array.isArray(obj.groups) ? obj.groups : [];

    // Accept both simplified web shape ({ name, dialect, group, notes }) and
    // Rust crates/lab-core CharacterProfile ({ id, source_names, localized_name, accent_id, groups, personality, register }).
    const name = firstNonEmptyString(
      obj.name,
      obj.localized_name,
      ...sourceNames,
      obj.id,
    );
    if (!name) {
      throw new PackValidationError(`character entry at index ${idx} is missing name`);
    }

    const dialect = firstNonEmptyString(obj.dialect, obj.accent_id);
    const group = firstNonEmptyString(obj.group, ...groups);
    const notes = firstNonEmptyString(obj.notes, obj.personality, obj.register);

    return {
      name,
      dialect,
      group,
      notes,
    };
  });
}

export function parseManifest(bytes: Buffer): PackManifest {
  let decoded: string;
  try {
    decoded = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    throw new PackValidationError("manifest.json must be valid UTF-8");
  }
  let raw: unknown;
  try {
    raw = JSON.parse(decoded);
  } catch (err) {
    throw new PackValidationError(
      `invalid manifest.json: ${err instanceof Error ? err.message : "parse error"}`,
    );
  }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new PackValidationError("manifest.json must be a JSON object");
  }
  const obj = raw as Record<string, unknown>;

  if (obj.schema_version !== 1) {
    throw new PackValidationError(`unsupported pack schema version: ${String(obj.schema_version)}`);
  }
  if (typeof obj.game_id !== "string" || !isSafeUrlIdentifier(obj.game_id)) {
    throw new PackValidationError("game_id must be a non-empty URL-safe string");
  }
  if (typeof obj.game_title !== "string" || obj.game_title.trim().length === 0) {
    throw new PackValidationError("game_title is required");
  }
  if (typeof obj.locale !== "string" || !isSafeUrlIdentifier(obj.locale)) {
    throw new PackValidationError("locale must be a non-empty URL-safe string");
  }
  if (typeof obj.release !== "string") {
    throw new PackValidationError("release must be a string");
  }
  if (obj.game_build !== undefined && obj.game_build !== null && typeof obj.game_build !== "string") {
    throw new PackValidationError("game_build must be a string or null");
  }
  if (obj.dialect !== undefined && obj.dialect !== null && typeof obj.dialect !== "string") {
    throw new PackValidationError("dialect must be a string or null");
  }
  if (!Array.isArray(obj.files) || obj.files.length === 0) {
    throw new PackValidationError("game, locale and files are required");
  }

  const files: PackFileEntry[] = obj.files.map((item, idx) => {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      throw new PackValidationError(`invalid file entry at index ${idx}`);
    }
    const f = item as Record<string, unknown>;
    if (typeof f.path !== "string" || f.path.length === 0) {
      throw new PackValidationError(`file entry at index ${idx} is missing path`);
    }
    if (typeof f.sha256 !== "string" || !/^[0-9a-fA-F]{64}$/.test(f.sha256)) {
      throw new PackValidationError(`invalid sha256 for ${f.path}`);
    }
    if (!isSafeNonNegativeInteger(f.size)) {
      throw new PackValidationError(`invalid size for ${f.path}`);
    }
    const entry: PackFileEntry = {
      path: f.path,
      sha256: f.sha256,
      size: f.size,
    };
    const patch = parsePatch(f.patch, f.path);
    if (patch) {
      entry.patch = patch;
    }
    return entry;
  });

  const manifest: PackManifest = {
    schema_version: 1,
    game_id: obj.game_id,
    game_title: obj.game_title,
    locale: obj.locale,
    release: obj.release,
    game_build: (obj.game_build as string | null | undefined) ?? null,
    dialect: (obj.dialect as string | null | undefined) ?? null,
    archive_sha256: typeof obj.archive_sha256 === "string" ? obj.archive_sha256 : "",
    files,
    characters: parseCharacters(obj.characters),
  };

  validatePaths(manifest.files);
  return manifest;
}

export function inferEngine(files: Pick<PackFileEntry, "path">[]): string {
  const paths = files.map((f) => f.path.replaceAll("\\", "/").toLowerCase());
  if (paths.some((p) => p.endsWith(".locres") || p.endsWith(".pak"))) {
    return "Unreal";
  }
  if (paths.some((p) => p.includes("game/tl/"))) {
    return "Ren'Py";
  }
  if (paths.some((p) => /(^|\/)data\/[^/]+\.json$/.test(p))) {
    return "RPG Maker";
  }
  if (
    paths.some(
      (p) =>
        p.endsWith(".assets") ||
        p.endsWith(".bundle") ||
        p.includes("streamingassets"),
    )
  ) {
    return "Unity";
  }
  if (paths.some((p) => p.endsWith(".pck") || p.endsWith(".po"))) {
    return "Godot";
  }
  return "Text / Custom";
}

export interface ValidatedPack {
  manifest: PackManifest;
  sha256: string;
  archiveBytes: number;
  inferredEngine: string;
}

/**
 * Full 1:1 validation matching crates/pack-format::read_pack plus catalog archive cap.
 */
export function validatePackZip(zipBytes: Buffer): ValidatedPack {
  if (!zipBytes || zipBytes.length === 0) {
    throw new PackValidationError("archive body is empty", 400);
  }
  if (zipBytes.length > MAX_ARCHIVE_BYTES) {
    throw new PackValidationError(
      `archive exceeds maximum allowed size (${MAX_ARCHIVE_BYTES} bytes)`,
      413,
    );
  }

  const directory = parseZipDirectory(zipBytes);
  const manifestEntry = directory.get("manifest.json");
  if (!manifestEntry) {
    throw new PackValidationError("not a translation pack: manifest.json is missing");
  }
  const manifestRaw = readZipEntry(zipBytes, manifestEntry, MAX_MANIFEST_BYTES);
  const manifest = parseManifest(manifestRaw);

  checkTotalSize(manifest.files.map((f) => f.size));
  checkTotalSize(manifest.files.map((f) => (f.patch ? f.patch.result_size : f.size)));

  for (const item of manifest.files) {
    const entry = directory.get(item.path);
    if (!entry) {
      throw new PackValidationError(`pack file missing: ${item.path}`);
    }
    const maxLen = Math.min(item.size + 1, MAX_UNPACKED_BYTES);
    const data = readZipEntry(zipBytes, entry, maxLen);
    if (data.length !== item.size || sha256Hex(data) !== item.sha256) {
      throw new PackValidationError(`checksum mismatch: ${item.path}`);
    }
  }

  return {
    manifest,
    sha256: sha256Hex(zipBytes),
    archiveBytes: zipBytes.length,
    inferredEngine: inferEngine(manifest.files),
  };
}
