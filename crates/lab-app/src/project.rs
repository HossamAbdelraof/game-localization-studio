//! A game's lines and settings, saved so long translation runs survive a restart.
use crate::{EntryStatus, HarnessEntry, app_data, validate_translation_row};
use game_translation_agent::{Classifier, Knowledge};
use game_translation_lab_core::AccentAssignment;
use game_translation_adapters::{BuildOptions, GameScan, Translations, build, extract_report};
use game_translation_pack::{OutputFile, PackInfo, build_pack, game_id_from_title};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PackSettings {
    pub title: String,
    pub source_lang: String,
    pub target_lang: String,
    pub locale: String,
    pub release: String,
    pub shape: bool,
    pub shape_width: usize,
    pub replace_font: bool,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Saved {
    pub settings: PackSettings,
    pub entries: Vec<HarnessEntry>,
    pub knowledge: Knowledge,
    pub accent_assignments: Option<AccentAssignment>,
    /// `file: reason` for game files the last extraction could not read.
    pub skipped: Vec<String>,
}

fn project_path(title: &str) -> PathBuf {
    app_data().join("projects").join(format!("{}.json", game_id_from_title(title)))
}

pub fn load(title: &str) -> Result<Option<Saved>, String> {
    match fs::read(project_path(title)) {
        Ok(raw) => {
            let slice = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
            serde_json::from_slice(slice).map(Some).map_err(|e| format!("saved project is damaged: {e}"))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn save(title: &str, saved: &Saved) -> Result<(), String> {
    write_atomic(&project_path(title), &serde_json::to_vec(saved).map_err(|e| e.to_string())?)
}

/// Synced before the rename, so a crash or power cut leaves the old file or the new one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(path.parent().ok_or("invalid path")?).map_err(|e| e.to_string())?;
    let staged = path.with_extension("tmp");
    fs::File::create(&staged)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&staged, path))
        .map_err(|e| e.to_string())
}

/// Keep a copy of a file before something replaces or drops its content.
pub fn keep_copy(path: &Path, why: &str) -> Result<(), String> {
    let time = std::time::UNIX_EPOCH.elapsed().map_err(|e| e.to_string())?.as_secs();
    match fs::copy(path, path.with_extension(format!("{why}-{time}.json"))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("could not keep a backup copy: {e}")),
        _ => Ok(()),
    }
}

pub fn keep_project_copy(title: &str) -> Result<(), String> {
    keep_copy(&project_path(title), "before-extract")
}

/// Whether some translation in `old` is not in `new`, for example after reading
/// the game in another language.
pub fn drops_work(old: &[HarnessEntry], new: &[HarnessEntry]) -> bool {
    let kept: HashSet<(&str, &str)> = new.iter().map(|e| (e.file.as_str(), e.key.as_str())).collect();
    old.iter().any(|e| !e.translation.trim().is_empty() && !kept.contains(&(e.file.as_str(), e.key.as_str())))
}

/// Read the game's text, keeping work already done on unchanged lines. Also
/// returns the files that could not be read.
pub fn extract_entries(scan: &GameScan, language: &str, previous: &[HarnessEntry], knowledge: &Knowledge) -> Result<(Vec<HarnessEntry>, Vec<String>), String> {
    let known: HashMap<(&str, &str), &HarnessEntry> = previous.iter().map(|e| ((e.file.as_str(), e.key.as_str()), e)).collect();
    let sorter = Classifier::new(knowledge);
    let (lines, skipped) = extract_report(scan, language)?;
    let mut entries: Vec<HarnessEntry> = lines
        .into_iter()
        .map(|line| match known.get(&(line.file.as_str(), line.key.as_str())) {
            // Keep the user's choices; an untouched line that changed starts afresh.
            Some(entry) if entry.source == line.source || !entry.translation.trim().is_empty() => {
                let mut entry = (*entry).clone();
                if entry.source != line.source {
                    entry.source = line.source;
                    entry.status = EntryStatus::NeedsReview;
                    entry.redo = false;
                    entry.note = SOURCE_CHANGED.into();
                    entry.answer.clear();
                }
                // Fill lines saved before speakers were read.
                if (entry.character.is_empty() || entry.inferred) && !line.character.is_empty() {
                    entry.character = line.character;
                    entry.inferred = false;
                }
                entry
            }
            _ => {
                let mut entry = HarnessEntry::new(&line.file, &line.key, &line.source);
                entry.selected = sorter.translated_by_default(&line.file, &line.key, &line.source);
                entry.character = line.character;
                entry
            }
        })
        .collect();
    // A file that could not be read this time must not lose its lines.
    let unread = |file: &str| skipped.iter().any(|s| s.strip_prefix(file).is_some_and(|rest| rest.starts_with(": ")));
    entries.extend(previous.iter().filter(|e| unread(&e.file)).cloned());
    Ok((entries, skipped))
}

pub const SOURCE_CHANGED: &str = "SOURCE_CHANGED";

/// The sheet a line belongs to: `Bay` for `resources.assets::EN_Bay` or `loc/Bay.json`.
fn sheet_of(file: &str) -> &str {
    let name = file.rsplit("::").next().unwrap_or(file);
    let name = name.rsplit('/').next().unwrap_or(name);
    let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    match name.split_once('_') {
        Some((code, sheet)) if code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase()) => sheet,
        _ => name,
    }
}

