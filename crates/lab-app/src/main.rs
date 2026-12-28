#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Game Translation Lab: extract a game's text, translate it, publish a pack.
//! The interface is the static page in `ui/`; it reaches the app only through
//! the commands in `app`.
mod app;
mod project;

use game_translation_lab_core::{TranslationEntry, validate_translation as validate_entry};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

fn app_data() -> PathBuf {
    if let Some(dir) = std::env::var_os("GTL_DATA_DIR") {
        let path = PathBuf::from(dir);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("GameTranslationLab")
}

fn supported_text_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| game_translation_adapters::text::EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn translated_output_path(source: &Path) -> PathBuf {
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("translation");
    let ext = source.extension().and_then(|s| s.to_str()).unwrap_or("txt");
    source.with_file_name(format!("{stem}.translated.{ext}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum EntryStatus {
    Pending,
    Passed,
    NeedsReview,
    Failed,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct HarnessEntry {
    /// Game file the line came from; empty for a single imported JSON file.
    #[serde(default)]
    file: String,
    key: String,
    source: String,
    character: String,
    groups: String,
    #[serde(default)]
    place: String,
    accent_override: String,
    translation: String,
    /// The user's reply to the agent's question in `note`.
    #[serde(default)]
    answer: String,
    /// Translated, but to be translated again; the old text stays until then.
    #[serde(default)]
    redo: bool,
    /// `character` is the agent's reading of the line, not the game's or the user's.
    #[serde(default)]
    inferred: bool,
    selected: bool,
    attempts: u8,
    status: EntryStatus,
    note: String,
}

impl HarnessEntry {
    fn new(file: &str, key: &str, source: &str) -> Self {
        Self {
            file: file.into(),
            key: key.into(),
            source: source.into(),
            character: String::new(),
            groups: String::new(),
            place: String::new(),
            accent_override: String::new(),
            translation: String::new(),
            answer: String::new(),
            redo: false,
            inferred: false,
            selected: true,
            attempts: 0,
            status: EntryStatus::Pending,
            note: String::new(),
        }
    }
}

fn validate_translation_row(
    key: &str,
    source: &str,
    translated_key: &str,
    translation: &str,
) -> Result<(), String> {
    let source_entry = TranslationEntry {
        key: key.to_owned(),
        source: source.to_owned(),
        target: String::new(),
    };
    let target_entry = TranslationEntry {
        key: translated_key.to_owned(),
        source: source.to_owned(),
        target: translation.to_owned(),
    };
    let issues = validate_entry(&source_entry, &target_entry);
    if issues.is_empty() {
        Ok(())
    } else {
        Err(format!("validation issues: {issues:?}"))
    }
}

/// A JSON field that says who speaks its neighbours, not a line of its own.
fn is_speaker_key(name: &str) -> bool {
    ["character", "speaker", "character_name", "speaker_name"].contains(&name.to_ascii_lowercase().as_str())
}

/// `a.b[0].speaker` is (`a.b[0]`, `speaker`).
fn split_key(key: &str) -> (&str, &str) {
    key.rsplit_once('.').unwrap_or(("", key))
}

fn extract_character_names(value: &serde_json::Value) -> Vec<String> {
    let mut names = BTreeSet::new();
    fn walk(value: &serde_json::Value, names: &mut BTreeSet<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    let lower = key.to_ascii_lowercase();
                    if is_speaker_key(&lower) && value.is_string()
                    {
                        let name = value.as_str().unwrap_or_default().trim();
                        if !name.is_empty() {
                            names.insert(name.to_owned());
                        }
                    }
                    if let Some(text) = value.as_str() {
                        for marker in ["character:", "speaker:", "name:"] {
                            if let Some((_, rest)) = text.to_ascii_lowercase().split_once(marker) {
                                let count = rest.find(['\n', ',', ';']).unwrap_or(rest.len());
                                let candidate = text[text.len() - rest.len()..]
                                    .chars()
                                    .take(count)
                                    .collect::<String>()
                                    .trim()
                                    .trim_matches(['"', '\''])
                                    .to_owned();
                                if !candidate.is_empty() {
                                    names.insert(candidate);
                                }
                            }
                        }
                    }
                    walk(value, names);
                }
            }
            serde_json::Value::Array(values) => {
                for item in values {
                    walk(item, names);
                }
            }
            _ => {}
        }
    }
    walk(value, &mut names);
    names.into_iter().collect()
}

fn infer_entry_character(key: &str, source: &str, names: &[String]) -> String {
    let key_lower = key.to_lowercase();
    let source_lower = source.to_lowercase();
    names
        .iter()
        .find(|name| {
            let lower = name.to_lowercase();
            key_lower.contains(&lower)
                || ["speaker:", "character:", "name:"].iter().any(|marker| {
                    source_lower.contains(&format!("{marker} {lower}"))
                        || source_lower.contains(&format!("{marker}{lower}"))
                })
        })
        .cloned()
        .unwrap_or_default()
}

fn single_file_ext(source: Option<&Path>, raw: &str) -> Result<String, String> {
    if let Some(ext) = source
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| game_translation_adapters::text::EXTENSIONS.contains(&e.as_str()))
    {
        return Ok(ext);
    }
    game_translation_adapters::text::sniff(raw)
        .map(str::to_owned)
        .ok_or_else(|| "unsupported text format; expected JSON, CSV, PO, XML, INI, or LANG".into())
}

