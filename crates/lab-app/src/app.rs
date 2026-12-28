//! The open project and the commands the web UI may call. Slow work runs on
//! worker threads; the lock is held only while state is read or replaced.
use crate::{
    EntryStatus, HarnessEntry, analyze_single_file, app_data,
    merge_single_file_translations,
    project::{self, PackSettings},
    supported_text_file, translated_output_path, validate_translation_row,
};
use game_translation_adapters::{
    GameScan, InstalledGame, game_title, installed_games, outputs_from_files, resolve_game_root, scan,
};
use game_translation_installer_core::{BACKUP_FOLDER, installed_status};
use game_translation_agent::{CATEGORIES, Character, Classifier, Control, Event, Job, Knowledge, Line, Model, Status, explain};
use game_translation_catalog_core::{CatalogClient, PackSummary};
use game_translation_lab_core::{AccentAssignment, AccentProfile, bundled_accents, load_accent_json};
use game_translation_model_provider::{OpenAiProvider, delete_api_key, load_api_key, store_api_key};
use game_translation_pack::game_id_from_title;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, atomic::Ordering},
    time::Duration,
};
use tauri::{State, WebviewWindow, async_runtime::spawn_blocking};

const MAX_IMPORT_BYTES: u64 = 64 * 1024 * 1024;
const ROWS_PER_PAGE: usize = 50;
const AUTOSAVE: Duration = Duration::from_secs(15);
const LOCAL_MODEL_URL: &str = "http://127.0.0.1:1234/v1";
/// Set `CATALOG_URL` when building a release that talks to a hosted catalog.
const DEFAULT_CATALOG: &str = match option_env!("CATALOG_URL") {
    Some(url) => url,
    None => "http://127.0.0.1:3000",
};

pub type Shared = Arc<Mutex<Lab>>;

/// The user's choices, saved in `settings.json` next to `game_dir`.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Preferences {
    english: bool,
    /// Whether getting to know a game may search its wiki.
    online: bool,
    accent_assignments: AccentAssignment,
    model_url: String,
    model: String,
    catalog_url: String,
    /// Agents translating at once; 0 for the default.
    #[serde(default)]
    workers: usize,
}

#[derive(Clone, Debug, serde::Serialize)]
struct AgentStep {
    id: String,
    title_ar: String,
    title_en: String,
    status: String,
    detail: String,
}

#[derive(Default)]
pub struct Lab {
    prefs: Preferences,
    accents: Vec<AccentProfile>,
    games: Vec<InstalledGame>,
    game_dir: String,
    scan: Option<GameScan>,
    /// Names the project file; empty while no game is open.
    project_title: String,
    settings: PackSettings,
    entries: Vec<HarnessEntry>,
    knowledge: Knowledge,
    dirty: bool,
    save_error: Option<String>,

    busy: bool,
    running: Option<Arc<Control>>,
    /// The last online lookup found no wiki, so the user is asked for its link.
    wiki_missing: bool,
    /// Lines the active run still owns; all others stay editable.
    queued: HashSet<usize>,
    log: Vec<String>,
    /// The active "know the game" lookup, so it can be stopped.
    discovering: Option<Arc<Control>>,
    /// Game files the last extraction could not read.
    skipped: Vec<String>,
    agent_steps: Vec<AgentStep>,
    agent_thoughts: Vec<String>,
    report: Option<Value>,

    source_file: Option<PathBuf>,
    file_text: String,
    pack_files: Vec<PathBuf>,
    originals_dir: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum RowFilter {
    All,
    Untranslated,
    Review,
    Done,
}

#[derive(Default, serde::Deserialize)]
struct Edit {
    translation: Option<String>,
    answer: Option<String>,
    character: Option<String>,
    accent_override: Option<String>,
    selected: Option<bool>,
}

fn split_groups(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned).collect()
}

/// A line's note in words: problem codes are explained, a question stays as it is.
fn note_text(note: &str, english: bool) -> String {
    if note == project::SOURCE_CHANGED {
        return if english { "the game's text changed; check the old translation" } else { "تغيّر النص الأصلي في اللعبة؛ راجع الترجمة القديمة" }.into();
    }
    if note.contains("ProtectedTokensChanged") {
        return explain("PLACEHOLDERS", english);
    }
    let words: Vec<String> = note.split_whitespace().map(|code| explain(code, english)).collect();
    let codes = note.split_whitespace().zip(&words).all(|(code, text)| code != text);
    if codes { words.join(if english { ", " } else { "، " }) } else { note.to_owned() }
}

