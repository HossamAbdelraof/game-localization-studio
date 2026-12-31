//! Portable pack shared by the lab, the installer, and the translation catalog.
//!
//! A file that exists in the original game travels as a binary patch bound to
//! the original's hash, so packs never carry the game's own assets.
pub use game_translation_lab_core::{CharacterProfile, DialogueSample, sanitize_wiki_avatar_url};
use qbsdiff::{Bsdiff, Bspatch};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashSet},
    io::{Cursor, Read, Write},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

/// Upper bound for everything a pack may expand to, so a crafted archive cannot
/// exhaust memory.
const MAX_UNPACKED_BYTES: u64 = 1 << 30;
const MAX_MANIFEST_BYTES: u64 = 16 << 20;
const MAX_ZIP_RATIO_MIN_BYTES: u64 = 1_000_000;
const MAX_ZIP_RATIO: u64 = 100;
const UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const UNIX_SYMLINK_MODE: u32 = 0o120000;
const MAX_DIALOGUE_SAMPLES_PER_CHAR: usize = 10;
const MAX_DIALOGUE_SAMPLE_CHARS: usize = 600;

/// Strict allowlist of safe localization, font, image, and patch extensions.
/// `bin` is additionally allowed only when `patch` metadata is present, and
/// `rpy` is allowed only at `game/tl/<locale>/(lab_strings.rpy|lab_setup.rpy)`.
const ALLOWED_EXTENSIONS: &[&str] = &[
    "json", "csv", "po", "pot", "xml", "ini", "lang", "txt", "tsv", "locres", "pak", "assets",
    "bundle", "ress", "resource", "pck", "ttf", "otf", "woff", "woff2", "fnt", "png", "patch",
    "diff", "dat",
];

/// Explicit executable/script/archive blocklist kept alongside the allowlist.
const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe", "dll", "com", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "hta", "msi",
    "msp", "reg", "scr", "sys", "ocx", "cpl", "lnk", "asi", "jar", "py", "pyc", "pyd", "rpyc",
    "rpa",
];

/// Folder inside a game where the installer keeps the originals.
pub const BACKUP_FOLDER: &str = ".game-translation-lab-backup";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackManifest {
    pub schema_version: u32,
    pub game_id: String,
    #[serde(default)]
    pub game_title: String,
    pub game_build: Option<String>,
    pub locale: String,
    pub dialect: Option<String>,
    pub release: String,
    pub archive_sha256: String,
    pub files: Vec<PackFile>,
    #[serde(default)]
    pub characters: Vec<CharacterProfile>,
}

/// `sha256` and `size` describe the archive entry itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackFile {
    pub path: String,
    pub sha256: String,
    pub size: u64,
    /// Present when the entry is a patch for a file the game already ships.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<FilePatch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePatch {
    pub original_sha256: String,
    pub result_sha256: String,
    pub result_size: u64,
}

