//! A game's lines and settings, saved so long translation runs survive a restart.
use crate::{EntryStatus, HarnessEntry, app_data, validate_translation_row};
use game_translation_agent::{Classifier, Knowledge, cloud_batch::CloudBatchState};
use game_translation_lab_core::{
    AccentAssignment, CharacterProfile, DialogueSample, sanitize_wiki_avatar_url,
};
use game_translation_adapters::{BuildOptions, GameScan, Translations, build, extract_report};
use game_translation_pack::{OutputFile, PackInfo, build_pack, game_id_from_title};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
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

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Saved {
    pub settings: PackSettings,
    pub entries: Vec<HarnessEntry>,
    pub knowledge: Knowledge,
    pub accent_assignments: Option<AccentAssignment>,
    /// `file: reason` for game files the last extraction could not read.
    pub skipped: Vec<String>,
    /// Active or completed Cloud Batch API job persisted across restarts.
    pub cloud_batch: Option<CloudBatchState>,
}

fn project_path(title: &str) -> PathBuf {
    app_data().join("projects").join(format!("{}.json", game_id_from_title(title)))
}

/// Working folder for auxiliary per-project exports (e.g. External AI Agent Packs).
pub fn work_dir(title: &str) -> PathBuf {
    let slug = if title.trim().is_empty() {
        "single-file".to_owned()
    } else {
        game_id_from_title(title)
    };
    app_data().join("work").join(slug)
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
/// Uses a unique temp name per call so concurrent/retrying writes never collide.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static NEXT_TMP: AtomicU64 = AtomicU64::new(1);
    let parent = path.parent().ok_or("invalid path")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("data");
    let staged = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    let write_res = fs::File::create(&staged)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()));
    if let Err(err) = write_res {
        let _ = fs::remove_file(&staged);
        return Err(err.to_string());
    }
    // Windows antivirus/indexers can briefly hold a handle on the destination file.
    let mut last_err = None;
    for attempt in 0..4 {
        match fs::rename(&staged, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 3 {
                    std::thread::sleep(std::time::Duration::from_millis(25 * (attempt + 1)));
                }
            }
        }
    }
    let _ = fs::remove_file(&staged);
    Err(last_err.map_or_else(|| "atomic rename failed".into(), |e| e.to_string()))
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
            old => {
                let mut entry = HarnessEntry::new(&line.file, &line.key, &line.source);
                // What the user left out stays left out, even when the game changes its text.
                entry.selected = old.map_or_else(|| sorter.translated_by_default(&line.file, &line.key, &line.source), |e| e.selected);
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
pub(crate) fn sheet_of(file: &str) -> &str {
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

fn canonical_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Derive a clean human-readable scene label from an entry's place, file, or key.
pub(crate) fn entry_scene(entry: &HarnessEntry) -> Option<String> {
    let place = entry.place.trim();
    if !place.is_empty() {
        return Some(place.to_owned());
    }
    let file = entry.file.trim();
    if !file.is_empty() {
        let sheet = sheet_of(file).trim();
        if !sheet.is_empty() {
            return Some(sheet.to_owned());
        }
    }
    let prefix = entry.key.split(['.', ':', '/']).next().unwrap_or("").trim();
    (!prefix.is_empty() && prefix.len() <= 40).then(|| prefix.to_owned())
}

/// Pick up to `max` clean, non-empty translated dialogue entries for `names` (canonical).
pub(crate) fn pick_dialogue_samples(
    entries: &[HarnessEntry],
    canonical_names: &HashSet<String>,
    max: usize,
) -> Vec<DialogueSample> {
    let matching: Vec<&HarnessEntry> = entries
        .iter()
        .filter(|e| {
            let src = e.source.trim();
            let tr = e.translation.trim();
            !src.is_empty()
                && !tr.is_empty()
                && (e.status == EntryStatus::Passed || e.status == EntryStatus::NeedsReview)
                && !e.character.trim().is_empty()
                && canonical_names.contains(&canonical_name(&e.character))
        })
        .collect();

    let mut picked = Vec::new();
    let mut seen = HashSet::new();

    // First pass: prefer Passed lines with clean dialogue length (>= 6 chars, not a raw URL/path).
    for pass in 0..3 {
        for e in &matching {
            if picked.len() >= max {
                return picked;
            }
            let src = e.source.trim();
            let tr = e.translation.trim();
            let is_passed = e.status == EntryStatus::Passed;
            let clean_len = src.chars().count() >= 6
                && !src.starts_with("http://")
                && !src.starts_with("https://");
            let accept = match pass {
                0 => is_passed && clean_len,
                1 => is_passed,
                _ => true,
            };
            if !accept {
                continue;
            }
            let dedup = (src.to_owned(), tr.to_owned());
            if seen.insert(dedup) {
                picked.push(DialogueSample {
                    source: Some(src.to_owned()),
                    translated: tr.to_owned(),
                    scene: entry_scene(e),
                });
            }
        }
    }
    picked
}

/// Build `CharacterProfile` records for the exported `manifest.json` from the
/// project's discovered knowledge, dialect assignments, and translated entries.
pub fn build_pack_characters(
    knowledge: &Knowledge,
    entries: &[HarnessEntry],
    assignments: &AccentAssignment,
) -> Vec<CharacterProfile> {
    let mut profiles = Vec::new();
    let mut seen_ids = HashSet::new();

    for ch in &knowledge.characters {
        let trimmed = ch.name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let id = canonical_name(trimmed);
        if id.is_empty() || !seen_ids.insert(id.clone()) {
            continue;
        }
        let mut source_names = vec![trimmed.to_owned()];
        for alias in &ch.aliases {
            let a = alias.trim();
            if !a.is_empty() && !source_names.iter().any(|n| n.eq_ignore_ascii_case(a)) {
                source_names.push(a.to_owned());
            }
        }
        let name_set: HashSet<String> = source_names.iter().map(|n| canonical_name(n)).collect();
        let dialogue_samples = pick_dialogue_samples(entries, &name_set, 6);
        let examples = dialogue_samples
            .iter()
            .take(3)
            .map(|s| match &s.source {
                Some(src) => format!("{src} => {}", s.translated),
                None => s.translated.clone(),
            })
            .collect();

        let mut profile = CharacterProfile {
            id,
            source_names,
            localized_name: (!ch.arabic_name.trim().is_empty()).then(|| ch.arabic_name.trim().to_owned()),
            gender: ch.gender.clone(),
            accent_id: (!ch.accent.trim().is_empty()).then(|| ch.accent.trim().to_owned()),
            groups: ch.groups.clone(),
            place: (!ch.place.trim().is_empty()).then(|| ch.place.trim().to_owned()),
            register: (!ch.role.trim().is_empty()).then(|| ch.role.trim().to_owned()),
            personality: (!ch.bio.trim().is_empty()).then(|| ch.bio.trim().to_owned()),
            preferred_terms: Vec::new(),
            avoid: Vec::new(),
            examples,
            avatar_url: sanitize_wiki_avatar_url(&ch.avatar_url),
            dialogue_samples,
        };
        if profile.accent_id.is_none() {
            profile.accent_id = assignments.resolve_for(&profile);
        }
        profiles.push(profile);
    }

    // Also include speakers present in translated entries who weren't in `knowledge.characters`.
    for entry in entries {
        let name = entry.character.trim();
        if name.is_empty() || entry.translation.trim().is_empty() {
            continue;
        }
        let id = canonical_name(name);
        if id.is_empty() || !seen_ids.insert(id.clone()) {
            continue;
        }
        let name_set = HashSet::from([id.clone()]);
        let dialogue_samples = pick_dialogue_samples(entries, &name_set, 6);
        let examples = dialogue_samples
            .iter()
            .take(3)
            .map(|s| match &s.source {
                Some(src) => format!("{src} => {}", s.translated),
                None => s.translated.clone(),
            })
            .collect();
        let mut profile = CharacterProfile {
            id,
            source_names: vec![name.to_owned()],
            localized_name: None,
            gender: Default::default(),
            accent_id: (!entry.accent_override.trim().is_empty()).then(|| entry.accent_override.trim().to_owned()),
            groups: entry.groups.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect(),
            place: (!entry.place.trim().is_empty()).then(|| entry.place.trim().to_owned()),
            register: None,
            personality: None,
            preferred_terms: Vec::new(),
            avoid: Vec::new(),
            examples,
            avatar_url: None,
            dialogue_samples,
        };
        if profile.accent_id.is_none() {
            profile.accent_id = assignments.resolve_for(&profile);
        }
        profiles.push(profile);
    }

    profiles
}

pub fn pack(
    settings: &PackSettings,
    files: &[OutputFile],
    dialect: Option<String>,
    characters: Vec<CharacterProfile>,
) -> Result<Vec<u8>, String> {
    let info = PackInfo {
        game_title: settings.title.clone(),
        locale: settings.locale.clone(),
        release: settings.release.clone(),
        dialect,
        characters,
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

    #[test]
    fn pack_exports_character_avatars_and_up_to_six_dialogue_samples() {
        use game_translation_agent::Character;
        use game_translation_pack::read_pack;

        let mut knowledge = Knowledge::default();
        knowledge.characters.push(Character {
            name: "Hornet".into(),
            arabic_name: "هورنت".into(),
            accent: "refined_arabic".into(),
            avatar_url: "https://static.wikia.nocookie.net/hollowknight/images/hornet.png".into(),
            ..Default::default()
        });
        knowledge.characters.push(Character {
            name: "Untrusted".into(),
            avatar_url: "https://evil.example/hack.png".into(),
            ..Default::default()
        });

        let entries: Vec<HarnessEntry> = (1..=8)
            .map(|i| HarnessEntry {
                file: "resources.assets::EN_Pharloom".into(),
                key: format!("HORNET_{i}"),
                source: format!("Stand aside, little ghost number {i}."),
                character: "Hornet".into(),
                translation: format!("ابتعد عن طريقي يا شبح رقم {i}."),
                status: EntryStatus::Passed,
                ..HarnessEntry::new("", "", "")
            })
            .collect();

        let assignments = AccentAssignment {
            default_accent_id: Some("modern_standard".into()),
            ..Default::default()
        };
        let characters = build_pack_characters(&knowledge, &entries, &assignments);
        assert_eq!(characters.len(), 2);
        let hornet = &characters[0];
        assert_eq!(
            hornet.avatar_url.as_deref(),
            Some("https://static.wikia.nocookie.net/hollowknight/images/hornet.png")
        );
        assert_eq!(hornet.dialogue_samples.len(), 6);
        assert_eq!(hornet.dialogue_samples[0].scene.as_deref(), Some("Pharloom"));
        assert!(hornet.dialogue_samples[0].source.as_deref().unwrap().contains("Stand aside"));
        assert!(hornet.dialogue_samples[0].translated.contains("ابتعد"));
        // Untrusted avatar host must be stripped.
        assert!(characters[1].avatar_url.is_none());

        let settings = PackSettings {
            title: "Silksong".into(),
            locale: "ar".into(),
            release: "1.0.0".into(),
            ..Default::default()
        };
        let files = [OutputFile {
            path: "Localization/ar.json".into(),
            original: None,
            bytes: br#"{"a":"b"}"#.to_vec(),
        }];
        let archive = pack(&settings, &files, Some("refined_arabic".into()), characters).unwrap();
        let (manifest, _) = read_pack(&archive).unwrap();
        assert_eq!(manifest.characters.len(), 2);
        assert_eq!(manifest.characters[0].dialogue_samples.len(), 6);
        assert_eq!(
            manifest.characters[0].avatar_url.as_deref(),
            Some("https://static.wikia.nocookie.net/hollowknight/images/hornet.png")
        );
    }
}