/// A question the agent asked, not a problem code; it is asked in Arabic.
fn is_question(entry: &HarnessEntry) -> bool {
    entry.status == EntryStatus::NeedsReview && entry.note.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

/// Work on a single imported file, kept so a crash loses nothing.
#[derive(serde::Serialize, serde::Deserialize)]
struct FileWork {
    source_file: PathBuf,
    file_text: String,
    entries: Vec<HarnessEntry>,
    knowledge: Knowledge,
    dirty: bool,
}

fn file_work_path() -> PathBuf {
    app_data().join("single-file.json")
}

/// Forget the single file being worked on, keeping a copy of its translations.
fn drop_file_work() -> Result<(), String> {
    project::keep_copy(&file_work_path(), "closed")?;
    let _ = fs::remove_file(file_work_path());
    Ok(())
}

/// Extracting or packing from a translated game would treat the translation as
/// the original. Hashes files, so call it from a worker thread.
fn refuse_installed(root: &Path) -> Result<(), String> {
    if installed_status(root, &root.join(BACKUP_FOLDER))?.is_empty() {
        Ok(())
    } else {
        Err("a translation is installed in this game; restore the original files first".into())
    }
}

/// The store's name for a game, as the installer shows it, else the folder's.
fn title_of(games: &[InstalledGame], root: &Path) -> String {
    games.iter().find(|g| g.path == root).map_or_else(|| game_title(root), |g| g.title.clone())
}

fn accent_folder() -> PathBuf {
    app_data().join("accents")
}

fn settings_path() -> PathBuf {
    app_data().join("settings.json")
}

fn lock(shared: &Shared) -> MutexGuard<'_, Lab> {
    shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Lab {
    fn load_settings(&mut self) {
        let value: Value = fs::read(settings_path())
            .ok()
            .and_then(|raw| {
                let slice = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
                serde_json::from_slice(slice).ok()
            })
            .unwrap_or_default();
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let or = |text: String, default: &str| if text.is_empty() { default.to_owned() } else { text };
        self.game_dir = text("game_dir");
        self.prefs = Preferences {
            english: value["english"].as_bool().unwrap_or(false),
            online: value["online"].as_bool().unwrap_or(true),
            accent_assignments: serde_json::from_value(value["accent_assignments"].clone()).unwrap_or_default(),
            model_url: or(text("model_url"), LOCAL_MODEL_URL),
            model: text("model"),
            catalog_url: or(text("catalog_url"), DEFAULT_CATALOG),
            workers: value["workers"].as_u64().unwrap_or(0) as usize,
        };
    }

    fn save_settings(&self) -> Result<(), String> {
        let mut value = serde_json::to_value(&self.prefs).map_err(|e| e.to_string())?;
        value["game_dir"] = self.game_dir.clone().into();
        project::write_atomic(&settings_path(), &serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?)
    }

    /// Built-in presets plus the user's own; a user file with the same id wins.
    fn load_accents(&mut self) {
        self.accents = bundled_accents();
        for (_, accent) in Self::user_accents() {
            self.accents.retain(|a| a.id != accent.id);
            self.accents.push(accent);
        }
        let known = |id: &String| self.accents.iter().any(|a| &a.id == id);
        if !self.prefs.accent_assignments.default_accent_id.as_ref().is_some_and(known) {
            self.prefs.accent_assignments.default_accent_id = self.accents.first().map(|a| a.id.clone());
        }
    }

    /// The user's own accent files, with the id each one defines.
    fn user_accents() -> impl Iterator<Item = (PathBuf, AccentProfile)> {
        let files = fs::read_dir(accent_folder()).into_iter().flatten().flatten();
        files.filter_map(|item| Some((item.path(), load_accent_json(&fs::read(item.path()).ok()?).ok()?)))
    }

    /// Secrets are stored per address, so changing it never sends a key elsewhere.
    fn model_account(&self) -> String {
        format!("model {}", self.prefs.model_url.trim().trim_end_matches('/'))
    }

    fn catalog_account(&self) -> String {
        format!("catalog {}", self.prefs.catalog_url.trim().trim_end_matches('/'))
    }

    fn agent_model(&self) -> Model {
        Model { provider: self.provider(), name: self.prefs.model.clone() }
    }

    fn provider(&self) -> OpenAiProvider {
        let url = self.prefs.model_url.trim().trim_end_matches('/');
        OpenAiProvider {
            base_url: if url.is_empty() { LOCAL_MODEL_URL.into() } else { url.into() },
            api_key: load_api_key(&self.model_account()).ok().flatten().filter(|k| !k.trim().is_empty()),
        }
    }

    fn idle(&self) -> Result<(), String> {
        if self.busy || self.running.is_some() { Err("another operation is still running".into()) } else { Ok(()) }
    }

    // shortcut: rewrites the whole file each round while unexported; fine up to the 64 MB import limit.
    fn save_file_work(&mut self) -> Result<(), String> {
        let Some(source_file) = self.source_file.clone() else { return Ok(()) };
        let work = FileWork {
            source_file,
            file_text: self.file_text.clone(),
            entries: self.entries.clone(),
            knowledge: self.knowledge.clone(),
            dirty: self.dirty,
        };
        let result = serde_json::to_vec(&work)
            .map_err(|e| e.to_string())
            .and_then(|raw| project::write_atomic(&file_work_path(), &raw));
        self.save_error = result.clone().err();
        result
    }

    fn load_file_work(&mut self) {
        let work = fs::read(file_work_path()).ok().and_then(|raw| serde_json::from_slice::<FileWork>(&raw).ok());
        if let Some(work) = work {
            self.source_file = Some(work.source_file);
            self.file_text = work.file_text;
            self.entries = work.entries;
            self.knowledge = work.knowledge;
            self.dirty = work.dirty;
        }
    }

    fn save_project(&mut self) -> Result<(), String> {
        if self.file_mode() {
            return if self.dirty { self.save_file_work() } else { Ok(()) };
        }
        if !self.dirty || self.project_title.is_empty() {
            return Ok(());
        }
        let saved = project::Saved {
            settings: self.settings.clone(),
            entries: std::mem::take(&mut self.entries),
            knowledge: self.knowledge.clone(),
            accent_assignments: Some(self.prefs.accent_assignments.clone()),
            skipped: self.skipped.clone(),
        };
        let result = project::save(&self.project_title, &saved);
        self.entries = saved.entries;
        self.dirty = result.is_err();
        self.save_error = result.clone().err();
        result
    }

    /// Lines from a single imported file live only in memory until exported.
    fn file_mode(&self) -> bool {
        self.project_title.is_empty() && self.source_file.is_some() && !self.entries.is_empty()
    }

    fn begin_open(&mut self, path: &Path) -> Result<(), String> {
        self.save_project()?;
        // The user chose to leave the single file behind.
        if self.file_mode() {
            drop_file_work()?;
        }
        let mut prefs = std::mem::take(&mut self.prefs);
        // Immediately clear previous game's group/place dialect assignments so nothing leaks.
        prefs.accent_assignments.group_accent_ids.clear();
        prefs.accent_assignments.place_accent_ids.clear();
        *self = Self {
            prefs,
            accents: std::mem::take(&mut self.accents),
            games: std::mem::take(&mut self.games),
            game_dir: path.to_string_lossy().into_owned(),
            busy: self.busy,
            ..Default::default()
        };
        self.save_settings()
    }

    fn finish_open(&mut self, path: &Path, result: Result<GameScan, String>) -> Result<(), String> {
        let root = resolve_game_root(path);
        let title = title_of(&self.games, &root);
        let folder_title = game_title(&root);
        // On error the title stays empty so autosave cannot overwrite the damaged file.
        let saved = match project::load(&title)? {
            Some(saved) => saved,
            // Projects used to be named after the folder.
            None => project::load(&folder_title)?.unwrap_or_default(),
        };
        self.entries = saved.entries;
        self.skipped = saved.skipped;
        self.settings = saved.settings;
        if self.settings.title == folder_title {
            self.settings.title = title.clone();
        }
        self.knowledge = saved.knowledge;
        self.attribute();
        if let Some(assignments) = saved.accent_assignments {
            self.prefs.accent_assignments = assignments;
        } else {
            // Fresh game: clear previous game's groups and places while keeping default dialect and priority.
            self.prefs.accent_assignments.group_accent_ids.clear();
            self.prefs.accent_assignments.place_accent_ids.clear();
        }
        if !self.accents.is_empty() {
            let known = |id: &String| self.accents.iter().any(|a| &a.id == id);
            if !self.prefs.accent_assignments.default_accent_id.as_ref().is_some_and(known) {
                self.prefs.accent_assignments.default_accent_id = self.accents.first().map(|a| a.id.clone());
            }
        }
        self.project_title = title.clone();
        let new_project = self.settings.title.is_empty();
        if new_project {
            self.settings = PackSettings {
                title,
                locale: "ar".into(),
                release: "1.0.0".into(),
                target_lang: "ar".into(),
                shape_width: 38,
                ..Default::default()
            };
        }
        let scan = result?;
        let ships = |code: &str| scan.languages.iter().any(|l| l.code == code);
        if new_project {
            self.settings.shape = scan.shape;
            self.settings.replace_font = scan.fonts;
        }
        if new_project || (!scan.new_language && !ships(&self.settings.target_lang)) {
            self.settings.target_lang = scan.target.clone();
        }
        self.settings.replace_font &= scan.fonts;
        if !ships(&self.settings.source_lang) {
            self.settings.source_lang = scan.languages.first().ok_or("no text was found")?.code.clone();
        }
        self.scan = Some(scan);
        Ok(())
    }

    fn count(&self, status: EntryStatus) -> usize {
        self.entries.iter().filter(|e| e.status == status).count()
    }

    /// Selected lines for the next run. Drafts waiting for the user's answer are
    /// redone only when asked for, so a new run never discards them.
    fn todo(&self, review: bool) -> HashSet<usize> {
        let wanted = |e: &HarnessEntry| match e.status {
            _ if e.redo => !review,
            EntryStatus::Passed => false,
            EntryStatus::NeedsReview => review,
            EntryStatus::Pending | EntryStatus::Failed => !review,
        };
        self.entries.iter().enumerate().filter(|(_, e)| e.selected && wanted(e)).map(|(i, _)| i).collect()
    }

    fn agent_lines(&self) -> Vec<Line> {
        // A line to redo is translated afresh, not influenced by its old text.
        let old = |e: &HarnessEntry, text: &str| if e.redo { String::new() } else { text.to_owned() };
        let line = |(id, e): (usize, &HarnessEntry)| Line {
            id,
            file: e.file.clone(),
            key: e.key.clone(),
            source: e.source.clone(),
            translation: old(e, &e.translation),
            note: old(e, &e.note),
            answer: old(e, &e.answer),
            character: if e.inferred { String::new() } else { e.character.clone() },
            accent: e.accent_override.clone(),
            groups: split_groups(&e.groups),
            place: e.place.clone(),
        };
        self.entries.iter().enumerate().map(line).collect()
    }

    fn matching(&self, filter: RowFilter, search: &str, speaker: Option<&str>) -> Vec<usize> {
        let search = search.trim().to_lowercase();
        let state = |e: &HarnessEntry| match filter {
            RowFilter::All => true,
            RowFilter::Untranslated => matches!(e.status, EntryStatus::Pending | EntryStatus::Failed),
            RowFilter::Review => e.status == EntryStatus::NeedsReview,
            RowFilter::Done => e.status == EntryStatus::Passed,
        };
        let found = |e: &HarnessEntry| {
            search.is_empty()
                || [&e.key, &e.source, &e.translation, &e.character, &e.file].iter().any(|t| t.to_lowercase().contains(&search))
        };
        let said = |e: &HarnessEntry| speaker.is_none_or(|name| self.says(e, name));
        self.entries.iter().enumerate().filter(|(_, e)| state(e) && found(e) && said(e)).map(|(i, _)| i).collect()
    }

    /// The name and aliases a character's lines may carry, lowercased.
    fn names_of(&self, name: &str) -> Vec<String> {
        let name = name.trim().to_lowercase();
        let known = self.knowledge.characters.iter().find(|c| {
            std::iter::once(&c.name).chain(&c.aliases).any(|n| n.to_lowercase() == name)
        });
        let others = known.into_iter().flat_map(|c| std::iter::once(&c.name).chain(&c.aliases));
        others.map(|n| n.to_lowercase()).chain([name.clone()]).collect()
    }

    /// Names each line's speaker as the agent reads it, so lines can be counted
    /// and shown by character before they are translated. Recomputed whenever
    /// what is known about the characters changes.
    fn attribute(&mut self) {
        for entry in self.entries.iter_mut().filter(|e| e.inferred || e.character.is_empty()) {
            let line = Line { file: entry.file.clone(), key: entry.key.clone(), source: entry.source.clone(), ..Default::default() };
            entry.character = self.knowledge.speaker_of(&line);
            entry.inferred = !entry.character.is_empty();
        }
    }

    /// Whether a character says anything in a line, named or not.
    fn says(&self, e: &HarnessEntry, name: &str) -> bool {
        let line = Line { file: e.file.clone(), key: e.key.clone(), source: e.source.clone(), character: e.character.clone(), ..Default::default() };
        self.knowledge.speaks_in(&line, name)
    }

    fn row_with_classifier(&self, index: usize, sorter: &Classifier) -> Value {
        let problem = self.entries.get(index).map(|e| note_text(&e.note, self.prefs.english));
        let entry = self.entries.get(index);
        let kind = entry.map(|e| sorter.category(&e.file, &e.key, &e.source));
        let question = entry.is_some_and(is_question);
        let speaker = entry.map_or("", |e| e.character.as_str());
        json!({"index": index, "speaker": speaker, "locked": self.queued.contains(&index), "entry": entry, "problem": problem, "type": kind, "question": question})
    }

    fn row(&self, index: usize) -> Value {
        let sorter = Classifier::new(&self.knowledge);
        self.row_with_classifier(index, &sorter)
    }

    /// `after` opens the page holding the first match past that line, so moving
    /// on still works when edited lines have left the filter.
    fn page(&self, filter: RowFilter, search: &str, speaker: Option<&str>, page: usize, after: Option<usize>) -> Value {
        let found = self.matching(filter, search, speaker);
        let pages = found.len().div_ceil(ROWS_PER_PAGE).max(1);
        let page = after.map_or(page, |after| found.partition_point(|&i| i <= after) / ROWS_PER_PAGE).min(pages - 1);
        let sorter = Classifier::new(&self.knowledge);
        let rows: Vec<Value> = found
            .iter()
            .skip(page * ROWS_PER_PAGE)
            .take(ROWS_PER_PAGE)
            .map(|&i| self.row_with_classifier(i, &sorter))
            .collect();
        json!({"page": page, "pages": pages, "total": found.len(), "rows": rows})
    }

    fn edit(&mut self, index: usize, edit: Edit) -> Result<(), String> {
        if self.busy || self.queued.contains(&index) {
            return Err("this line is being translated".into());
        }
        let entry = self.entries.get_mut(index).ok_or("this line no longer exists")?;
        if let Some(text) = edit.translation {
            (entry.status, entry.note) = match validate_translation_row(&entry.key, &entry.source, &entry.key, &text) {
                _ if text.trim().is_empty() => (EntryStatus::Pending, String::new()),
                Ok(()) => (EntryStatus::Passed, String::new()),
                Err(error) => (EntryStatus::NeedsReview, error),
            };
            entry.translation = text;
            entry.answer.clear();
            entry.redo = false;
        }
        if let Some(answer) = edit.answer {
            entry.answer = answer;
        }
        if let Some(character) = edit.character {
            entry.character = character.trim().to_owned();
            entry.inferred = false;
        }
        if let Some(accent) = edit.accent_override {
            entry.accent_override = accent;
        }
        if let Some(selected) = edit.selected {
            entry.selected = selected;
        }
        self.dirty = true;
        Ok(())
    }

    fn status(&self) -> Value {
        json!({
            "total": self.entries.len(),
            "passed": self.count(EntryStatus::Passed),
            "review": self.count(EntryStatus::NeedsReview),
            "failed": self.count(EntryStatus::Failed),
            "waiting": self.todo(false).len(),
            "redo": self.todo(true).len(),
            "queued": self.queued.len(),
            "running": self.running.is_some(),
            "stopping": self.running.as_ref().is_some_and(|c| c.stop.load(Ordering::Relaxed)),
            "paused": self.running.as_ref().is_some_and(|c| c.pause.load(Ordering::Relaxed)),
            "log": self.log,
            "discovering": self.discovering.is_some(),
            "discovery_stopping": self.discovering.as_ref().is_some_and(|c| c.stop.load(Ordering::Relaxed)),
            "agent_steps": self.agent_steps,
            "agent_thoughts": self.agent_thoughts,
            "busy": self.busy,
            "dirty": self.dirty,
            "save_error": self.save_error,
        })
    }

    fn view(&self) -> Value {
        let known = self.knowledge.characters.iter().map(|c| &c.name);
        let mut characters: BTreeMap<&str, usize> = known.map(|name| (name.as_str(), 0)).collect();
        for entry in self.entries.iter().filter(|e| !e.character.is_empty()) {
            *characters.entry(&entry.character).or_default() += 1;
        }
        if let Some(player) = self.knowledge.player() {
            let replies = self.entries.iter().filter(|e| e.source.contains("<hpage") && e.character != player.name);
            *characters.entry(&player.name).or_default() += replies.count();
        }
        let sorter = Classifier::new(&self.knowledge);
        let mut types: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for entry in &self.entries {
            let count = types.entry(sorter.category(&entry.file, &entry.key, &entry.source)).or_default();
            count.0 += 1;
            count.1 += usize::from(entry.selected);
        }
        let types: Vec<Value> = CATEGORIES
            .iter()
            .filter_map(|(id, _)| types.get(id).map(|(total, selected)| json!({"id": id, "total": total, "selected": selected})))
            .collect();
        let saved = |account: String| matches!(load_api_key(&account), Ok(Some(_)));
        json!({
            "prefs": self.prefs,
            "accents": self.accents,
            "custom_accents": Self::user_accents().map(|(_, a)| a.id).collect::<Vec<_>>(),
            "accent_folder": accent_folder(),
            "game_dir": self.game_dir,
            "title": self.project_title,
            "settings": self.settings,
            "scan": self.scan.as_ref().map(|s| json!({
                "root": s.root,
                "engine": s.engine.name(),
                "detail": s.detail,
                "languages": s.languages.iter().map(|l| json!({"code": l.code, "files": l.files})).collect::<Vec<_>>(),
                "target": s.target,
                "new_language": s.new_language,
                "fonts": s.fonts,
            })),
            "characters": characters,
            "types": types,
            "knowledge": self.knowledge,
            "warning": if self.knowledge.warning.is_empty() { String::new() } else { explain(&self.knowledge.warning, self.prefs.english) },
            "skipped": self.skipped,
            "unclear": self.knowledge.unclear().iter().map(|c| &c.name).collect::<Vec<_>>(),
            "wiki_missing": self.wiki_missing,
            "report": self.report,
            "source_file": self.source_file,
            "file_mode": self.file_mode(),
            "pack_files": self.pack_files,
            "originals_dir": self.originals_dir,
            "model_key_saved": saved(self.model_account()),
            "catalog_token_saved": saved(self.catalog_account()),
            "status": self.status(),
        })
    }

    /// Nothing may be written into a game folder, even when picked in a dialog.
    fn check_output(&self, path: &Path) -> Result<(), String> {
        let folder = path.parent().and_then(|p| p.canonicalize().ok()).ok_or("the folder does not exist")?;
        let open = Path::new(&self.game_dir);
        let games = self.games.iter().map(|g| g.path.as_path()).chain((!self.game_dir.is_empty()).then_some(open));
        if games.filter_map(|g| g.canonicalize().ok()).any(|game| folder.starts_with(game)) {
            return Err("this folder is inside a game folder".into());
        }
        Ok(())
    }
}

pub fn open() -> Shared {
    let mut lab = Lab::default();
    lab.load_settings();
    lab.load_accents();
    lab.load_file_work();
    Arc::new(Mutex::new(lab))
}

pub fn start_autosave(shared: Shared) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(AUTOSAVE);
            // The UI reads `save_error`, and the next round tries again.
            let _ = lock(&shared).save_project();
        }
    });
}