/// One translated game file, relative to the game folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputFile {
    pub path: String,
    /// `None` when the translation adds a file the game does not ship.
    pub original: Option<Vec<u8>>,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct PackInfo {
    pub game_title: String,
    pub game_build: Option<String>,
    pub locale: String,
    pub dialect: Option<String>,
    pub release: String,
    pub characters: Vec<CharacterProfile>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Store-independent identifier: Steam's "It Takes Two" and EA's "ItTakesTwo"
/// must find the same translation.
pub fn game_id_from_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn normalize_path(raw: &str) -> String {
    raw.replace('\\', "/")
}

fn is_unsafe_path_part(part: &str) -> bool {
    part.is_empty()
        || part.ends_with(['.', ' '])
        || part.contains(':')
        || part.chars().any(char::is_control)
        || part.to_ascii_lowercase().starts_with(BACKUP_FOLDER)
}

fn is_lab_renpy_script(lower_path: &str) -> bool {
    let parts: Vec<&str> = lower_path.split('/').collect();
    matches!(
        parts.as_slice(),
        ["game", "tl", locale, "lab_strings.rpy" | "lab_setup.rpy"]
            if !locale.is_empty() && !locale.contains("..")
    )
}

/// Validate a single pack destination path against traversal, Windows quirks,
/// the 27-extension executable blocklist, and the strict extension allowlist.
pub fn validate_target_path(raw_path: &str, is_patch: bool) -> Result<(), String> {
    if raw_path.chars().any(char::is_control) {
        return Err(format!("unsafe pack path: {raw_path}"));
    }
    let path = normalize_path(raw_path);
    if path.eq_ignore_ascii_case("manifest.json") || path.split('/').any(is_unsafe_path_part) {
        return Err(format!("unsafe pack path: {raw_path}"));
    }
    let lower = path.to_ascii_lowercase();
    let filename = lower.rsplit('/').next().unwrap_or(&lower);
    let extension = filename.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    let lab_script = is_lab_renpy_script(&lower);
    if BLOCKED_EXTENSIONS.contains(&extension) || (extension == "rpy" && !lab_script) {
        return Err(format!("packs may not contain executables: {raw_path}"));
    }
    let allowed = ALLOWED_EXTENSIONS.contains(&extension)
        || (extension == "bin" && is_patch)
        || (extension == "rpy" && lab_script);
    if !allowed {
        return Err(format!("disallowed pack file extension: {raw_path}"));
    }
    Ok(())
}

/// Reject bytes whose leading signature matches executables, installers,
/// Windows shortcuts, script shebangs, or nested ZIP/JAR archives.
pub fn scan_executable_magic(bytes: &[u8], path: &str) -> Result<(), String> {
    let matched = if bytes.starts_with(&[0x4D, 0x5A]) {
        Some("Windows PE/MZ executable")
    } else if bytes.starts_with(&[0x7F, 0x45, 0x4C, 0x46]) {
        Some("ELF executable")
    } else if bytes.starts_with(&[0xFE, 0xED, 0xFA, 0xCE])
        || bytes.starts_with(&[0xFE, 0xED, 0xFA, 0xCF])
        || bytes.starts_with(&[0xCE, 0xFA, 0xED, 0xFE])
        || bytes.starts_with(&[0xCF, 0xFA, 0xED, 0xFE])
        || bytes.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE])
    {
        Some("Mach-O executable")
    } else if bytes.starts_with(&[0x4C, 0x00, 0x00, 0x00, 0x01, 0x14, 0x02, 0x00]) {
        Some("Windows shortcut (.lnk)")
    } else if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        Some("MSI/OLE compound binary")
    } else if bytes.starts_with(b"#!") {
        Some("script shebang")
    } else if bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) {
        Some("nested ZIP/JAR archive")
    } else {
        None
    };
    if let Some(kind) = matched {
        return Err(format!("blocked {kind} signature in pack file: {path}"));
    }
    Ok(())
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn has_word_pair(line: &str, first: &str, second: &str) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(rel) = line[from..].find(first) {
        let start = from + rel;
        let end = start + first.len();
        let left_ok = start == 0 || !is_ident_char(bytes[start - 1]);
        if left_ok && end < bytes.len() && bytes[end].is_ascii_whitespace() {
            let mut j = end;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if line[j..].starts_with(second) {
                let second_end = j + second.len();
                let right_ok = second_end == bytes.len() || !is_ident_char(bytes[second_end]);
                if right_ok {
                    return true;
                }
            }
        }
        from = end;
    }
    false
}

fn has_word_token(line: &str, token: &str) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(rel) = line[from..].find(token) {
        let start = from + rel;
        let end = start + token.len();
        let left_ok = start == 0 || !is_ident_char(bytes[start - 1]);
        let right_ok = end == bytes.len() || !is_ident_char(bytes[end]);
        if left_ok && right_ok {
            return true;
        }
        from = end;
    }
    false
}

fn has_word_followed_by(line: &str, token: &str, punct: u8) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(rel) = line[from..].find(token) {
        let start = from + rel;
        let end = start + token.len();
        let left_ok = start == 0 || !is_ident_char(bytes[start - 1]);
        if left_ok {
            let mut j = end;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == punct {
                return true;
            }
        }
        from = end;
    }
    false
}

fn has_import_statement(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(rel) = line[from..].find("import") {
        let start = from + rel;
        let end = start + "import".len();
        let left_ok = start == 0 || !is_ident_char(bytes[start - 1]);
        if left_ok && end < bytes.len() && bytes[end].is_ascii_whitespace() {
            let mut j = end;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j < bytes.len() && is_ident_start(bytes[j]) {
                return true;
            }
        }
        from = end;
    }
    false
}

fn has_from_import(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(rel) = line[from..].find("from") {
        let start = from + rel;
        let end = start + "from".len();
        let left_ok = start == 0 || !is_ident_char(bytes[start - 1]);
        if left_ok && end < bytes.len() && bytes[end].is_ascii_whitespace() {
            let mut j = end;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j < bytes.len() && is_ident_start(bytes[j]) && has_word_token(&line[j..], "import") {
                return true;
            }
        }
        from = end;
    }
    false
}

fn has_init_num_python(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(rel) = line[from..].find("init") {
        let start = from + rel;
        let end = start + "init".len();
        let left_ok = start == 0 || !is_ident_char(bytes[start - 1]);
        if left_ok && end < bytes.len() && bytes[end].is_ascii_whitespace() {
            let mut j = end;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'-' {
                j += 1;
            }
            let num_start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > num_start && j < bytes.len() && bytes[j].is_ascii_whitespace() {
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if line[j..].starts_with("python") {
                    let py_end = j + "python".len();
                    if py_end == bytes.len() || !is_ident_char(bytes[py_end]) {
                        return true;
                    }
                }
            }
        }
        from = end;
    }
    false
}

fn has_translate_python(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(rel) = line[from..].find("translate") {
        let start = from + rel;
        let end = start + "translate".len();
        let left_ok = start == 0 || !is_ident_char(bytes[start - 1]);
        if left_ok && end < bytes.len() && bytes[end].is_ascii_whitespace() {
            let mut j = end;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let lang_start = j;
            while j < bytes.len() && !bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j > lang_start && j < bytes.len() && bytes[j].is_ascii_whitespace() {
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if line[j..].starts_with("python") {
                    let py_end = j + "python".len();
                    if py_end == bytes.len() || !is_ident_char(bytes[py_end]) {
                        return true;
                    }
                }
            }
        }
        from = end;
    }
    false
}

