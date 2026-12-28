//! Portable pack shared by the lab, the installer, and the translation catalog.
//!
//! A file that exists in the original game travels as a binary patch bound to
//! the original's hash, so packs never carry the game's own assets.
use game_translation_lab_core::CharacterProfile;
use qbsdiff::{Bsdiff, Bspatch};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{Cursor, Read, Write},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

/// Upper bound for everything a pack may expand to, so a crafted archive cannot
/// exhaust memory.
const MAX_UNPACKED_BYTES: u64 = 1 << 30;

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

impl PackManifest {
    /// Reject unsafe destination paths before an installer stages any file.
    pub fn validate_paths(&self) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        for file in &self.files {
            let path = file.path.replace('\\', "/");
            // Windows drops trailing dots and spaces, so such a part names
            // another file than it says; this also covers `.` and `..`.
            let unsafe_part = |part: &str| {
                part.is_empty()
                    || part.ends_with(['.', ' '])
                    || part.contains(':')
                    || part.to_ascii_lowercase().starts_with(BACKUP_FOLDER)
            };
            if path.eq_ignore_ascii_case("manifest.json") || path.split('/').any(unsafe_part) {
                return Err(format!("unsafe pack path: {}", file.path));
            }
            let lower = path.to_lowercase();
            let extension = lower.rsplit(['.', '/']).next().unwrap_or_default();
            // Ren'Py scripts are Python: only the two the Lab writes may travel.
            let lab_script = matches!(
                lower.split('/').collect::<Vec<_>>()[..],
                ["game", "tl", _, "lab_strings.rpy" | "lab_setup.rpy"]
            );
            if matches!(
                extension,
                "exe" | "dll" | "com" | "bat" | "cmd" | "ps1" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "hta"
                    | "msi" | "msp" | "reg" | "scr" | "sys" | "ocx" | "cpl" | "lnk" | "asi" | "jar" | "py"
                    | "pyc" | "pyd" | "rpyc" | "rpa"
            ) || (extension == "rpy" && !lab_script)
            {
                return Err(format!("packs may not contain executables: {}", file.path));
            }
            if !seen.insert(lower) {
                return Err(format!("duplicate pack path: {}", file.path));
            }
        }
        Ok(())
    }
}

impl PackFile {
    /// Produce the installed bytes from this entry and the verified original.
    pub fn resolve(&self, entry: &[u8], original: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let Some(patch) = &self.patch else {
            return Ok(entry.to_vec());
        };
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
        let mut bytes = Vec::with_capacity(patch.result_size as usize);
        patcher
            .apply(original, Cursor::new(&mut bytes))
            .map_err(|e| format!("{}: {e}", self.path))?;
        if sha256_hex(&bytes) != patch.result_sha256 {
            return Err(format!("patched file checksum mismatch: {}", self.path));
        }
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
        let meta = PackFile {
            path: file.path.replace('\\', "/"),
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
        characters: info.characters.clone(),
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

/// Open a pack and verify every entry against the manifest.
pub fn read_pack(archive: &[u8]) -> Result<(PackManifest, Vec<Vec<u8>>), String> {
    let mut zip = ZipArchive::new(Cursor::new(archive)).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    zip.by_name("manifest.json")
        .map_err(|_| "not a translation pack: manifest.json is missing".to_owned())?
        .take(16 << 20)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    let manifest = parse_manifest(&raw)?;
    // Both what is unpacked and what the patches expand to.
    check_size(manifest.files.iter().map(|f| f.size))?;
    check_size(manifest.files.iter().map(|f| f.patch.as_ref().map_or(f.size, |p| p.result_size)))?;
    let mut entries = Vec::new();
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
}