/// Saves on exit. Asks first when closing would lose work.
pub fn may_close(shared: &Shared) -> bool {
    let mut lab = lock(shared);
    let (en, ar) = match lab.save_project() {
        Err(error) => (format!("The project could not be saved:\n{error}"), format!("تعذر حفظ المشروع:\n{error}")),
        Ok(()) if lab.running.is_some() => (
            "A translation is still running. Lines not finished yet will not be translated.".into(),
            "الترجمة ما زالت تعمل. السطور التي لم تنته بعد لن تُترجم.".into(),
        ),
        Ok(()) if lab.discovering.is_some() => (
            "The app is still getting to know the game; its result will be lost.".into(),
            "البرنامج ما زال يتعرّف على اللعبة، وستضيع نتيجة البحث.".into(),
        ),
        Ok(()) if lab.file_mode() && lab.dirty => (
            "The translated file has not been saved. Your work will be here next time.".into(),
            "لم تحفظ الملف المترجم بعد. سيبقى عملك محفوظاً داخل البرنامج للمرة القادمة.".into(),
        ),
        Ok(()) => return true,
    };
    let (text, question) = if lab.prefs.english { (en, "Close anyway?") } else { (ar, "هل تريد الإغلاق رغم ذلك؟") };
    drop(lab);
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Game Translation Lab")
        .set_description(format!("{text}\n\n{question}"))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    spawn_blocking(work).await.map_err(|e| e.to_string())?
}