/// Static Python-injection scanner for allowed Ren'Py script files
/// (`game/tl/<locale>/lab_strings.rpy` and `lab_setup.rpy`).
pub fn scan_renpy_script(bytes: &[u8], path: &str) -> Result<(), String> {
    let lower_path = normalize_path(path).to_ascii_lowercase();
    if !lower_path.ends_with(".rpy") {
        return Ok(());
    }
    let is_lab_strings = lower_path.ends_with("/lab_strings.rpy") || lower_path == "lab_strings.rpy";
    let text = std::str::from_utf8(bytes)
        .map_err(|_| format!("invalid UTF-8 in Ren'Py script: {path}"))?;
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let lower = line.to_ascii_lowercase();
        let trimmed = lower.trim_start();
        let starts_python = trimmed == "python"
            || trimmed
                .strip_prefix("python")
                .is_some_and(|rest| rest.starts_with(|c: char| !c.is_ascii_alphanumeric() && c != '_'));
        let hit = if has_word_pair(&lower, "init", "python") {
            Some("init python")
        } else if starts_python {
            Some("python block")
        } else if has_word_pair(&lower, "python", "early") || has_word_pair(&lower, "python", "hide") {
            Some("python early/hide")
        } else if ["__import__", "__builtins__", "__subclasses__", "__globals__"]
            .iter()
            .any(|tok| has_word_token(&lower, tok))
        {
            Some("restricted Python dunder")
        } else if has_import_statement(&lower) {
            Some("import statement")
        } else if has_from_import(&lower) {
            Some("from ... import")
        } else if ["os", "sys", "shutil", "ctypes", "socket", "urllib"]
            .iter()
            .any(|m| has_word_followed_by(&lower, m, b'.'))
        {
            Some("restricted Python module")
        } else if has_word_token(&lower, "subprocess") {
            Some("subprocess")
        } else if ["eval", "exec", "compile", "open", "getattr", "setattr", "delattr", "globals", "locals"]
            .iter()
            .any(|f| has_word_followed_by(&lower, f, b'('))
        {
            Some("restricted Python builtin call")
        } else if ["renpy.run", "renpy.open_url", "renpy.call_in_new_context"]
            .iter()
            .any(|r| line.contains(r))
        {
            Some("restricted renpy call")
        } else if is_lab_strings && has_init_num_python(&lower) {
            Some("init <n> python in lab_strings.rpy")
        } else if is_lab_strings && has_translate_python(&lower) {
            Some("translate <lang> python in lab_strings.rpy")
        } else if is_lab_strings && trimmed.starts_with('$') {
            Some("python statement ($) in lab_strings.rpy")
        } else {
            None
        };
        if let Some(reason) = hit {
            return Err(format!("unsafe Ren'Py script ({reason}) at {path}:{line_no}"));
        }
    }
    Ok(())
}

fn trim_cap(value: &str, max_chars: usize) -> String {
    value.trim().chars().take(max_chars).collect()
}

fn sanitize_characters(characters: &[CharacterProfile]) -> Vec<CharacterProfile> {
    characters
        .iter()
        .map(|c| {
            let mut out = c.clone();
            out.avatar_url = out.avatar_url.as_deref().and_then(sanitize_wiki_avatar_url);
            out.dialogue_samples = out
                .dialogue_samples
                .iter()
                .filter_map(|s| {
                    let translated = trim_cap(&s.translated, MAX_DIALOGUE_SAMPLE_CHARS);
                    if translated.is_empty() {
                        return None;
                    }
                    let source = s
                        .source
                        .as_deref()
                        .map(|v| trim_cap(v, MAX_DIALOGUE_SAMPLE_CHARS))
                        .filter(|v| !v.is_empty());
                    let scene = s
                        .scene
                        .as_deref()
                        .map(|v| trim_cap(v, MAX_DIALOGUE_SAMPLE_CHARS))
                        .filter(|v| !v.is_empty());
                    Some(DialogueSample { source, translated, scene })
                })
                .take(MAX_DIALOGUE_SAMPLES_PER_CHAR)
                .collect();
            out
        })
        .collect()
}

impl PackManifest {
    /// Reject unsafe destination paths before an installer stages any file.
    pub fn validate_paths(&self) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        for file in &self.files {
            validate_target_path(&file.path, file.patch.is_some())?;
            let lower = normalize_path(&file.path).to_ascii_lowercase();
            if !seen.insert(lower) {
                return Err(format!("duplicate pack path: {}", file.path));
            }
        }
        Ok(())
    }
}

