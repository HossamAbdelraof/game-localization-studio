//! A game's lines and settings, saved so long translation runs survive a restart.
use crate::{EntryStatus, HarnessEntry, app_data, validate_translation_row};
use game_translation_agent::{Classifier, Knowledge};
use game_translation_adapters::{BuildOptions, GameScan, Translations, build, extract};
use game_translation_pack::{OutputFile, PackInfo, build_pack, game_id_from_title};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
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
}

fn project_path(title: &str) -> PathBuf {
    app_data().join("projects").join(format!("{}.json", game_id_from_title(title)))
}

pub fn load(title: &str) -> Result<Option<Saved>, String> {
    match fs::read(project_path(title)) {
        Ok(raw) => serde_json::from_slice(&raw).map(Some).map_err(|e| format!("saved project is damaged: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn save(title: &str, saved: &Saved) -> Result<(), String> {
    let path = project_path(title);
    fs::create_dir_all(path.parent().ok_or("invalid project path")?).map_err(|e| e.to_string())?;
    let staged = path.with_extension("tmp");
    fs::write(&staged, serde_json::to_vec(saved).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    fs::rename(staged, path).map_err(|e| e.to_string())
}

/// Read the game's text, keeping work already done on unchanged lines.
pub fn extract_entries(scan: &GameScan, language: &str, previous: &[HarnessEntry], knowledge: &Knowledge) -> Result<Vec<HarnessEntry>, String> {
    let known: HashMap<(&str, &str, &str), &HarnessEntry> =
        previous.iter().map(|e| ((e.file.as_str(), e.key.as_str(), e.source.as_str()), e)).collect();
    let sorter = Classifier::new(knowledge);
    Ok(extract(scan, language)?
        .into_iter()
        .map(|line| match known.get(&(line.file.as_str(), line.key.as_str(), line.source.as_str())) {
            Some(entry) => (*entry).clone(),
            None => {
                let mut entry = HarnessEntry::new(&line.file, &line.key, &line.source);
                entry.selected = sorter.translated_by_default(&line.file, &line.key, &line.source);
                entry
            }
        })
        .collect())
}

/// Merge finished translations: `{key: text}` or sheets of
/// `{key, source, translation}` as exported by the Python studio.
/// Returns how many lines passed and how many need review.
pub fn import_translations(raw: &str, entries: &mut [HarnessEntry]) -> Result<(usize, usize), String> {
    let value: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let mut by_line: HashMap<(&str, Option<&str>), &str> = HashMap::new();
    let sheets = value.as_object().ok_or("expected a JSON object")?;
    for (key, value) in sheets {
        if let Some(text) = value.as_str() {
            by_line.insert((key, None), text);
        }
        for row in value.as_array().into_iter().flatten() {
            if let (Some(key), Some(text)) = (row["key"].as_str(), row["translation"].as_str()) {
                by_line.insert((key, row["source"].as_str()), text);
            }
        }
    }
    let (mut passed, mut review) = (0, 0);
    for entry in entries {
        let found = by_line
            .get(&(entry.key.as_str(), Some(entry.source.as_str())))
            .or_else(|| by_line.get(&(entry.key.as_str(), None)));
        let Some(text) = found.filter(|t| !t.trim().is_empty()) else { continue };
        entry.translation = text.to_string();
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
    if passed + review == 0 {
        return Err("no line in this file matches the extracted game text".into());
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
        assert_eq!(import_translations(sheets, &mut entries).unwrap(), (1, 1));
        assert_eq!((&entries[0].status, &entries[1].status), (&EntryStatus::NeedsReview, &EntryStatus::Passed));
        assert!(entries[2].translation.is_empty());
        assert_eq!(import_translations(r#"{"c":"جديد"}"#, &mut entries).unwrap(), (1, 0));
        assert!(import_translations(r#"{"zzz":"x"}"#, &mut entries).is_err());
    }
}