/// Merge finished translations from files of `(name without extension, text)`:
/// `{key: text}` or sheets of `{key, source, translation}` as exported by the
/// Python studio. A file or sheet named like one of the game's sheets applies
/// to that sheet only, since sheets repeat keys. Lines that already have a
/// translation are kept unless `overwrite` is set. Returns how many lines
/// passed and how many need review.
pub fn import_translations(files: &[(String, String)], entries: &mut [HarnessEntry], overwrite: bool) -> Result<(usize, usize), String> {
    let sheets: HashSet<String> = entries.iter().map(|e| sheet_of(&e.file).to_lowercase()).collect();
    let scope = |name: &str| Some(name.to_lowercase()).filter(|n| sheets.contains(n));
    let mut by_line: HashMap<(Option<String>, String, Option<String>), String> = HashMap::new();
    for (name, raw) in files {
        let value: serde_json::Value =
            serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| format!("{name}: {e}"))?;
        for (key, value) in value.as_object().ok_or_else(|| format!("{name}: expected a JSON object"))? {
            if let Some(text) = value.as_str() {
                by_line.insert((scope(name), key.clone(), None), text.to_owned());
            }
            for row in value.as_array().into_iter().flatten() {
                if let (Some(line), Some(text)) = (row["key"].as_str(), row["translation"].as_str()) {
                    let source = row["source"].as_str().map(str::to_owned);
                    by_line.insert((scope(key), line.to_owned(), source), text.to_owned());
                }
            }
        }
    }
    let (mut passed, mut review, mut kept) = (0, 0, 0);
    for entry in entries {
        let sheet = Some(sheet_of(&entry.file).to_lowercase());
        let found = [sheet, None].into_iter().find_map(|scope| {
            [Some(entry.source.clone()), None].into_iter().find_map(|source| by_line.get(&(scope.clone(), entry.key.clone(), source)))
        });
        let Some(text) = found.filter(|t| !t.trim().is_empty()) else { continue };
        if !overwrite && !entry.translation.trim().is_empty() {
            kept += 1;
            continue;
        }
        entry.translation = text.clone();
        entry.answer.clear();
        entry.redo = false;
        match validate_translation_row(&entry.key, &entry.source, &entry.key, text) {
            Ok(()) => {
                entry.status = EntryStatus::Passed;
                entry.note.clear();
                passed += 1;
            }
            Err(error) => {
                entry.status = EntryStatus::NeedsReview;
                entry.note = error;
                review += 1;
            }
        }
    }
    if passed + review + kept == 0 {
        return Err("no line in these files matches the extracted game text".into());
    }
    Ok((passed, review))
}

/// Only lines that passed validation reach the game.
pub fn build_outputs(scan: &GameScan, settings: &PackSettings, entries: &[HarnessEntry]) -> Result<Vec<OutputFile>, String> {
    let translations: Translations = entries
        .iter()
        .filter(|e| e.status == EntryStatus::Passed && !e.file.is_empty())
        .map(|e| ((e.file.clone(), e.key.clone()), e.translation.clone()))
        .collect();
    if translations.is_empty() {
        return Err("no line has passed validation yet".into());
    }
    let options = BuildOptions {
        source_lang: &settings.source_lang,
        target_lang: &settings.target_lang,
        shape_width: settings.shape.then_some(settings.shape_width),
        font: settings.replace_font.then_some(include_bytes!("../../../fonts/Amiri-Regular.ttf")),
    };
    build(scan, &options, &translations)
}

pub fn pack(settings: &PackSettings, files: &[OutputFile], dialect: Option<String>) -> Result<Vec<u8>, String> {
    let info = PackInfo {
        game_title: settings.title.clone(),
        locale: settings.locale.clone(),
        release: settings.release.clone(),
        dialect,
        ..Default::default()
    };
    build_pack(&info, files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_saved_before_knowledge_existed_still_load() {
        let old = r#"{"settings":{"title":"G","source_lang":"en"},"entries":[{"file":"f","key":"a","source":"Hi","character":"Mira",
            "groups":"crew","accent_override":"","translation":"أهلاً","selected":true,"attempts":1,"status":"Passed","note":""}]}"#;
        let saved: Saved = serde_json::from_str(old).unwrap();
        assert_eq!((saved.settings.title.as_str(), saved.entries[0].translation.as_str()), ("G", "أهلاً"));
        assert!(saved.knowledge.characters.is_empty());
    }

    #[test]
    fn imports_python_sheets_and_flat_maps() {
        let mut entries = vec![
            HarnessEntry::new("f", "a", "Hello {x}"),
            HarnessEntry::new("f", "b", "Bye"),
            HarnessEntry::new("f", "c", "Changed since"),
        ];
        let sheets = r#"{"Main":[{"key":"a","source":"Hello {x}","translation":"أهلاً"},
            {"key":"b","source":"Bye","translation":"سلام"},{"key":"c","source":"Old","translation":"قديم"}]}"#;
        assert_eq!(import_translations(&[("x".into(), sheets.into())], &mut entries, true).unwrap(), (1, 1));
        assert_eq!((&entries[0].status, &entries[1].status), (&EntryStatus::NeedsReview, &EntryStatus::Passed));
        assert!(entries[2].translation.is_empty());
        assert_eq!(import_translations(&[("x".into(), r#"{"c":"جديد"}"#.into())], &mut entries, true).unwrap(), (1, 0));
        assert!(import_translations(&[("x".into(), r#"{"zzz":"x"}"#.into())], &mut entries, true).is_err());
    }
}