/// Marks the app busy while `run` works on what `start` took from the state.
async fn work<A: Send + 'static, B: Send + 'static>(
    shared: &Shared,
    start: impl FnOnce(&mut Lab) -> Result<A, String>,
    run: impl FnOnce(A) -> Result<B, String> + Send + 'static,
) -> Result<B, String> {
    let input = {
        let mut lab = lock(shared);
        lab.idle()?;
        let input = start(&mut lab)?;
        lab.busy = true;
        input
    };
    let result = off_thread(move || run(input)).await;
    lock(shared).busy = false;
    result
}

fn dialog(window: &WebviewWindow) -> rfd::FileDialog {
    rfd::FileDialog::new().set_parent(window)
}

fn read_text(path: &Path) -> Result<String, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_IMPORT_BYTES {
        return Err("the file is too large".into());
    }
    fs::read_to_string(path).map_err(|e| e.to_string())
}

#[tauri::command]
fn state(lab: State<Shared>) -> Value {
    lock(&lab).view()
}

#[tauri::command]
fn status(lab: State<Shared>) -> Value {
    lock(&lab).status()
}

#[tauri::command]
async fn list_games(lab: State<'_, Shared>) -> Result<Vec<Value>, String> {
    let games = off_thread(|| Ok(installed_games())).await?;
    let list = games.iter().map(|g| json!({"title": g.title, "store": g.store, "path": g.path})).collect();
    lock(&lab).games = games;
    Ok(list)
}

#[tauri::command]
async fn choose_folder(window: WebviewWindow) -> Result<Option<PathBuf>, String> {
    off_thread(move || Ok(dialog(&window).pick_folder())).await
}

#[tauri::command]
async fn open_game(lab: State<'_, Shared>, path: PathBuf) -> Result<Value, String> {
    let folder = path.clone();
    let start = |lab: &mut Lab| {
        lab.save_project()?;
        Ok(lab.games.is_empty())
    };
    let (result, games) = work(&lab, start, move |unlisted| Ok((scan(&folder), unlisted.then(installed_games)))).await?;
    let mut lab = lock(&lab);
    if let Some(games) = games {
        lab.games = games;
    }
    // A folder that is not a game, with no saved work, leaves what is open alone.
    if let Err(error) = &result {
        let title = title_of(&lab.games, &resolve_game_root(&path));
        if !matches!(project::load(&title), Ok(Some(_))) {
            return Err(error.clone());
        }
    }
    lab.idle()?;
    lab.begin_open(&path)?;
    lab.finish_open(&path, result)?;
    Ok(lab.view())
}

#[tauri::command]
async fn extract_text(lab: State<'_, Shared>, language: String) -> Result<Value, String> {
    let code = language.clone();
    let (entries, skipped) = work(
        &lab,
        |lab| Ok((lab.scan.clone().ok_or("choose a game first")?, lab.entries.clone(), lab.knowledge.clone())),
        move |(scan, previous, knowledge)| {
            refuse_installed(&scan.root)?;
            project::extract_entries(&scan, &code, &previous, &knowledge)
        },
    )
    .await?;
    let mut lab = lock(&lab);
    if project::drops_work(&lab.entries, &entries) {
        lab.save_project()?;
        project::keep_project_copy(&lab.project_title)?;
    }
    // Packing reads the same files again, so the language changes only with the lines.
    lab.settings.source_lang = language;
    lab.entries = entries;
    lab.attribute();
    lab.skipped = skipped;
    lab.dirty = true;
    lab.save_project()?;
    Ok(lab.view())
}

/// Lines that passed and lines that need review, or nothing when cancelled.
#[tauri::command]
async fn import_translations(window: WebviewWindow, lab: State<'_, Shared>, overwrite: bool) -> Result<Option<(usize, usize)>, String> {
    let files = work(
        &lab,
        |_| Ok(()),
        move |()| {
            let Some(paths) = dialog(&window).add_filter("JSON", &["json"]).pick_files() else { return Ok(None) };
            let name = |path: &Path| path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            paths.iter().map(|path| Ok((name(path), read_text(path)?))).collect::<Result<Vec<_>, String>>().map(Some)
        },
    )
    .await?;
    let Some(files) = files else { return Ok(None) };
    let mut lab = lock(&lab);
    lab.idle()?;
    let counts = project::import_translations(&files, &mut lab.entries, overwrite)?;
    lab.dirty = true;
    lab.save_project()?;
    Ok(Some(counts))
}

#[tauri::command]
fn rows(lab: State<Shared>, filter: RowFilter, search: String, speaker: Option<String>, page: usize, after: Option<usize>) -> Value {
    lock(&lab).page(filter, &search, speaker.as_deref(), page, after)
}

#[tauri::command]
fn rows_at(lab: State<Shared>, indices: Vec<usize>) -> Vec<Value> {
    let lab = lock(&lab);
    indices.into_iter().filter(|&i| i < lab.entries.len()).map(|i| lab.row(i)).collect()
}

#[tauri::command]
fn edit_row(lab: State<Shared>, index: usize, edit: Edit) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.edit(index, edit)?;
    Ok(json!({"row": lab.row(index), "status": lab.status()}))
}

/// Choose a whole type of text, such as menus or place names.
#[tauri::command]
fn select_type(lab: State<Shared>, id: String, selected: bool) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    let sorter = Classifier::new(&lab.knowledge);
    for entry in &mut lab.entries {
        if sorter.category(&entry.file, &entry.key, &entry.source) == id {
            entry.selected = selected;
        }
    }
    lab.dirty = true;
    Ok(lab.view())
}