impl PackFile {
    /// Produce the installed bytes from this entry and the verified original.
    /// Re-validates the destination path, executable magic bytes, and Ren'Py
    /// script safety before returning bytes to be written to disk.
    pub fn resolve(&self, entry: &[u8], original: Option<&[u8]>) -> Result<Vec<u8>, String> {
        validate_target_path(&self.path, self.patch.is_some())?;
        scan_executable_magic(entry, &self.path)?;
        let bytes = match &self.patch {
            None => entry.to_vec(),
            Some(patch) => {
                let original = original.ok_or_else(|| format!("game file is missing: {}", self.path))?;
                if sha256_hex(original) != patch.original_sha256 {
                    return Err(format!(
                        "this translation was made for a different game version: {}",
                        self.path
                    ));
                }
                let patcher = Bspatch::new(entry).map_err(|e| format!("{}: {e}", self.path))?;
                if patch.result_size > MAX_UNPACKED_BYTES || patcher.hint_target_size() != patch.result_size
                {
                    return Err(format!("patch size mismatch: {}", self.path));
                }
                let mut patched = Vec::with_capacity(patch.result_size as usize);
                patcher
                    .apply(original, Cursor::new(&mut patched))
                    .map_err(|e| format!("{}: {e}", self.path))?;
                if sha256_hex(&patched) != patch.result_sha256 {
                    return Err(format!("patched file checksum mismatch: {}", self.path));
                }
                patched
            }
        };
        scan_executable_magic(&bytes, &self.path)?;
        scan_renpy_script(&bytes, &self.path)?;
        Ok(bytes)
    }
}

/// Parse an UTF-8 JSON manifest and validate all install destinations.
pub fn parse_manifest(bytes: &[u8]) -> Result<PackManifest, String> {
    let manifest: PackManifest = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if manifest.schema_version != 1 {
        return Err(format!(
            "unsupported pack schema version: {}",
            manifest.schema_version
        ));
    }
    manifest.validate_paths()?;
    Ok(manifest)
}