fn analyze_single_file(source: Option<&Path>, raw: &str) -> Result<(Vec<HarnessEntry>, Vec<String>), String> {
    let ext = single_file_ext(source, raw)?;
    let names = if ext == "json" {
        serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}'))
            .map(|v| extract_character_names(&v))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut entries = Vec::new();
    // Speaker named by each JSON object.
    let mut said_by = std::collections::HashMap::new();
    game_translation_adapters::text::transform(&ext, raw.as_bytes(), &mut |key, text| {
        let (object, field) = split_key(key);
        if ext == "json" && is_speaker_key(field) {
            said_by.insert(object.to_owned(), text.trim().to_owned());
        } else if !text.trim().is_empty() {
            entries.push(HarnessEntry {
                character: infer_entry_character(key, text, &names),
                ..HarnessEntry::new("", key, text)
            });
        }
        None
    })?;
    for entry in &mut entries {
        if let Some(name) = said_by.get(split_key(&entry.key).0).filter(|_| entry.character.is_empty()) {
            entry.character = name.clone();
        }
    }
    if entries.is_empty() {
        return Err("no translatable lines were found in this file".into());
    }
    Ok((entries, names))
}

fn merge_single_file_translations(source: Option<&Path>, raw: &str, entries: &[HarnessEntry]) -> Result<String, String> {
    let ext = single_file_ext(source, raw)?;
    let updates: std::collections::HashMap<&str, &str> = entries
        .iter()
        .filter(|e| e.status == EntryStatus::Passed && !e.translation.is_empty())
        .map(|e| (e.key.as_str(), e.translation.as_str()))
        .collect();
    let out = game_translation_adapters::text::transform(&ext, raw.as_bytes(), &mut |key, _| {
        updates.get(key).map(|text| (*text).to_owned())
    })?;
    String::from_utf8(out).map_err(|e| e.to_string())
}

#[cfg(test)]
fn analyze_json_translation_map(raw: &str) -> Result<(Vec<HarnessEntry>, Vec<String>), String> {
    analyze_single_file(Some(Path::new("lines.json")), raw)
}

#[cfg(test)]
fn merge_harness_translations(raw: &str, entries: &[HarnessEntry]) -> Result<String, String> {
    merge_single_file_translations(Some(Path::new("lines.json")), raw, entries)
}

fn main() {
    let lab = app::open();
    app::start_autosave(lab.clone());
    let result = tauri::Builder::default()
        .manage(lab.clone())
        .invoke_handler(app::commands())
        .on_window_event(move |_, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if !app::may_close(&lab) {
                    api.prevent_close();
                }
            }
        })
        .run(tauri::generate_context!());
    if let Err(error) = result {
        // A release build has no console, so a missing WebView2 must be shown.
        rfd::MessageDialog::new().set_title("Game Translation Lab").set_description(error.to_string()).show();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EntryStatus, HarnessEntry, analyze_json_translation_map, merge_harness_translations,
        supported_text_file, translated_output_path, validate_translation_row,
    };
    use std::path::Path;

    #[test]
    fn accepts_only_supported_extensions_case_insensitively() {
        assert!(supported_text_file(Path::new("dialogue.JSON")));
        assert!(supported_text_file(Path::new("strings.csv")));
        assert!(supported_text_file(Path::new("ar.po")));
        assert!(!supported_text_file(Path::new("archive.json.bak")));
        assert!(!supported_text_file(Path::new("image.png")));
    }

    #[test]
    fn translated_export_keeps_directory_and_extension() {
        assert_eq!(
            translated_output_path(Path::new("game/text/en.json")),
            Path::new("game/text/en.translated.json")
        );
        assert_eq!(
            translated_output_path(Path::new("story.CSV")),
            Path::new("story.translated.CSV")
        );
    }

    #[test]
    fn harness_extracts_names_and_json_string_entries() {
        let (entries, names) = analyze_json_translation_map(
            r#"{"character_name":"Mira","line_1":"speaker: Samir, Stop!","version":1}"#,
        )
        .unwrap();
        // "Mira" labels the speaker; it is not a line to translate.
        assert_eq!((entries.len(), entries[0].character.as_str()), (1, "Samir"));
        assert!(names.contains(&"Mira".to_owned()));
        assert!(names.contains(&"Samir".to_owned()));
    }

    #[test]
    fn harness_validation_checks_key_placeholders_and_markup() {
        assert!(
            validate_translation_row(
                "line_1",
                "Hello {player} <b>now</b> %s",
                "line_1",
                "مرحباً {player} <b>الآن</b> %s"
            )
            .is_ok()
        );
        assert!(
            validate_translation_row("line_1", "Hello {player}", "wrong_key", "مرحباً {player}")
                .is_err()
        );
        assert!(validate_translation_row("line_1", "Hello {player}", "line_1", "مرحباً").is_err());
    }

    #[test]
    fn harness_merge_changes_only_passed_entries() {
        let entries = vec![HarnessEntry {
            translation: "مرحباً".into(),
            status: EntryStatus::Passed,
            ..HarnessEntry::new("", "one", "Hello")
        }];
        let merged =
            merge_harness_translations(r#"{"one":"Hello","two":"Keep"}"#, &entries).unwrap();
        let value: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(value["one"], "مرحباً");
        assert_eq!(value["two"], "Keep");
    }
}