#[tauri::command]
fn select_rows(lab: State<Shared>, filter: RowFilter, search: String, speaker: Option<String>, selected: bool) -> Result<(), String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    for index in lab.matching(filter, &search, speaker.as_deref()) {
        lab.entries[index].selected = selected;
    }
    lab.dirty = true;
    Ok(())
}

/// `review` redoes the selected lines that need review instead of the untranslated
/// ones; `only` translates that one line again, with the user's answer.
/// Asking the server can take long, so it stays off the window's thread.
async fn ensure_model(shared: &Shared) -> Result<(), String> {
    let model = lock(shared).agent_model();
    if model.name.trim().is_empty() {
        return Ok(());
    }
    off_thread(move || model.provider.ensure_loaded(&model.name)).await
}

#[tauri::command]
async fn start_translation(lab: State<'_, Shared>, review: bool, only: Option<usize>, speaker: Option<String>) -> Result<(), String> {
    let shared = lab.inner().clone();
    ensure_model(&shared).await?;
    let mut lab = lock(&shared);
    lab.idle()?;
    if lab.prefs.model.trim().is_empty() {
        return Err("choose a translation model first".into());
    }
    lab.load_accents();
    let todo = match only {
        Some(index) if index < lab.entries.len() => HashSet::from([index]),
        Some(_) => return Err("this line no longer exists".into()),
        None => lab.todo(review),
    };
    let todo: HashSet<usize> = match speaker {
        Some(speaker) => todo.into_iter().filter(|&i| lab.says(&lab.entries[i], &speaker)).collect(),
        None => todo,
    };
    if todo.is_empty() {
        return Err("no selected line is waiting for translation".into());
    }
    let control = Arc::new(Control::default());
    lab.log.clear();
    lab.report = None;
    lab.queued = todo.clone();
    lab.running = Some(control.clone());
    let worker = shared.clone();
    let job = Job {
        model: lab.agent_model(),
        game: lab.settings.title.clone(),
        lines: lab.agent_lines(),
        todo,
        knowledge: lab.knowledge.clone(),
        accents: lab.accents.clone(),
        assignments: lab.prefs.accent_assignments.clone(),
        workers: lab.prefs.workers,
    };
    std::thread::spawn(move || {
        let shared = worker;
        let emit = |event| {
            let mut lab = lock(&shared);
            match event {
                Event::Log(line) => lab.log.push(line),
                Event::Line(update) => {
                    lab.queued.remove(&update.id);
                    lab.dirty = true;
                    let Some(entry) = lab.entries.get_mut(update.id) else { return };
                    // A failed try keeps the open question, or the old translation to redo.
                    if update.status == Status::Failed && (entry.redo || !entry.answer.trim().is_empty()) {
                        return;
                    }
                    entry.redo = false;
                    entry.answer.clear();
                    entry.status = match update.status {
                        Status::Passed => EntryStatus::Passed,
                        Status::NeedsReview => EntryStatus::NeedsReview,
                        Status::Failed => EntryStatus::Failed,
                    };
                    if !update.translation.is_empty() || update.status != Status::Failed {
                        entry.translation = update.translation;
                    }
                    entry.note = update.note;
                    entry.attempts = update.attempts.min(u8::MAX.into()) as u8;
                    if entry.character.is_empty() {
                        entry.inferred = !update.character.is_empty();
                        entry.character = update.character;
                    }
                }
            }
        };
        // A panic must not leave the run marked as running for good.
        let report = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            game_translation_agent::translate(&job, &control, &emit)
        }));
        let mut lab = lock(&shared);
        let report = report.unwrap_or_else(|_| {
            lab.log.push("the translation stopped because of an internal error".into());
            Default::default()
        });
        let left = if control.stop.load(Ordering::Relaxed) { lab.queued.len() } else { 0 };
        lab.running = None;
        lab.queued.clear();
        lab.report = serde_json::to_value(&report).ok();
        let english = lab.prefs.english;
        if let Some(shown) = &mut lab.report {
            shown["issues"] = report.issues.iter().map(|(code, n)| (explain(code, english), Value::from(*n))).collect();
            shown["left"] = left.into();
        }
        let _ = lab.save_project();
    });
    Ok(())
}

#[tauri::command]
fn pause_translation(lab: State<Shared>, paused: bool) {
    if let Some(control) = &lock(&lab).running {
        control.pause.store(paused, Ordering::Relaxed);
    }
}

#[tauri::command]
fn stop_translation(lab: State<Shared>) {
    if let Some(control) = &lock(&lab).running {
        control.stop.store(true, Ordering::Relaxed);
        control.pause.store(false, Ordering::Relaxed);
    }
}

/// After a dialect change: marks a speaker's translated lines to be done again,
/// and returns how many. Old translations stay until the new ones arrive.
#[tauri::command]
fn retranslate_speaker(lab: State<Shared>, name: String) -> Result<usize, String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    let done: Vec<usize> = lab.entries.iter().enumerate()
        .filter(|(_, e)| !e.translation.trim().is_empty() && lab.says(e, &name))
        .map(|(i, _)| i)
        .collect();
    for &i in &done {
        lab.entries[i].redo = true;
        lab.entries[i].selected = true;
    }
    lab.dirty |= !done.is_empty();
    lab.save_project()?;
    // What `start_translation` with this speaker will run: redone and untranslated lines.
    Ok(lab.todo(false).into_iter().filter(|&i| lab.says(&lab.entries[i], &name)).count())
}

/// Moves finished lines with structural damage back to review, selected for repair.
#[tauri::command]
async fn check_translations(lab: State<'_, Shared>) -> Result<usize, String> {
    let found = work(&lab, |lab| Ok(lab.agent_lines()), |lines| Ok(game_translation_agent::defects(&lines))).await?;
    let mut lab = lock(&lab);
    let mut count = 0;
    for (index, problem) in found {
        let Some(entry) = lab.entries.get_mut(index).filter(|e| !e.translation.trim().is_empty()) else { continue };
        entry.status = EntryStatus::NeedsReview;
        entry.note = problem;
        entry.answer.clear();
        entry.selected = true;
        count += 1;
    }
    lab.dirty |= count > 0;
    Ok(count)
}