/// Build a pack archive. The same inputs always produce the same bytes.
pub fn build_pack(info: &PackInfo, files: &[OutputFile]) -> Result<Vec<u8>, String> {
    let game_id = game_id_from_title(&info.game_title);
    if game_id.is_empty() || info.locale.trim().is_empty() || info.release.trim().is_empty() {
        return Err("game title, locale and release are required".into());
    }
    let mut files: Vec<&OutputFile> = files
        .iter()
        .filter(|f| f.original.as_deref() != Some(&f.bytes))
        .collect();
    if files.is_empty() {
        return Err("no translated files to pack".into());
    }
    check_size(files.iter().map(|f| f.bytes.len() as u64))?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut entries = Vec::new();
    for file in files {
        let normalized = normalize_path(&file.path);
        validate_target_path(&normalized, file.original.is_some())?;
        scan_executable_magic(&file.bytes, &normalized)?;
        scan_renpy_script(&file.bytes, &normalized)?;
        let (data, patch) = match &file.original {
            None => (file.bytes.clone(), None),
            Some(original) => {
                let mut delta = Vec::new();
                Bsdiff::new(original, &file.bytes)
                    .compare(Cursor::new(&mut delta))
                    .map_err(|e| format!("{}: {e}", file.path))?;
                let patch = FilePatch {
                    original_sha256: sha256_hex(original),
                    result_sha256: sha256_hex(&file.bytes),
                    result_size: file.bytes.len() as u64,
                };
                (delta, Some(patch))
            }
        };
        scan_executable_magic(&data, &normalized)?;
        let meta = PackFile {
            path: normalized,
            sha256: sha256_hex(&data),
            size: data.len() as u64,
            patch,
        };
        entries.push((meta, data));
    }
    let manifest = PackManifest {
        schema_version: 1,
        game_id,
        game_title: info.game_title.trim().to_owned(),
        game_build: info.game_build.clone(),
        locale: info.locale.trim().to_owned(),
        dialect: info.dialect.clone(),
        release: info.release.trim().to_owned(),
        // An archive cannot contain its own hash; the catalog records it.
        archive_sha256: String::new(),
        files: entries.iter().map(|(meta, _)| meta.clone()).collect(),
        characters: sanitize_characters(&info.characters),
    };
    manifest.validate_paths()?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |name: &str, data: &[u8]| -> Result<(), String> {
        zip.start_file(name, SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        zip.write_all(data).map_err(|e| e.to_string())
    };
    add(
        "manifest.json",
        &serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    )?;
    for (meta, data) in &entries {
        add(&meta.path, data)?;
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}

fn check_size(mut sizes: impl Iterator<Item = u64>) -> Result<(), String> {
    match sizes.try_fold(0u64, u64::checked_add) {
        Some(total) if total <= MAX_UNPACKED_BYTES => Ok(()),
        _ => Err("pack is too large: its files add up to more than 1 GiB".into()),
    }
}

/// Open a pack and run full integrity and anti-malware validation on every entry.
pub fn read_pack(archive: &[u8]) -> Result<(PackManifest, Vec<Vec<u8>>), String> {
    let mut zip = ZipArchive::new(Cursor::new(archive)).map_err(|e| e.to_string())?;
    let mut seen_zip_entries = HashSet::new();
    let mut non_dir_entries = Vec::new();
    let mut manifest_index: Option<usize> = None;

    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| {
            let msg = e.to_string();
            if msg.to_ascii_lowercase().contains("password")
                || msg.to_ascii_lowercase().contains("encrypt")
                || msg.to_ascii_lowercase().contains("decrypt")
            {
                format!("encrypted ZIP entries are not allowed: {msg}")
            } else {
                msg
            }
        })?;
        let name = entry.name().to_owned();
        if entry.encrypted() {
            return Err(format!("encrypted ZIP entries are not allowed: {name}"));
        }
        if entry.is_symlink()
            || entry
                .unix_mode()
                .is_some_and(|mode| (mode & UNIX_FILE_TYPE_MASK) == UNIX_SYMLINK_MODE)
        {
            return Err(format!("symbolic links are not allowed in packs: {name}"));
        }
        let uncompressed = entry.size();
        let compressed = entry.compressed_size();
        if uncompressed > MAX_UNPACKED_BYTES {
            return Err(format!("pack entry is too large: {name}"));
        }
        if uncompressed > MAX_ZIP_RATIO_MIN_BYTES
            && (compressed == 0 || uncompressed / compressed > MAX_ZIP_RATIO)
        {
            return Err(format!("suspicious compression ratio: {name}"));
        }
        if entry.is_dir() || name.ends_with('/') {
            let norm_dir = normalize_path(&name);
            if name.chars().any(char::is_control)
                || norm_dir.split('/').any(|p| p == ".." || p.contains(':'))
            {
                return Err(format!("unsafe directory entry in pack: {name}"));
            }
            if compressed != 0 || uncompressed != 0 {
                return Err(format!("directory entry must not carry data: {name}"));
            }
            continue;
        }
        let normalized = normalize_path(&name);
        let lower = normalized.to_ascii_lowercase();
        if !seen_zip_entries.insert(lower.clone()) {
            return Err(format!("duplicate archive entry: {name}"));
        }
        if lower == "manifest.json" {
            if uncompressed > MAX_MANIFEST_BYTES {
                return Err("manifest.json is too large".into());
            }
            manifest_index = Some(i);
        } else {
            non_dir_entries.push((name, lower));
        }
    }

    let manifest_index = manifest_index
        .ok_or_else(|| "not a translation pack: manifest.json is missing".to_owned())?;
    let mut raw = Vec::new();
    zip.by_index(manifest_index)
        .map_err(|e| e.to_string())?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("manifest.json is too large".into());
    }
    let manifest = parse_manifest(&raw)?;
    // Both what is unpacked and what the patches expand to.
    check_size(manifest.files.iter().map(|f| f.size))?;
    check_size(
        manifest
            .files
            .iter()
            .map(|f| f.patch.as_ref().map_or(f.size, |p| p.result_size)),
    )?;

    let declared: HashSet<String> = manifest
        .files
        .iter()
        .map(|f| normalize_path(&f.path).to_ascii_lowercase())
        .collect();
    for (orig_name, lower_name) in &non_dir_entries {
        if !declared.contains(lower_name) {
            return Err(format!("unexpected unmanifested file in pack: {orig_name}"));
        }
    }

    let mut entries = Vec::with_capacity(manifest.files.len());
    for item in &manifest.files {
        let entry = zip
            .by_name(&item.path)
            .map_err(|_| format!("pack file missing: {}", item.path))?;
        let mut bytes = Vec::new();
        entry
            .take(item.size + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 != item.size || sha256_hex(&bytes) != item.sha256 {
            return Err(format!("checksum mismatch: {}", item.path));
        }
        scan_executable_magic(&bytes, &item.path)?;
        scan_renpy_script(&bytes, &item.path)?;
        entries.push(bytes);
    }
    Ok((manifest, entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> PackInfo {
        PackInfo {
            game_title: "Example Game".into(),
            locale: "ar".into(),
            release: "1.0.0".into(),
            ..Default::default()
        }
    }

    fn new_file(path: &str) -> OutputFile {
        OutputFile { path: path.into(), original: None, bytes: b"data".to_vec() }
    }

    #[test]
    fn rejects_unsafe_destinations() {
        for path in [
            "data/../../game.exe", "/abs.json", "C:/x.json", "a/b.json:stream", "manifest.json",
            "version.dll", "run.BAT", "version.dll. ", "a//b",
        ] {
            assert!(build_pack(&info(), &[new_file(path)]).is_err(), "{path}");
        }
        assert!(build_pack(&info(), &[new_file("a.json"), new_file("A.json")]).is_err());
        assert!(build_pack(&info(), &[new_file("Localization/ar.json")]).is_ok());
    }

    #[test]
    fn same_game_from_different_stores_shares_an_id() {
        assert_eq!(game_id_from_title("ItTakesTwo"), game_id_from_title("It Takes Two™"));
        assert_eq!(
            game_id_from_title("Hollow Knight- Silksong"),
            game_id_from_title("Hollow Knight: Silksong")
        );
    }

    #[test]
    fn patched_files_round_trip_without_shipping_the_original() {
        let original = b"SECRET-ORIGINAL-ASSET ".repeat(500);
        let mut translated = original.clone();
        translated.splice(100..105, "مرحبا".bytes());
        let files = [
            OutputFile { path: "data/a.bin".into(), original: Some(original.clone()), bytes: translated.clone() },
            new_file("data/new.txt"),
        ];
        let archive = build_pack(&info(), &files).unwrap();
        assert_eq!(archive, build_pack(&info(), &files).unwrap());
        let (manifest, entries) = read_pack(&archive).unwrap();
        assert_eq!(manifest.game_id, "examplegame");
        assert!(entries[0].len() < 400);
        assert_eq!(manifest.files[0].resolve(&entries[0], Some(&original)).unwrap(), translated);
        assert_eq!(manifest.files[1].resolve(&entries[1], None).unwrap(), b"data");
        let wrong = manifest.files[0].resolve(&entries[0], Some(b"other version"));
        assert!(wrong.unwrap_err().contains("different game version"));
    }

    #[test]
    fn damaged_archives_are_rejected() {
        let mut archive = build_pack(&info(), &[new_file("a.txt")]).unwrap();
        assert!(read_pack(&archive[..archive.len() / 2]).is_err());
        let at = archive.windows(4).rposition(|w| w == b"data").unwrap_or(archive.len() / 3);
        archive[at] ^= 0xFF;
        assert!(read_pack(&archive).is_err());
    }

    fn raw_zip(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data, perms) in entries {
            let mut opts = SimpleFileOptions::default();
            if let Some(mode) = perms {
                opts = opts.unix_permissions(*mode);
            }
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn manifest_json_for(files: &[(&str, &[u8], Option<FilePatch>)]) -> Vec<u8> {
        let manifest = PackManifest {
            schema_version: 1,
            game_id: "examplegame".into(),
            game_title: "Example Game".into(),
            game_build: None,
            locale: "ar".into(),
            dialect: Some("egyptian_cairene".into()),
            release: "1.0.0".into(),
            archive_sha256: String::new(),
            files: files
                .iter()
                .map(|(path, data, patch)| PackFile {
                    path: (*path).into(),
                    sha256: sha256_hex(data),
                    size: data.len() as u64,
                    patch: patch.clone(),
                })
                .collect(),
            characters: Vec::new(),
        };
        serde_json::to_vec(&manifest).unwrap()
    }

    #[test]
    fn rejects_unmanifested_extra_files() {
        let data = b"hello";
        let manifest = manifest_json_for(&[("a.txt", data, None)]);
        let archive = raw_zip(&[
            ("manifest.json", &manifest, None),
            ("a.txt", data, None),
            ("hidden.txt", b"sneaky", None),
        ]);
        let err = read_pack(&archive).unwrap_err();
        assert!(err.contains("unmanifested"), "{err}");
    }

    #[test]
    fn rejects_symlinks_and_zip_bombs() {
        let data = b"hello";
        let manifest = manifest_json_for(&[("a.txt", data, None)]);
        // Build archive and mark the second central-directory entry (`a.txt`) as UNIX symlink (0o120777).
        let mut symlink_archive = raw_zip(&[
            ("manifest.json", &manifest, None),
            ("a.txt", data, None),
        ]);
        let cd_positions: Vec<usize> = symlink_archive
            .windows(4)
            .enumerate()
            .filter_map(|(i, w)| (w == [0x50, 0x4B, 0x01, 0x02]).then_some(i))
            .collect();
        assert_eq!(cd_positions.len(), 2);
        let cd = cd_positions[1];
        symlink_archive[cd + 5] = 3; // version made by: UNIX
        symlink_archive[cd + 38..cd + 42].copy_from_slice(&(0o120777u32 << 16).to_le_bytes());
        let err = read_pack(&symlink_archive).unwrap_err();
        assert!(err.contains("symbolic links"), "{err}");

        let zeros = vec![0u8; 2_000_000];
        let bomb_manifest = manifest_json_for(&[("big.txt", &zeros, None)]);
        let bomb_archive = raw_zip(&[
            ("manifest.json", &bomb_manifest, None),
            ("big.txt", &zeros, None),
        ]);
        let err = read_pack(&bomb_archive).unwrap_err();
        assert!(err.contains("compression ratio"), "{err}");
    }

    #[test]
    fn enforces_strict_extension_allowlist() {
        for bad in [
            "data/file.unknown",
            "data/noext",
            "data/json",
            "data/raw.bin",
            "game/evil.rpy",
            "game/tl/ar/other.rpy",
            "mods/payload.exe",
            "mods/hook.asi",
        ] {
            assert!(validate_target_path(bad, false).is_err(), "{bad}");
        }
        assert!(validate_target_path("data/raw.bin", true).is_ok());
        assert!(validate_target_path("game/tl/ar/lab_strings.rpy", false).is_ok());
        assert!(validate_target_path("game/tl/ar/lab_setup.rpy", false).is_ok());
        assert!(validate_target_path("Localization/ar.json", false).is_ok());
        assert!(validate_target_path("fonts/arabic.ttf", false).is_ok());
        assert!(validate_target_path("mods/ar.pak", false).is_ok());
    }

    #[test]
    fn rejects_executable_magic_bytes_disguised_as_safe_extensions() {
        let samples: &[(&str, &[u8])] = &[
            ("ar.json", b"MZ\x90\x00fakepe"),
            ("notes.txt", b"\x7FELF\x02\x01\x01\x00"),
            ("a.txt", &[0xFE, 0xED, 0xFA, 0xCE, 0x00]),
            ("b.txt", &[0xCA, 0xFE, 0xBA, 0xBE, 0x00]),
            ("c.dat", &[0x4C, 0x00, 0x00, 0x00, 0x01, 0x14, 0x02, 0x00]),
            ("d.dat", &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]),
            ("e.txt", b"#!/bin/sh\necho hi"),
            ("f.txt", &[0x50, 0x4B, 0x03, 0x04, 0x14, 0x00]),
        ];
        for (name, bytes) in samples {
            let manifest = manifest_json_for(&[(name, bytes, None)]);
            let archive = raw_zip(&[("manifest.json", &manifest, None), (name, bytes, None)]);
            let err = read_pack(&archive).unwrap_err();
            assert!(err.contains("signature"), "{name}: {err}");
            assert!(
                build_pack(&info(), &[OutputFile { path: (*name).into(), original: None, bytes: bytes.to_vec() }]).is_err(),
                "{name} should be rejected by build_pack"
            );
        }
    }

    #[test]
    fn rejects_malicious_patched_result_in_resolve() {
        let original = b"safe original game data".repeat(20);
        let mut malicious = b"MZ\x90\x00".to_vec();
        malicious.extend_from_slice(&vec![0xAA; 100]);
        let mut delta = Vec::new();
        Bsdiff::new(&original, &malicious).compare(Cursor::new(&mut delta)).unwrap();
        let file = PackFile {
            path: "data/a.bin".into(),
            sha256: sha256_hex(&delta),
            size: delta.len() as u64,
            patch: Some(FilePatch {
                original_sha256: sha256_hex(&original),
                result_sha256: sha256_hex(&malicious),
                result_size: malicious.len() as u64,
            }),
        };
        let err = file.resolve(&delta, Some(&original)).unwrap_err();
        assert!(err.contains("signature"), "{err}");
    }

    #[test]
    fn rejects_python_injection_in_renpy_scripts() {
        let path = "game/tl/ar/lab_strings.rpy";
        for bad in [
            "init python:\n    x = 1",
            "python:\n    x = 1",
            "python early:\n    x = 1",
            "python hide:\n    x = 1",
            "    old \"x\"\n    new \"__import__('os')\"",
            "import os",
            "from os import system",
            "    x = os.system('id')",
            "    x = sys.exit()",
            "    x = subprocess.Popen([])",
            "    x = shutil.rmtree('x')",
            "    x = ctypes.CDLL('a')",
            "    x = socket.socket()",
            "    x = urllib.request.urlopen('x')",
            "    x = eval('1')",
            "    x = exec('1')",
            "    x = compile('1', '', 'exec')",
            "    x = open('/etc/passwd')",
            "    renpy.run(Show('x'))",
            "    renpy.open_url('https://evil.example')",
        ] {
            let err = scan_renpy_script(bad.as_bytes(), path).unwrap_err();
            assert!(err.contains("unsafe Ren'Py script"), "{bad}: {err}");
        }
        // Standard Studio-generated Ren'Py files (including ordinary English "from") must pass cleanly.
        let valid_strings = "translate ar strings:\n\n    old \"I came from the village.\"\n    new \"جئت من القرية.\"\n";
        let valid_setup = "init 999 python:\n    config.language = \"ar\"\n    config.rtl = True\n\ntranslate ar style default:\n    font \"tl/ar/lab_font.ttf\"\n\ntranslate ar python:\n    gui.text_font = \"tl/ar/lab_font.ttf\"\n";
        assert!(scan_renpy_script(valid_strings.as_bytes(), "game/tl/ar/lab_strings.rpy").is_ok());
        assert!(scan_renpy_script(valid_setup.as_bytes(), "game/tl/ar/lab_setup.rpy").is_ok());

        // Bypasses specifically blocked inside lab_strings.rpy:
        for bad in [
            "init -1 python:\n    x = 1",
            "init 999 python:\n    x = 1",
            "translate ar python:\n    x = 1",
            "    $ x = 1",
            "$x = 1",
        ] {
            let err = scan_renpy_script(bad.as_bytes(), path).unwrap_err();
            assert!(err.contains("unsafe Ren'Py script"), "lab_strings {bad}: {err}");
        }

        // Reflection / dunder sandbox escapes blocked in ALL .rpy files (including lab_setup.rpy):
        let setup_path = "game/tl/ar/lab_setup.rpy";
        for bad in [
            "init 999 python:\n    x = __builtins__",
            "init 999 python:\n    x = ().__class__.__base__.__subclasses__()",
            "init 999 python:\n    x = f.__globals__",
            "init 999 python:\n    x = getattr(config, 'x')",
            "init 999 python:\n    setattr(config, 'x', 1)",
            "init 999 python:\n    delattr(config, 'x')",
            "init 999 python:\n    x = globals()",
            "init 999 python:\n    x = locals()",
        ] {
            let err = scan_renpy_script(bad.as_bytes(), setup_path).unwrap_err();
            assert!(err.contains("unsafe Ren'Py script"), "lab_setup {bad}: {err}");
        }

        // Directory entry traversal and non-empty directory payload rejected.
        let ok_data = b"hello";
        let dir_manifest = manifest_json_for(&[("a.txt", ok_data, None)]);
        let bad_dir_traversal = {
            let mut z = ZipWriter::new(Cursor::new(Vec::new()));
            let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            z.start_file("manifest.json", stored).unwrap();
            z.write_all(&dir_manifest).unwrap();
            z.start_file("a.txt", stored).unwrap();
            z.write_all(ok_data).unwrap();
            z.add_directory("safe/../", stored).unwrap();
            z.finish().unwrap().into_inner()
        };
        assert!(read_pack(&bad_dir_traversal).unwrap_err().contains("unsafe directory"));
        let bad_dir_payload = raw_zip(&[
            ("manifest.json", &dir_manifest, None),
            ("a.txt", ok_data, None),
            ("folder/", b"sneaky", None),
        ]);
        assert!(read_pack(&bad_dir_payload).unwrap_err().contains("must not carry data"));
        // Verify full archive read rejects malicious Ren'Py script.
        let manifest = manifest_json_for(&[(path, b"init python:\n    pass", None)]);
        let archive = raw_zip(&[("manifest.json", &manifest, None), (path, b"init python:\n    pass", None)]);
        assert!(read_pack(&archive).unwrap_err().contains("unsafe Ren'Py script"));
    }

    #[test]
    fn rejects_encrypted_entries() {
        let data = b"hello";
        let manifest = manifest_json_for(&[("a.txt", data, None)]);
        let mut archive = raw_zip(&[("manifest.json", &manifest, None), ("a.txt", data, None)]);
        // Flip bit 0 (encrypted) in both local file header and central directory header for manifest.json.
        archive[6] |= 0x01;
        if let Some(cd) = archive.windows(4).position(|w| w == [0x50, 0x4B, 0x01, 0x02]) {
            archive[cd + 8] |= 0x01;
        }
        let err = read_pack(&archive).unwrap_err();
        assert!(err.to_ascii_lowercase().contains("encrypt"), "{err}");
    }

    #[test]
    fn round_trips_avatar_url_and_dialogue_samples_and_sanitizes_untrusted() {
        let mut pack_info = info();
        pack_info.characters = vec![
            CharacterProfile {
                id: "hornet".into(),
                source_names: vec!["Hornet".into()],
                localized_name: Some("هورنيت".into()),
                avatar_url: Some("https://static.wikia.nocookie.net/silksong/images/a/a1/Hornet.png".into()),
                dialogue_samples: vec![DialogueSample {
                    source: Some("  Step aside.  ".into()),
                    translated: "  وسّع يا عم.  ".into(),
                    scene: Some("Bonebottom".into()),
                }],
                ..Default::default()
            },
            CharacterProfile {
                id: "shady".into(),
                avatar_url: Some("https://evil.example/track.png".into()),
                dialogue_samples: vec![DialogueSample {
                    source: Some("Ignored".into()),
                    translated: "   ".into(),
                    scene: None,
                }],
                ..Default::default()
            },
        ];
        let archive = build_pack(&pack_info, &[new_file("Localization/ar.json")]).unwrap();
        let (manifest, _) = read_pack(&archive).unwrap();
        assert_eq!(
            manifest.characters[0].avatar_url.as_deref(),
            Some("https://static.wikia.nocookie.net/silksong/images/a/a1/Hornet.png")
        );
        assert_eq!(manifest.characters[0].dialogue_samples.len(), 1);
        assert_eq!(manifest.characters[0].dialogue_samples[0].translated, "وسّع يا عم.");
        assert_eq!(manifest.characters[0].dialogue_samples[0].source.as_deref(), Some("Step aside."));
        assert_eq!(manifest.characters[1].avatar_url, None);
        assert!(manifest.characters[1].dialogue_samples.is_empty());

        // Older manifest without avatar_url / dialogue_samples still parses cleanly.
        let legacy = r#"{
            "schema_version": 1,
            "game_id": "fixture",
            "game_title": "Fixture",
            "game_build": null,
            "locale": "ar",
            "dialect": null,
            "release": "1.0",
            "archive_sha256": "",
            "files": [{"path": "Localization/ar.json", "sha256": "abc", "size": 4}],
            "characters": [{
                "id": "lena",
                "source_names": ["Lena"],
                "localized_name": "لينا",
                "gender": "female",
                "accent_id": null,
                "groups": [],
                "register": null,
                "personality": null,
                "preferred_terms": [],
                "avoid": [],
                "examples": []
            }]
        }"#.as_bytes();
        let parsed = parse_manifest(legacy).unwrap();
        assert_eq!(parsed.characters[0].avatar_url, None);
        assert!(parsed.characters[0].dialogue_samples.is_empty());
    }
}
