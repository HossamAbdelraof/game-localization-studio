//! Installer safety contracts. Platform-specific detection and file I/O live
//! behind adapters so backup policy can be tested without touching game files.
use game_translation_pack::{PackFile, PackManifest, read_pack, sha256_hex as hash};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

pub const BACKUP_FOLDER: &str = ".game-translation-lab-backup";

pub fn validate_install_pack(manifest: &PackManifest) -> Result<(), String> {
    if manifest.schema_version != 1 {
        return Err(format!(
            "unsupported pack schema version: {}",
            manifest.schema_version
        ));
    }
    manifest.validate_paths()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileState {
    pub current_sha256: String,
    pub original_sha256: Option<String>,
    pub translated_sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupDecision {
    CreateOriginalBackup,
    ReuseVerifiedOriginal,
    RefuseTranslatedFile,
    RefuseUnknownState,
}

pub fn backup_decision(state: &FileState) -> BackupDecision {
    if state.translated_sha256.as_deref() == Some(state.current_sha256.as_str()) {
        return BackupDecision::RefuseTranslatedFile;
    }
    if let Some(original) = state.original_sha256.as_deref() {
        return if original == state.current_sha256 {
            BackupDecision::ReuseVerifiedOriginal
        } else {
            BackupDecision::RefuseUnknownState
        };
    }
    BackupDecision::CreateOriginalBackup
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedLanguageFile {
    pub relative_path: PathBuf,
    pub kind: LanguageFileKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageFileKind { Json, Csv, Po, Mo, Xml, Ini, OtherText }

/// Detect common game language files without following symlinks or scanning backups.
pub fn detect_language_files(game_root: &Path) -> Result<Vec<DetectedLanguageFile>, String> {
    if !game_root.is_dir() { return Err("game folder does not exist".into()); }
    let mut stack = vec![game_root.to_path_buf()];
    let mut found = Vec::new();
    while let Some(dir) = stack.pop() {
        for item in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let item = item.map_err(|e| e.to_string())?;
            let ty = item.file_type().map_err(|e| e.to_string())?;
            if ty.is_symlink() { continue; }
            let path = item.path();
            if ty.is_dir() {
                let name = item.file_name().to_string_lossy().to_ascii_lowercase();
                if matches!(name.as_str(), ".game-translation-lab-backup" | "backup" | "backups") { continue; }
                stack.push(path);
                continue;
            }
            if found.len() >= 5_000 { return Ok(found); }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
            let kind = match ext.as_str() {
                "json" => LanguageFileKind::Json, "csv" => LanguageFileKind::Csv,
                "po" => LanguageFileKind::Po, "mo" => LanguageFileKind::Mo,
                "xml" => LanguageFileKind::Xml, "ini" => LanguageFileKind::Ini,
                "txt" if name.contains("lang") || name.contains("local") || name.contains("dialog") => LanguageFileKind::OtherText,
                _ => continue,
            };
            let relative_path = path.strip_prefix(game_root).map_err(|e| e.to_string())?.to_path_buf();
            found.push(DetectedLanguageFile { relative_path, kind });
        }
    }
    found.sort_by(|a,b| a.relative_path.cmp(&b.relative_path));
    Ok(found)
}

pub fn read_archive_manifest(archive_path: &Path) -> Result<PackManifest, String> {
    let raw = fs::read(archive_path).map_err(|e| e.to_string())?;
    read_pack(&raw).map(|(manifest, _)| manifest)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPackStatus { pub locale: String, pub release: String, pub pack_sha256: String, pub installed_files: usize }

pub fn installed_status(backup_root: &Path) -> Result<Vec<InstalledPackStatus>, String> {
    let journal = load_journal(backup_root)?;
    let mut groups: BTreeMap<(&str, &str, &str), usize> = BTreeMap::new();
    for record in journal.files.values().filter(|record| record.installed) {
        *groups.entry((&record.locale, &record.release, &record.pack_sha256)).or_default() += 1;
    }
    Ok(groups.into_iter().map(|((locale, release, pack_sha256), installed_files)| InstalledPackStatus {
        locale: locale.into(), release: release.into(), pack_sha256: pack_sha256.into(), installed_files,
    }).collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontOverridePlan { pub font_relative_path: PathBuf, pub config_relative_path: PathBuf, pub config_bytes: Vec<u8> }

#[derive(Clone, Debug)]
pub struct JsonFontConfigAdapter {
    pub game_id: String,
    pub config_relative_path: PathBuf,
    pub json_pointer: String,
    pub font_relative_path: PathBuf,
}

impl FontOverrideAdapter for JsonFontConfigAdapter {
    fn game_id(&self) -> &str { &self.game_id }
    fn can_apply(&self, game_root: &Path) -> bool {
        if validate_relative(&self.config_relative_path).is_err() || validate_relative(&self.font_relative_path).is_err() || !self.json_pointer.starts_with('/') { return false; }
        let Ok(raw) = fs::read(game_root.join(&self.config_relative_path)) else { return false };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&raw) else { return false };
        value.pointer(&self.json_pointer).is_some()
    }
    fn plan(&self, game_root: &Path, font_file: &Path) -> Result<FontOverridePlan, String> {
        if !self.can_apply(game_root) { return Err("game font config or JSON Pointer is not supported".into()); }
        let ext = font_file.extension().and_then(|v| v.to_str()).unwrap_or_default().to_ascii_lowercase();
        if !matches!(ext.as_str(), "ttf" | "otf") { return Err("font must be a .ttf or .otf file".into()); }
        let raw = fs::read(game_root.join(&self.config_relative_path)).map_err(|e| e.to_string())?;
        let mut value: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        let slot = value.pointer_mut(&self.json_pointer).ok_or("font JSON Pointer does not exist")?;
        if !slot.is_string() { return Err("font JSON Pointer must reference a string setting".into()); }
        *slot = serde_json::Value::String(self.font_relative_path.to_string_lossy().replace('\\', "/"));
        Ok(FontOverridePlan { font_relative_path: self.font_relative_path.clone(), config_relative_path: self.config_relative_path.clone(), config_bytes: serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())? })
    }
}

pub trait FontOverrideAdapter {
    fn game_id(&self) -> &str;
    fn can_apply(&self, game_root: &Path) -> bool;
    fn plan(&self, game_root: &Path, font_file: &Path) -> Result<FontOverridePlan, String>;
}

pub fn validate_font_plan(plan: &FontOverridePlan) -> Result<(), String> {
    for path in [&plan.font_relative_path, &plan.config_relative_path] {
        validate_relative(path)?;
    }
    if plan.config_bytes.is_empty() { return Err("font adapter returned an empty config".into()); }
    Ok(())
}

fn validate_relative(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() || path.components().any(|c| !matches!(c, Component::Normal(_))) { return Err(format!("unsafe target path: {}", path.display())); }
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Journal {
    files: BTreeMap<String, JournalFile>,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct JournalFile {
    /// Empty when the translation added a file the game did not have.
    original_sha256: String,
    installed_sha256: String,
    #[serde(default)]
    locale: String,
    #[serde(default)]
    release: String,
    #[serde(default)]
    pack_sha256: String,
    #[serde(default = "true_value")]
    installed: bool,
}

fn true_value() -> bool { true }

fn load_journal(backup_root: &Path) -> Result<Journal, String> {
    let path = backup_root.join("install-journal.json");
    if !path.exists() { return Ok(Journal::default()); }
    serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn save_journal(backup_root: &Path, journal: &Journal) -> Result<(), String> {
    let raw = serde_json::to_vec_pretty(journal).map_err(|e| e.to_string())?;
    replace_file(&backup_root.join("install-journal.json"), &raw)
}

/// Write beside the target and rename, so a crash never leaves half a file.
fn replace_file(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let describe = |e: std::io::Error| format!("{}: {e}", target.display());
    if let Some(parent) = target.parent() { fs::create_dir_all(parent).map_err(describe)?; }
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".gtl-staged");
    let staged = target.with_file_name(name);
    let written = fs::write(&staged, bytes).and_then(|()| fs::rename(&staged, target));
    if written.is_err() { let _ = fs::remove_file(&staged); }
    written.map_err(describe)
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The untranslated bytes of a file, or `None` when the game never had it.
fn verified_original(
    item: &PackFile,
    record: Option<&JournalFile>,
    target: &Path,
    backup: &Path,
) -> Result<Option<Vec<u8>>, String> {
    let current = read_optional(target)?;
    let current_hash = current.as_deref().map(hash).unwrap_or_default();
    let Some(record) = record else {
        if backup.exists() {
            return Err(format!("backup exists without journal; refusing to guess original: {}", item.path));
        }
        return Ok(current);
    };
    // A game update replaces files. Trust the new file as an original only when
    // no translation is installed or the pack names its exact hash.
    let named_by_pack = item.patch.as_ref().is_some_and(|p| p.original_sha256 == current_hash);
    if current_hash != record.installed_sha256 && (named_by_pack || !record.installed) {
        return Ok(current);
    }
    if current.is_some() && current_hash != record.installed_sha256 && current_hash != record.original_sha256 {
        return Err(format!("current file changed since install; refusing backup: {}", item.path));
    }
    if record.original_sha256.is_empty() { return Ok(None); }
    let original = read_optional(backup)?.filter(|bytes| hash(bytes) == record.original_sha256);
    original.map(Some).ok_or_else(|| format!("original backup checksum mismatch: {}", item.path))
}

/// Install a pack file from disk. See [`install_pack`].
pub fn install_archive(archive_path: &Path, game_root: &Path, backup_root: &Path) -> Result<usize, String> {
    install_pack(&fs::read(archive_path).map_err(|e| e.to_string())?, game_root, backup_root)
}

/// Install a validated pack, preserving each original exactly once. A game holds
/// one translation at a time: files of a previous pack are restored first. Any
/// failure puts the originals back.
pub fn install_pack(archive: &[u8], game_root: &Path, backup_root: &Path) -> Result<usize, String> {
    let (manifest, entries) = read_pack(archive)?;
    if manifest.files.is_empty() { return Err("pack contains no files".into()); }
    let pack_sha256 = hash(archive);
    let mut journal = load_journal(backup_root)?;
    // Resolve every file in memory before touching the game, so a refusal
    // cannot leave it half-installed.
    let mut staged = Vec::new();
    for (item, entry) in manifest.files.iter().zip(&entries) {
        let relative = safe_relative(&item.path)?;
        let key = relative.to_string_lossy().replace('\\', "/");
        let original = verified_original(item, journal.files.get(&key), &game_root.join(&relative), &backup_root.join(&relative))?;
        let bytes = item.resolve(entry, original.as_deref())?;
        if original.as_deref() == Some(&bytes) {
            return Err(format!("file already matches translation; original unknown: {key}"));
        }
        staged.push((key, relative, original, bytes));
    }
    let stale: Vec<String> = journal.files.iter()
        .filter(|(key, record)| record.installed && !staged.iter().any(|(new, ..)| new == *key))
        .map(|(key, _)| key.clone()).collect();
    restore_files(game_root, backup_root, &mut journal, &stale)?;
    let result = staged.iter().try_for_each(|(key, relative, original, bytes)| {
        if let Some(original) = original { replace_file(&backup_root.join(relative), original)?; }
        // Recorded before the swap: a crash in between still knows the original.
        journal.files.insert(key.clone(), JournalFile {
            original_sha256: original.as_deref().map(hash).unwrap_or_default(),
            installed_sha256: hash(bytes),
            locale: manifest.locale.clone(),
            release: manifest.release.clone(),
            pack_sha256: pack_sha256.clone(),
            installed: true,
        });
        save_journal(backup_root, &journal)?;
        replace_file(&game_root.join(relative), bytes)
    });
    if let Err(error) = result {
        return Err(match restore_originals(game_root, backup_root) {
            Ok(_) => format!("{error} (original files were restored)"),
            Err(restore) => format!("{error}; restoring the originals also failed: {restore}"),
        });
    }
    Ok(staged.len())
}

pub fn restore_originals(game_root: &Path, backup_root: &Path) -> Result<usize, String> {
    let mut journal = load_journal(backup_root)?;
    let keys: Vec<String> = journal.files.iter().filter(|(_, r)| r.installed).map(|(k, _)| k.clone()).collect();
    restore_files(game_root, backup_root, &mut journal, &keys)?;
    Ok(keys.len())
}

fn restore_files(game_root: &Path, backup_root: &Path, journal: &mut Journal, keys: &[String]) -> Result<(), String> {
    for key in keys {
        let Some(record) = journal.files.get_mut(key) else { continue };
        let relative = safe_relative(key)?;
        let target = game_root.join(&relative);
        let current = read_optional(&target)?.as_deref().map(hash).unwrap_or_default();
        if current != record.original_sha256 {
            if !current.is_empty() && current != record.installed_sha256 {
                return Err(format!("current file changed since install; refusing restore: {key}"));
            }
            if record.original_sha256.is_empty() {
                fs::remove_file(&target).map_err(|e| format!("{key}: {e}"))?;
            } else {
                let original = read_optional(&backup_root.join(&relative))?
                    .ok_or_else(|| format!("original backup missing: {key}"))?;
                if hash(&original) != record.original_sha256 {
                    return Err(format!("original backup checksum mismatch: {key}"));
                }
                replace_file(&target, &original)?;
            }
        }
        record.installed = false;
        save_journal(backup_root, journal)?;
    }
    Ok(())
}

fn safe_relative(value: &str) -> Result<PathBuf, String> {
    let path = Path::new(value);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(format!("unsafe path: {value}"));
    }
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_translation_pack::{OutputFile, PackInfo, build_pack};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let id = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("gtl-installer-{label}-{id}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_pack(path: &Path, data: &[u8], release: &str) {
        fs::write(path, pack(release, &[("Localization/ar.json", None, data)])).unwrap();
    }

    fn pack(release: &str, files: &[(&str, Option<&[u8]>, &[u8])]) -> Vec<u8> {
        let info = PackInfo { game_title: "Fixture".into(), locale: "ar".into(), release: release.into(), ..Default::default() };
        let files: Vec<OutputFile> = files.iter().map(|(path, original, bytes)| OutputFile {
            path: path.to_string(), original: original.map(<[u8]>::to_vec), bytes: bytes.to_vec(),
        }).collect();
        build_pack(&info, &files).unwrap()
    }

    #[test]
    fn never_backs_up_a_known_translation() {
        let state = FileState {
            current_sha256: "translated".into(),
            original_sha256: Some("original".into()),
            translated_sha256: Some("translated".into()),
        };
        assert_eq!(
            backup_decision(&state),
            BackupDecision::RefuseTranslatedFile
        );
    }
    #[test]
    fn reuses_only_a_verified_original() {
        let state = FileState {
            current_sha256: "original".into(),
            original_sha256: Some("original".into()),
            translated_sha256: None,
        };
        assert_eq!(
            backup_decision(&state),
            BackupDecision::ReuseVerifiedOriginal
        );
    }

    #[test]
    fn detects_language_files_and_skips_backup_tree() {
        let root = temp_dir("detect");
        fs::create_dir_all(root.join("Localization")).unwrap();
        fs::create_dir_all(root.join(".game-translation-lab-backup")).unwrap();
        fs::write(root.join("Localization/en.json"), "{}").unwrap();
        fs::write(root.join(".game-translation-lab-backup/old.json"), "{}").unwrap();
        let found = detect_language_files(&root).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].relative_path, PathBuf::from("Localization/en.json"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn install_reinstall_and_restore_keep_only_verified_original() {
        let root = temp_dir("roundtrip");
        let game = root.join("game"); let backup = game.join(".game-translation-lab-backup");
        fs::create_dir_all(game.join("Localization")).unwrap();
        let target = game.join("Localization/ar.json");
        fs::write(&target, b"original language").unwrap();
        let first = root.join("first.zip"); write_pack(&first, b"arabic translation v1", "1.0");
        assert_eq!(install_archive(&first, &game, &backup).unwrap(), 1);
        assert_eq!(fs::read(&backup.join("Localization/ar.json")).unwrap(), b"original language");
        let second = root.join("second.zip"); write_pack(&second, b"arabic translation v2", "2.0");
        assert_eq!(install_archive(&second, &game, &backup).unwrap(), 1);
        assert_eq!(fs::read(&backup.join("Localization/ar.json")).unwrap(), b"original language");
        assert_eq!(installed_status(&backup).unwrap()[0].release, "2.0");
        assert_eq!(restore_originals(&game, &backup).unwrap(), 1);
        assert_eq!(fs::read(&target).unwrap(), b"original language");
        assert!(installed_status(&backup).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_to_back_up_an_unknown_existing_translation() {
        let root = temp_dir("refuse");
        let game = root.join("game"); let backup = game.join(".game-translation-lab-backup");
        fs::create_dir_all(game.join("Localization")).unwrap();
        fs::write(game.join("Localization/ar.json"), b"same translated bytes").unwrap();
        let pack = root.join("translation.zip"); write_pack(&pack, b"same translated bytes", "1.0");
        assert!(install_archive(&pack, &game, &backup).is_err());
        assert!(!backup.join("Localization/ar.json").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn patches_and_added_files_install_update_and_restore() {
        let root = temp_dir("patch");
        let (game, backup) = (root.join("game"), root.join("game").join(BACKUP_FOLDER));
        fs::create_dir_all(game.join("data")).unwrap();
        let read = |name: &str| fs::read(game.join(name)).ok();
        fs::write(game.join("data/a.bin"), b"game v1").unwrap();

        let v1 = pack("1", &[("data/a.bin", Some(b"game v1"), b"arabic v1"), ("mods/ar.pak", None, b"pak")]);
        assert_eq!(install_pack(&v1, &game, &backup).unwrap(), 2);
        assert_eq!((read("data/a.bin"), read("mods/ar.pak")), (Some(b"arabic v1".to_vec()), Some(b"pak".to_vec())));
        assert_eq!(install_pack(&v1, &game, &backup).unwrap(), 2);

        // An update that no longer adds the pak must remove it.
        let v2 = pack("2", &[("data/a.bin", Some(b"game v1"), b"arabic v2")]);
        install_pack(&v2, &game, &backup).unwrap();
        assert_eq!((read("data/a.bin"), read("mods/ar.pak")), (Some(b"arabic v2".to_vec()), None));
        assert_eq!(installed_status(&backup).unwrap()[0].pack_sha256, hash(&v2));

        // The store updates the game: the old pack is refused, the new one works.
        fs::write(game.join("data/a.bin"), b"game v2").unwrap();
        assert!(install_pack(&v2, &game, &backup).is_err());
        assert_eq!(read("data/a.bin").unwrap(), b"game v2");
        let v3 = pack("3", &[("data/a.bin", Some(b"game v2"), b"arabic v3")]);
        install_pack(&v3, &game, &backup).unwrap();
        assert_eq!(restore_originals(&game, &backup).unwrap(), 1);
        assert_eq!(read("data/a.bin").unwrap(), b"game v2");
        assert_eq!(restore_originals(&game, &backup).unwrap(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_install_puts_the_originals_back() {
        let root = temp_dir("rollback");
        let (game, backup) = (root.join("game"), root.join("game").join(BACKUP_FOLDER));
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("a.txt"), b"original").unwrap();
        // A file where the pack needs a folder makes the second write fail.
        fs::write(game.join("blocked"), b"x").unwrap();
        let pack = pack("1", &[("a.txt", Some(b"original"), b"translated"), ("blocked/b.txt", None, b"new")]);
        assert!(install_pack(&pack, &game, &backup).is_err());
        assert_eq!(fs::read(game.join("a.txt")).unwrap(), b"original");
        assert!(installed_status(&backup).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn font_adapter_plan_rejects_unsafe_targets() {
        let safe = FontOverridePlan { font_relative_path: PathBuf::from("Fonts/Arabic.ttf"), config_relative_path: PathBuf::from("config/font.ini"), config_bytes: b"font=Fonts/Arabic.ttf".to_vec() };
        assert!(validate_font_plan(&safe).is_ok());
        let unsafe_plan = FontOverridePlan { font_relative_path: PathBuf::from("../../Windows/font.ttf"), ..safe };
        assert!(validate_font_plan(&unsafe_plan).is_err());
    }
}