/// Looks the game up and reads its text for characters and places.
#[tauri::command]
async fn discover_game(lab: State<'_, Shared>) -> Result<Value, String> {
    let shared = lab.inner().clone();
    lock(&lab).idle()?;
    let found = work(
        &lab,
        |lab| {
            // Picks up accent files the user edited since the last run.
            lab.load_accents();
            let control = Arc::new(Control::default());
            lab.discovering = Some(control.clone());
            lab.log.clear();
            lab.agent_thoughts.clear();
            lab.agent_steps.clear();
            // An imported file has no game name to search for.
            let online = lab.prefs.online && !lab.settings.title.trim().is_empty();
            lab.wiki_missing = false;
            Ok((lab.agent_model(), lab.settings.title.clone(), lab.agent_lines(), lab.knowledge.clone(), lab.accents.clone(), online, control))
        },
        move |(model, title, lines, known, accents, online, control)| {
            model.provider.ensure_loaded(&model.name)?;
            let log = |line: String| {
                let mut guard = lock(&shared);
                // The agent's own texts come as "arabic<TAB>english"; the model's have one form.
                let english = guard.prefs.english;
                let said = |text: &str| text.split_once('\t').map_or(text, |(ar, en)| if english { en } else { ar }).to_owned();
                if let Some(rest) = line.strip_prefix("STEP|") {
                    let mut parts = rest.splitn(5, '|');
                    let id = parts.next().unwrap_or("");
                    let status = parts.next().unwrap_or("");
                    let title_ar = parts.next().unwrap_or("");
                    let title_en = parts.next().unwrap_or("");
                    let detail = parts.next().unwrap_or("");
                    if let Some(step) = guard.agent_steps.iter_mut().find(|s| s.id == id) {
                        step.status = status.to_owned();
                        if !title_ar.is_empty() { step.title_ar = title_ar.to_owned(); }
                        if !title_en.is_empty() { step.title_en = title_en.to_owned(); }
                        step.detail = said(detail);
                    } else {
                        guard.agent_steps.push(AgentStep {
                            id: id.to_owned(),
                            title_ar: title_ar.to_owned(),
                            title_en: title_en.to_owned(),
                            status: status.to_owned(),
                            detail: said(detail),
                        });
                    }
                } else if let Some(thought) = line.strip_prefix("THINK|") {
                    guard.agent_thoughts.push(said(thought));
                } else {
                    guard.log.push(line);
                }
            };
            let found = game_translation_agent::discover(&model, &title, &lines, &known, &accents, online, &control, &log)?;
            Ok((online && found.needs_wiki(), found))
        },
    )
    .await;
    let mut lab = lock(&lab);
    lab.discovering = None;
    if found.is_err() {
        for step in lab.agent_steps.iter_mut().filter(|s| s.status == "running") {
            step.status = "failed".into();
        }
    }
    let (wiki_missing, knowledge) = found?;
    for (group, accent_id) in &knowledge.group_accents {
        if lab.accents.iter().any(|a| a.id == *accent_id) {
            lab.prefs.accent_assignments.group_accent_ids.entry(group.clone()).or_insert_with(|| accent_id.clone());
        }
    }
    for (place, accent_id) in &knowledge.place_accents {
        if lab.accents.iter().any(|a| a.id == *accent_id) {
            lab.prefs.accent_assignments.place_accent_ids.entry(place.clone()).or_insert_with(|| accent_id.clone());
        }
    }
    lab.knowledge = knowledge;
    lab.attribute();
    lab.wiki_missing = wiki_missing;
    // Names and places just learnt stay untranslated unless the user asks; tag entry.place for place-based dialects.
    let sorter = Classifier::new(&lab.knowledge);
    let known_places: Vec<String> = lab
        .knowledge
        .places
        .iter()
        .map(|p| p.name.trim().to_lowercase())
        .filter(|p| p.len() >= 3)
        .collect();
    let lab_ref = &mut *lab;
    for entry in lab_ref.entries.iter_mut().filter(|e| e.status == EntryStatus::Pending) {
        if matches!(sorter.category(&entry.file, &entry.key, &entry.source), "names" | "places") {
            entry.selected = false;
        } else {
            if entry.place.trim().is_empty() && !known_places.is_empty() {
                let loc = format!("{} {}", entry.file, entry.key).to_lowercase();
                if let Some(found_place) = known_places.iter().find(|needle| loc.contains(needle.as_str())) {
                    entry.place = found_place.clone();
                }
            }
            if entry.groups.trim().is_empty() && !lab_ref.knowledge.group_accents.is_empty() {
                let probe = Line { file: entry.file.clone(), key: entry.key.clone(), ..Default::default() };
                let inferred = lab_ref.knowledge.infer_groups(&probe);
                if !inferred.is_empty() {
                    entry.groups = inferred.join(", ");
                }
            }
        }
    }
    lab.dirty = true;
    Ok(lab.view())
}

#[tauri::command]
fn stop_discovery(lab: State<Shared>) {
    if let Some(control) = &lock(&lab).discovering {
        control.stop.store(true, Ordering::Relaxed);
    }
}

fn change_knowledge(lab: &State<Shared>, change: impl FnOnce(&mut Lab)) -> Result<Value, String> {
    let mut lab = lock(lab);
    if lab.busy {
        return Err("another operation is still running".into());
    }
    change(&mut lab);
    lab.attribute();
    lab.dirty = true;
    Ok(lab.view())
}

#[tauri::command]
fn confirm_character(lab: State<Shared>, character: Character) -> Result<Value, String> {
    if character.name.trim().is_empty() {
        return Err("a character needs a name".into());
    }
    change_knowledge(&lab, |lab| lab.knowledge.confirm(character))
}

#[tauri::command]
fn dismiss_character(lab: State<Shared>, name: String) -> Result<Value, String> {
    change_knowledge(&lab, |lab| {
        let names = lab.names_of(&name);
        lab.knowledge.dismiss(&name);
        for entry in &mut lab.entries {
            if names.contains(&entry.character.to_lowercase()) {
                entry.character.clear();
            }
        }
    })
}

#[tauri::command]
fn save_notes(lab: State<Shared>, notes: String, glossary: String, wiki_address: String) -> Result<Value, String> {
    change_knowledge(&lab, |lab| {
        lab.knowledge.notes = notes;
        lab.knowledge.glossary = glossary;
        lab.knowledge.wiki_address = wiki_address.trim().to_owned();
    })
}

/// The dialect, groups, and place of a character, who may be known only from a line.
#[tauri::command]
fn set_voice(lab: State<Shared>, name: String, accent: String, groups: String, place: Option<String>) -> Result<Value, String> {
    let groups = split_groups(&groups);
    let place_val = place.map(|p| p.trim().to_lowercase());
    change_knowledge(&lab, |lab| match lab.knowledge.characters.iter_mut().find(|c| c.name == name) {
        Some(character) => {
            // Otherwise studying the game again may drop the user's choice.
            character.confirmed = true;
            character.accent = accent;
            character.groups = groups;
            if let Some(p) = place_val {
                character.place = p;
            }
        }
        None => lab.knowledge.confirm(Character {
            name,
            accent,
            groups,
            place: place_val.unwrap_or_default(),
            source: "user".into(),
            ..Default::default()
        }),
    })
}

/// Opens the wiki page the app itself found; the page cannot pass an address.
#[tauri::command]
fn open_wiki(lab: State<Shared>) -> Result<(), String> {
    let url = lock(&lab).knowledge.wiki.as_ref().map(|w| w.url.clone()).filter(|u| u.starts_with("https://"));
    open_url(&url.ok_or("there is no wiki page to open")?)
}

fn open_url(url: &str) -> Result<(), String> {
    std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn().map(drop).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_character_wiki(lab: State<Shared>, name: String) -> Result<(), String> {
    let url = lock(&lab).knowledge.characters.iter().find(|c| c.name == name).map(|c| c.wiki_url.clone());
    open_url(&url.filter(|u| u.starts_with("https://")).ok_or("there is no wiki page for this character")?)
}

#[tauri::command]
fn save_preferences(lab: State<Shared>, prefs: Preferences) -> Result<Value, String> {
    let mut lab = lock(&lab);
    let assignments_changed = lab.prefs.accent_assignments != prefs.accent_assignments;
    lab.prefs = prefs;
    if assignments_changed && !lab.project_title.is_empty() {
        lab.dirty = true;
    }
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
fn reload_accents(lab: State<Shared>) -> Value {
    let mut lab = lock(&lab);
    lab.load_accents();
    lab.view()
}

/// Deletes the user's files that define this accent, whatever they are named.
fn remove_user_accent(id: &str, keep: Option<&Path>) -> Result<(), String> {
    for (path, accent) in Lab::user_accents() {
        if accent.id == id && Some(path.as_path()) != keep {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
fn save_accent(lab: State<Shared>, accent: AccentProfile) -> Result<Value, String> {
    // validate() limits the id to characters that are safe in a file name.
    accent.validate()?;
    let mut lab = lock(&lab);
    let path = accent_folder().join(format!("{}.json", accent.id));
    project::write_atomic(&path, &serde_json::to_vec_pretty(&accent).map_err(|e| e.to_string())?)?;
    remove_user_accent(&accent.id, Some(&path))?;
    lab.load_accents();
    Ok(lab.view())
}

/// Back to the built-in accent of this id, or gone if the user made it.
#[tauri::command]
fn reset_accent(lab: State<Shared>, id: String) -> Result<Value, String> {
    let mut lab = lock(&lab);
    remove_user_accent(&id, None)?;
    lab.load_accents();
    Ok(lab.view())
}

#[tauri::command]
async fn find_models(lab: State<'_, Shared>) -> Result<Vec<String>, String> {
    let provider = lock(&lab).provider();
    off_thread(move || provider.list_models()).await
}

/// An empty key forgets the saved one.
#[tauri::command]
fn save_model_key(lab: State<Shared>, key: String) -> Result<Value, String> {
    let lab = lock(&lab);
    match key.trim() {
        "" => delete_api_key(&lab.model_account())?,
        key => store_api_key(&lab.model_account(), key)?,
    }
    Ok(lab.view())
}

#[tauri::command]
fn save_pack_settings(lab: State<Shared>, settings: PackSettings) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    // The source language belongs to the extracted lines, not to this form.
    let source_lang = lab.settings.source_lang.clone();
    let settings = PackSettings { source_lang, shape_width: settings.shape_width.clamp(10, 200), ..settings };
    lab.dirty |= settings != lab.settings;
    lab.settings = settings;
    Ok(lab.view())
}

#[tauri::command]
async fn choose_pack_files(window: WebviewWindow, lab: State<'_, Shared>) -> Result<Value, String> {
    let picked = off_thread(move || Ok(dialog(&window).pick_files())).await?;
    let mut lab = lock(&lab);
    if let Some(files) = picked {
        lab.pack_files = files;
    }
    Ok(lab.view())
}

/// Cancelling the dialog forgets the folder, which is optional.
#[tauri::command]
async fn choose_originals(window: WebviewWindow, lab: State<'_, Shared>) -> Result<Value, String> {
    let picked = off_thread(move || Ok(dialog(&window).pick_folder())).await?;
    let mut lab = lock(&lab);
    lab.originals_dir = picked;
    Ok(lab.view())
}

async fn build_archive(shared: &Shared, from_files: bool) -> Result<Vec<u8>, String> {
    if from_files {
        let start = |lab: &mut Lab| {
            Ok((PathBuf::from(&lab.game_dir), lab.originals_dir.clone(), lab.pack_files.clone(), lab.settings.clone()))
        };
        return work(shared, start, |(game, originals, files, settings)| {
            refuse_installed(&resolve_game_root(&game))?;
            let files = outputs_from_files(&game, originals.as_deref(), &files)?;
            project::pack(&settings, &files, None)
        })
        .await;
    }
    let start = |lab: &mut Lab| {
        let scan = lab.scan.clone().ok_or("choose a game first")?;
        Ok((scan, lab.entries.clone(), lab.settings.clone(), lab.prefs.accent_assignments.default_accent_id.clone()))
    };
    work(shared, start, |(scan, entries, settings, dialect)| {
        refuse_installed(&scan.root)?;
        project::pack(&settings, &project::build_outputs(&scan, &settings, &entries)?, dialect)
    })
    .await
}

/// The saved path, or nothing when the dialog is cancelled.
#[tauri::command]
async fn save_pack(window: WebviewWindow, lab: State<'_, Shared>, from_files: bool) -> Result<Option<PathBuf>, String> {
    let archive = build_archive(&lab, from_files).await?;
    let shared = lab.inner().clone();
    off_thread(move || {
        let name = {
            let settings = &lock(&shared).settings;
            format!("{}-{}-{}.zip", game_id_from_title(&settings.title), settings.locale, settings.release)
        };
        let Some(path) = dialog(&window).set_file_name(name).add_filter("ZIP", &["zip"]).save_file() else { return Ok(None) };
        lock(&shared).check_output(&path)?;
        fs::write(&path, archive).map_err(|e| e.to_string())?;
        Ok(Some(path))
    })
    .await
}

/// An empty token means the one saved for this address.
#[tauri::command]
async fn upload_pack(lab: State<'_, Shared>, from_files: bool, token: String) -> Result<PackSummary, String> {
    let (client, account) = {
        let lab = lock(&lab);
        let account = lab.catalog_account();
        let token = if token.trim().is_empty() { load_api_key(&account)? } else { Some(token.trim().to_owned()) };
        (CatalogClient { bearer_token: token, ..CatalogClient::new(&lab.prefs.catalog_url) }, account)
    };
    let archive = build_archive(&lab, from_files).await?;
    work(
        &lab,
        |_| Ok(()),
        move |()| {
            let pack = client.publish(archive)?;
            // The upload succeeded; the token is only a convenience for next time.
            let _ = store_api_key(&account, client.bearer_token.as_deref().unwrap_or_default());
            Ok(pack)
        },
    )
    .await
}

#[tauri::command]
async fn open_file(window: WebviewWindow, lab: State<'_, Shared>) -> Result<Option<String>, String> {
    let picked = work(
        &lab,
        |_| Ok(()),
        move |()| {
            let Some(path) = dialog(&window)
                .add_filter("Localization files", &["json", "csv", "po", "xml", "ini", "lang"])
                .pick_file()
            else {
                return Ok(None);
            };
            if !supported_text_file(&path) {
                return Err("choose a JSON, CSV, PO, XML, INI, or LANG file".into());
            }
            Ok(Some((read_text(&path)?, path)))
        },
    )
    .await?;
    let mut lab = lock(&lab);
    Ok(picked.map(|(text, path)| {
        if lab.file_mode() {
            let _ = lab.save_project();
            let _ = drop_file_work();
            lab.entries.clear();
            lab.dirty = false;
        }
        lab.source_file = Some(path);
        lab.file_text = text.clone();
        text
    }))
}

#[tauri::command]
fn file_text(lab: State<Shared>) -> String {
    lock(&lab).file_text.clone()
}

/// Turns the imported text file into lines to translate. A single file is not the
/// game's project, so that project is saved and closed first.
#[tauri::command]
fn analyze_file(lab: State<Shared>, text: String) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    let (entries, names) = analyze_single_file(lab.source_file.as_deref(), &text)?;
    lab.save_project()?;
    drop_file_work()?;
    lab.skipped.clear();
    lab.project_title.clear();
    lab.settings = PackSettings::default();
    lab.scan = None;
    lab.file_text = text;
    lab.entries = entries;
    let character = |name| Character { name, source: "text".into(), ..Default::default() };
    lab.knowledge = Knowledge { characters: names.into_iter().map(character).collect(), ..Default::default() };
    lab.attribute();
    lab.wiki_missing = false;
    lab.report = None;
    lab.dirty = false;
    // The previous game's group and place dialects do not belong to this file.
    lab.prefs.accent_assignments.group_accent_ids.clear();
    lab.prefs.accent_assignments.place_accent_ids.clear();
    lab.save_file_work()?;
    Ok(lab.view())
}

/// Puts the passed lines into the file and saves a copy; returns its path and text.
#[tauri::command]
async fn export_file(window: WebviewWindow, lab: State<'_, Shared>, text: String) -> Result<Option<(PathBuf, String)>, String> {
    let shared = lab.inner().clone();
    off_thread(move || {
        let (text, name, folder) = {
            let lab = lock(&shared);
            lab.idle()?;
            let source = lab.source_file.as_ref().ok_or("import a file first")?;
            let text = if lab.file_mode() {
                merge_single_file_translations(Some(source), &text, &lab.entries)?
            } else {
                text
            };
            let name = translated_output_path(source).file_name().unwrap_or_default().to_string_lossy().into_owned();
            (text, name, source.parent().unwrap_or(Path::new("")).to_path_buf())
        };
        let Some(path) = dialog(&window).set_directory(folder).set_file_name(name).save_file() else { return Ok(None) };
        let mut lab = lock(&shared);
        lab.check_output(&path)?;
        let original = lab.source_file.as_ref().and_then(|p| p.canonicalize().ok());
        if original.is_some() && path.canonicalize().ok() == original {
            return Err("this is the original file; save the copy under a different name".into());
        }
        fs::write(&path, &text).map_err(|e| e.to_string())?;
        lab.file_text = text.clone();
        if lab.file_mode() {
            lab.dirty = false;
            lab.save_file_work()?;
        }
        Ok(Some((path, text)))
    })
    .await
}

pub fn commands() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        state, status, list_games, choose_folder, open_game, extract_text, import_translations, rows, rows_at, edit_row,
        select_rows, select_type, start_translation, pause_translation, stop_translation, check_translations, retranslate_speaker, discover_game, stop_discovery,
        confirm_character, dismiss_character, save_notes, set_voice, open_wiki, open_character_wiki, save_preferences, reload_accents, save_accent, reset_accent, find_models,
        save_model_key, save_pack_settings, choose_pack_files, choose_originals, save_pack, upload_pack, open_file,
        file_text, analyze_file, export_file
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(count: usize) -> Lab {
        let entries = (0..count).map(|i| HarnessEntry::new("f", &format!("k{i}"), "Hi {name}")).collect();
        Lab { entries, ..Default::default() }
    }

    fn indices(page: &Value) -> Vec<u64> {
        page["rows"].as_array().unwrap().iter().map(|r| r["index"].as_u64().unwrap()).collect()
    }

    #[test]
    fn moving_on_finds_the_next_line_after_edited_ones_left_the_filter() {
        let mut lab = lab(120);
        for index in 0..50 {
            lab.edit(index, Edit { translation: Some("أهلاً {name}".into()), ..Default::default() }).unwrap();
        }
        let next = lab.page(RowFilter::Untranslated, "", None, 0, Some(49));
        assert_eq!((indices(&next)[0], next["page"].as_u64(), next["total"].as_u64()), (50, Some(0), Some(70)));
        assert_eq!(indices(&lab.page(RowFilter::All, "", None, 9, None))[0], 100, "past the end shows the last page");
        assert_eq!(indices(&lab.page(RowFilter::All, "K119", None, 0, None)), [119]);
    }

    #[test]
    fn edits_are_validated_and_lines_in_a_run_are_locked() {
        let mut lab = lab(2);
        let write = |text: &str| Edit { translation: Some(text.into()), ..Default::default() };
        lab.edit(0, write("أهلاً")).unwrap();
        assert_eq!(lab.entries[0].status, EntryStatus::NeedsReview);
        lab.edit(0, write(" ")).unwrap();
        assert_eq!((&lab.entries[0].status, lab.entries[0].note.as_str()), (&EntryStatus::Pending, ""));
        lab.queued.insert(1);
        assert!(lab.edit(1, write("أهلاً {name}")).is_err());
        assert!(lab.edit(9, write("x")).is_err());
    }

    #[test]
    fn a_new_run_leaves_drafts_waiting_for_an_answer() {
        let mut lab = lab(3);
        lab.entries[1].status = EntryStatus::NeedsReview;
        lab.entries[2].selected = false;
        assert_eq!((lab.todo(false), lab.todo(true)), (HashSet::from([0]), HashSet::from([1])));
    }

    #[test]
    fn notes_explain_codes_and_keep_questions() {
        let text = note_text("PLACEHOLDERS ENGLISH_LEFT:cute", true);
        assert!(text.contains(", ") && text.ends_with(": cute") && !text.contains("PLACEHOLDERS"), "{text}");
        assert_eq!(note_text("هل المتحدث رجل أم امرأة؟", false), "هل المتحدث رجل أم امرأة؟");
        assert_eq!(note_text("", true), "");
    }

    static TEST_DATA_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_temp_data_dir<T>(name: &str, f: impl FnOnce(&Path) -> T) -> T {
        let _guard = TEST_DATA_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let data = std::env::temp_dir().join(format!("gtl-data-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data);
        fs::create_dir_all(&data).unwrap();
        // SAFETY: serialized by TEST_DATA_LOCK across all tests in this module.
        unsafe { std::env::set_var("GTL_DATA_DIR", &data) };
        let out = f(&data);
        unsafe { std::env::remove_var("GTL_DATA_DIR") };
        let _ = fs::remove_dir_all(&data);
        out
    }

    #[test]
    fn a_game_without_new_languages_keeps_to_its_own_slots() {
        with_temp_data_dir("slots", |_| {
            let root = std::env::temp_dir().join(format!("gtl-lab-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("texts")).unwrap();
            fs::write(root.join("texts/en_US.lang"), "a=Play\n").unwrap();
            fs::write(root.join("texts/fr_FR.lang"), "a=Jouer\n").unwrap();
            let mut found = scan(&root).unwrap();
            found.new_language = false;
            found.target = "fr_FR".into();
            let mut lab = Lab { game_dir: root.to_string_lossy().into_owned(), ..Default::default() };
            lab.finish_open(&root, Ok(found)).unwrap();
            assert_eq!((lab.settings.target_lang.as_str(), lab.settings.source_lang.as_str()), ("fr_FR", "en_US"));
            assert!(!lab.settings.replace_font);

            let error = lab.check_output(&root.join("texts/pack.zip")).unwrap_err();
            assert!(error.contains("game folder"));
            assert!(lab.check_output(&std::env::temp_dir().join("pack.zip")).is_ok());
            fs::remove_dir_all(root).unwrap();
        });
    }

    #[test]
    fn switching_games_preserves_each_games_group_and_place_dialects() {
        with_temp_data_dir("switch-dialects", |_| {
            let base = std::env::temp_dir().join(format!("gtl-switch-{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            let game_a = base.join("Game Alpha");
            let game_b = base.join("Game Beta");
            fs::create_dir_all(game_a.join("texts")).unwrap();
            fs::create_dir_all(game_b.join("texts")).unwrap();
            fs::write(game_a.join("texts/en.lang"), "a=Hello\n").unwrap();
            fs::write(game_b.join("texts/en.lang"), "b=World\n").unwrap();

            let mut lab = Lab::default();
            lab.begin_open(&game_a).unwrap();
            lab.finish_open(&game_a, scan(&game_a)).unwrap();
            lab.prefs.accent_assignments.group_accent_ids.insert("pirates".into(), "alexandrian".into());
            lab.prefs.accent_assignments.place_accent_ids.insert("harbor".into(), "saidi".into());
            lab.dirty = true;

            // Switch to Game B: Game A's dialects must be saved and Game B must start clean.
            lab.begin_open(&game_b).unwrap();
            lab.finish_open(&game_b, scan(&game_b)).unwrap();
            assert!(lab.prefs.accent_assignments.group_accent_ids.is_empty());
            assert!(lab.prefs.accent_assignments.place_accent_ids.is_empty());

            // Switch back to Game A: Game A's dialects must be restored.
            lab.begin_open(&game_a).unwrap();
            lab.finish_open(&game_a, scan(&game_a)).unwrap();
            assert_eq!(lab.prefs.accent_assignments.group_accent_ids.get("pirates").map(String::as_str), Some("alexandrian"));
            assert_eq!(lab.prefs.accent_assignments.place_accent_ids.get("harbor").map(String::as_str), Some("saidi"));

            fs::remove_dir_all(base).unwrap();
        });
    }

    #[test]
    fn row_classification_uses_discovered_knowledge() {
        let mut lab = Lab::default();
        lab.entries = vec![HarnessEntry::new("menus.json", "lbl_1", "Hornet")];
        lab.knowledge.characters.push(Character { name: "Hornet".into(), source: "fandom".into(), ..Default::default() });
        let page = lab.page(RowFilter::All, "", None, 0, None);
        assert_eq!(page["rows"][0]["type"].as_str(), Some("names"));
    }

    #[test]
    fn single_file_supports_nested_json_and_csv_roundtrip() {
        let nested = r#"{"ui":{"play":"Play","quit":"Quit"}}"#;
        let (mut entries, _) = analyze_single_file(Some(Path::new("ui.json")), nested).unwrap();
        assert_eq!(entries.len(), 2);
        entries[0].translation = "ابدأ".into();
        entries[0].status = EntryStatus::Passed;
        let merged = merge_single_file_translations(Some(Path::new("ui.json")), nested, &entries).unwrap();
        assert!(merged.contains("ابدأ") && merged.contains("Quit"), "got: {merged}");

        let csv_raw = "key,en\nhello,Hello\n";
        let (mut csv_entries, _) = analyze_single_file(Some(Path::new("lines.csv")), csv_raw).unwrap();
        assert_eq!(csv_entries.len(), 1);
        csv_entries[0].translation = "أهلاً".into();
        csv_entries[0].status = EntryStatus::Passed;
        let csv_out = merge_single_file_translations(Some(Path::new("lines.csv")), csv_raw, &csv_entries).unwrap();
        assert!(csv_out.contains("أهلاً"), "got: {csv_out}");
    }
}
