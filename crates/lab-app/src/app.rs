//! The open project and the commands the web UI may call. Slow work runs on
//! worker threads; the lock is held only while state is read or replaced.
use crate::{
    EntryStatus, HarnessEntry, analyze_json_translation_map, app_data, bundled_accents,
    merge_harness_translations,
    project::{self, PackSettings},
    supported_text_file, translated_output_path, validate_translation_row,
};
use game_translation_adapters::{
    GameScan, InstalledGame, game_title, installed_games, outputs_from_files, resolve_game_root, scan,
};
use game_translation_agent::{CATEGORIES, Character, Classifier, Control, Event, Job, Knowledge, Line, Model, Status, explain};
use game_translation_catalog_core::{CatalogClient, PackSummary};
use game_translation_lab_core::{AccentAssignment, AccentProfile, load_accent_json};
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
    character: Option<String>,
    accent_override: Option<String>,
    selected: Option<bool>,
}

fn split_groups(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned).collect()
}

/// A line's note in words: problem codes are explained, a question stays as it is.
fn note_text(note: &str, english: bool) -> String {
    if note.contains("ProtectedTokensChanged") {
        return explain("PLACEHOLDERS", english);
    }
    let words: Vec<String> = note.split_whitespace().map(|code| explain(code, english)).collect();
    let codes = note.split_whitespace().zip(&words).all(|(code, text)| code != text);
    if codes { words.join(if english { ", " } else { "، " }) } else { note.to_owned() }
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
        let value: Value =
            fs::read(settings_path()).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let or = |text: String, default: &str| if text.is_empty() { default.to_owned() } else { text };
        self.game_dir = text("game_dir");
        self.prefs = Preferences {
            english: value["english"].as_bool().unwrap_or(false),
            online: value["online"].as_bool().unwrap_or(true),
            accent_assignments: serde_json::from_value(value["accent_assignments"].clone()).unwrap_or_default(),
            model_url: or(text("model_url"), LOCAL_MODEL_URL),
            model: or(text("model"), "google/gemma-4-e4b"),
            catalog_url: or(text("catalog_url"), DEFAULT_CATALOG),
            workers: value["workers"].as_u64().unwrap_or(0) as usize,
        };
    }

    fn save_settings(&self) -> Result<(), String> {
        let mut value = serde_json::to_value(&self.prefs).map_err(|e| e.to_string())?;
        value["game_dir"] = self.game_dir.clone().into();
        fs::create_dir_all(app_data()).map_err(|e| e.to_string())?;
        fs::write(settings_path(), serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }

    /// Built-in presets plus the user's own; a user file with the same id wins.
    fn load_accents(&mut self) {
        self.accents = bundled_accents();
        for item in fs::read_dir(accent_folder()).into_iter().flatten().flatten() {
            if let Some(accent) = fs::read(item.path()).ok().and_then(|raw| load_accent_json(&raw).ok()) {
                self.accents.retain(|a| a.id != accent.id);
                self.accents.push(accent);
            }
        }
        let known = |id: &String| self.accents.iter().any(|a| &a.id == id);
        if !self.prefs.accent_assignments.default_accent_id.as_ref().is_some_and(known) {
            self.prefs.accent_assignments.default_accent_id = self.accents.first().map(|a| a.id.clone());
        }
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

    fn save_project(&mut self) -> Result<(), String> {
        if !self.dirty || self.project_title.is_empty() {
            return Ok(());
        }
        let saved = project::Saved {
            settings: self.settings.clone(),
            entries: std::mem::take(&mut self.entries),
            knowledge: self.knowledge.clone(),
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
        *self = Self {
            prefs: std::mem::take(&mut self.prefs),
            accents: std::mem::take(&mut self.accents),
            games: std::mem::take(&mut self.games),
            game_dir: path.to_string_lossy().into_owned(),
            busy: self.busy,
            ..Default::default()
        };
        self.save_settings()
    }

    fn finish_open(&mut self, path: &Path, result: Result<GameScan, String>) -> Result<(), String> {
        let title = game_title(&resolve_game_root(path));
        // On error the title stays empty so autosave cannot overwrite the damaged file.
        let saved = project::load(&title)?.unwrap_or_default();
        self.entries = saved.entries;
        self.settings = saved.settings;
        self.knowledge = saved.knowledge;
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
            EntryStatus::Passed => false,
            EntryStatus::NeedsReview => review,
            EntryStatus::Pending | EntryStatus::Failed => !review,
        };
        self.entries.iter().enumerate().filter(|(_, e)| e.selected && wanted(e)).map(|(i, _)| i).collect()
    }

    fn agent_lines(&self) -> Vec<Line> {
        let line = |(id, e): (usize, &HarnessEntry)| Line {
            id,
            file: e.file.clone(),
            key: e.key.clone(),
            source: e.source.clone(),
            translation: e.translation.clone(),
            character: e.character.clone(),
            accent: e.accent_override.clone(),
            groups: split_groups(&e.groups),
        };
        self.entries.iter().enumerate().map(line).collect()
    }

    fn matching(&self, filter: RowFilter, search: &str) -> Vec<usize> {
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
        self.entries.iter().enumerate().filter(|(_, e)| state(e) && found(e)).map(|(i, _)| i).collect()
    }

    fn row(&self, index: usize) -> Value {
        let problem = self.entries.get(index).map(|e| note_text(&e.note, self.prefs.english));
        let entry = self.entries.get(index);
        // Without knowledge: names and places found later still show their type by sheet and key.
        let kind = entry.map(|e| Classifier::new(&Knowledge::default()).category(&e.file, &e.key, &e.source));
        json!({"index": index, "locked": self.queued.contains(&index), "entry": entry, "problem": problem, "type": kind})
    }

    /// `after` opens the page holding the first match past that line, so moving
    /// on still works when edited lines have left the filter.
    fn page(&self, filter: RowFilter, search: &str, page: usize, after: Option<usize>) -> Value {
        let found = self.matching(filter, search);
        let pages = found.len().div_ceil(ROWS_PER_PAGE).max(1);
        let page = after.map_or(page, |after| found.partition_point(|&i| i <= after) / ROWS_PER_PAGE).min(pages - 1);
        let rows: Vec<Value> = found.iter().skip(page * ROWS_PER_PAGE).take(ROWS_PER_PAGE).map(|&i| self.row(i)).collect();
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
        }
        if let Some(character) = edit.character {
            entry.character = character.trim().to_owned();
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
        Ok(()) if lab.file_mode() && lab.dirty => {
            ("The translated file has not been saved.".into(), "لم تحفظ الملف المترجم بعد.".into())
        }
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
    let result = work(&lab, |lab| lab.begin_open(&path), move |()| Ok(scan(&folder))).await?;
    let mut lab = lock(&lab);
    lab.finish_open(&path, result)?;
    Ok(lab.view())
}

#[tauri::command]
async fn extract_text(lab: State<'_, Shared>, language: String) -> Result<Value, String> {
    let code = language.clone();
    let entries = work(
        &lab,
        |lab| Ok((lab.scan.clone().ok_or("choose a game first")?, lab.entries.clone(), lab.knowledge.clone())),
        move |(scan, previous, knowledge)| project::extract_entries(&scan, &code, &previous, &knowledge),
    )
    .await?;
    let mut lab = lock(&lab);
    // Packing reads the same files again, so the language changes only with the lines.
    lab.settings.source_lang = language;
    lab.entries = entries;
    lab.dirty = true;
    lab.save_project()?;
    Ok(lab.view())
}

/// Lines that passed and lines that need review, or nothing when cancelled.
#[tauri::command]
async fn import_translations(window: WebviewWindow, lab: State<'_, Shared>) -> Result<Option<(usize, usize)>, String> {
    let raw = work(
        &lab,
        |_| Ok(()),
        move |()| dialog(&window).add_filter("JSON", &["json"]).pick_file().map(|path| read_text(&path)).transpose(),
    )
    .await?;
    let Some(raw) = raw else { return Ok(None) };
    let mut lab = lock(&lab);
    lab.idle()?;
    let counts = project::import_translations(&raw, &mut lab.entries)?;
    lab.dirty = true;
    Ok(Some(counts))
}

#[tauri::command]
fn rows(lab: State<Shared>, filter: RowFilter, search: String, page: usize, after: Option<usize>) -> Value {
    lock(&lab).page(filter, &search, page, after)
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
fn select_rows(lab: State<Shared>, filter: RowFilter, search: String, selected: bool) -> Result<(), String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    for index in lab.matching(filter, &search) {
        lab.entries[index].selected = selected;
    }
    lab.dirty = true;
    Ok(())
}

/// `review` redoes the selected lines that need review instead of the untranslated ones.
#[tauri::command]
fn start_translation(lab: State<Shared>, review: bool) -> Result<(), String> {
    let shared = lab.inner().clone();
    let mut lab = lock(&lab);
    lab.idle()?;
    let todo = lab.todo(review);
    if todo.is_empty() {
        return Err("no selected line is waiting for translation".into());
    }
    let control = Arc::new(Control::default());
    lab.log.clear();
    lab.report = None;
    lab.queued = todo.clone();
    lab.running = Some(control.clone());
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
        let emit = |event| {
            let mut lab = lock(&shared);
            match event {
                Event::Log(line) => lab.log.push(line),
                Event::Line(update) => {
                    lab.queued.remove(&update.id);
                    lab.dirty = true;
                    let Some(entry) = lab.entries.get_mut(update.id) else { return };
                    entry.status = match update.status {
                        Status::Passed => EntryStatus::Passed,
                        Status::NeedsReview => EntryStatus::NeedsReview,
                        Status::Failed => EntryStatus::Failed,
                    };
                    entry.translation = update.translation;
                    entry.note = update.note;
                    entry.attempts = update.attempts.min(u8::MAX.into()) as u8;
                    if entry.character.is_empty() {
                        entry.character = update.character;
                    }
                }
            }
        };
        let report = game_translation_agent::translate(&job, &control, &emit);
        let mut lab = lock(&shared);
        lab.running = None;
        lab.queued.clear();
        lab.report = serde_json::to_value(&report).ok();
        let english = lab.prefs.english;
        if let Some(shown) = &mut lab.report {
            shown["issues"] = report.issues.iter().map(|(code, n)| (explain(code, english), Value::from(*n))).collect();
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
    let (wiki_missing, knowledge) = work(
        &lab,
        |lab| {
            lab.log.clear();
            // An imported file has no game name to search for.
            let online = lab.prefs.online && !lab.settings.title.trim().is_empty();
            lab.wiki_missing = false;
            Ok((lab.agent_model(), lab.settings.title.clone(), lab.agent_lines(), lab.knowledge.clone(), online))
        },
        move |(model, title, lines, known, online)| {
            let log = |line| lock(&shared).log.push(line);
            let found = game_translation_agent::discover(&model, &title, &lines, &known, online, &log)?;
            Ok((online && found.needs_wiki(), found))
        },
    )
    .await?;
    let mut lab = lock(&lab);
    lab.knowledge = knowledge;
    lab.wiki_missing = wiki_missing;
    // Names and places just learnt stay untranslated unless the user asks.
    let sorter = Classifier::new(&lab.knowledge);
    for entry in lab.entries.iter_mut().filter(|e| e.status == EntryStatus::Pending) {
        if matches!(sorter.category(&entry.file, &entry.key, &entry.source), "names" | "places") {
            entry.selected = false;
        }
    }
    lab.dirty = true;
    Ok(lab.view())
}

fn change_knowledge(lab: &State<Shared>, change: impl FnOnce(&mut Lab)) -> Result<Value, String> {
    let mut lab = lock(lab);
    if lab.busy {
        return Err("another operation is still running".into());
    }
    change(&mut lab);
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
        lab.knowledge.dismiss(&name);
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

/// The dialect and groups of a character, who may be known only from a line.
#[tauri::command]
fn set_voice(lab: State<Shared>, name: String, accent: String, groups: String) -> Result<Value, String> {
    let groups = split_groups(&groups);
    change_knowledge(&lab, |lab| match lab.knowledge.characters.iter_mut().find(|c| c.name == name) {
        Some(character) => (character.accent, character.groups) = (accent, groups),
        None => lab.knowledge.confirm(Character { name, accent, groups, source: "user".into(), ..Default::default() }),
    })
}

/// Opens the wiki page the app itself found; the page cannot pass an address.
#[tauri::command]
fn open_wiki(lab: State<Shared>) -> Result<(), String> {
    let url = lock(&lab).knowledge.wiki.as_ref().map(|w| w.url.clone()).filter(|u| u.starts_with("https://"));
    let url = url.ok_or("there is no wiki page to open")?;
    std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", &url]).spawn().map(drop).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_preferences(lab: State<Shared>, prefs: Preferences) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.prefs = prefs;
    lab.save_settings()?;
    Ok(lab.view())
}

#[tauri::command]
fn reload_accents(lab: State<Shared>) -> Value {
    let mut lab = lock(&lab);
    lab.load_accents();
    lab.view()
}

#[tauri::command]
async fn find_models(lab: State<'_, Shared>) -> Result<Vec<String>, String> {
    let provider = lock(&lab).provider();
    let models = off_thread(move || provider.list_models()).await?;
    let mut lab = lock(&lab);
    if !models.contains(&lab.prefs.model) {
        if let Some(first) = models.first() {
            lab.prefs.model = first.clone();
            lab.save_settings()?;
        }
    }
    Ok(models)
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
            let Some(path) = dialog(&window).add_filter("JSON, CSV, PO", &["json", "csv", "po"]).pick_file() else { return Ok(None) };
            if !supported_text_file(&path) {
                return Err("choose a JSON, CSV, or PO file".into());
            }
            Ok(Some((read_text(&path)?, path)))
        },
    )
    .await?;
    let mut lab = lock(&lab);
    Ok(picked.map(|(text, path)| {
        if lab.file_mode() {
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

/// Turns the imported JSON into lines to translate. A single file is not the
/// game's project, so that project is saved and closed first.
#[tauri::command]
fn analyze_file(lab: State<Shared>, text: String) -> Result<Value, String> {
    let mut lab = lock(&lab);
    lab.idle()?;
    let (entries, names) = analyze_json_translation_map(&text)?;
    lab.save_project()?;
    lab.project_title.clear();
    lab.settings = PackSettings::default();
    lab.scan = None;
    lab.file_text = text;
    lab.entries = entries;
    let character = |name| Character { name, source: "text".into(), ..Default::default() };
    lab.knowledge = Knowledge { characters: names.into_iter().map(character).collect(), ..Default::default() };
    lab.wiki_missing = false;
    lab.report = None;
    Ok(lab.view())
}

/// Puts the passed lines into the file and saves a copy; returns its path and text.
#[tauri::command]
async fn export_file(window: WebviewWindow, lab: State<'_, Shared>, text: String) -> Result<Option<(PathBuf, String)>, String> {
    let shared = lab.inner().clone();
    off_thread(move || {
        let (text, name) = {
            let lab = lock(&shared);
            lab.idle()?;
            let source = lab.source_file.as_ref().ok_or("import a file first")?;
            let text = if lab.file_mode() { merge_harness_translations(&text, &lab.entries)? } else { text };
            (text, translated_output_path(source).file_name().unwrap_or_default().to_string_lossy().into_owned())
        };
        let Some(path) = dialog(&window).set_file_name(name).save_file() else { return Ok(None) };
        let mut lab = lock(&shared);
        lab.check_output(&path)?;
        fs::write(&path, &text).map_err(|e| e.to_string())?;
        lab.file_text = text.clone();
        if lab.file_mode() {
            lab.dirty = false;
        }
        Ok(Some((path, text)))
    })
    .await
}

pub fn commands() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        state, status, list_games, choose_folder, open_game, extract_text, import_translations, rows, rows_at, edit_row,
        select_rows, select_type, start_translation, pause_translation, stop_translation, check_translations, discover_game,
        confirm_character, dismiss_character, save_notes, set_voice, open_wiki, save_preferences, reload_accents, find_models,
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
        let next = lab.page(RowFilter::Untranslated, "", 0, Some(49));
        assert_eq!((indices(&next)[0], next["page"].as_u64(), next["total"].as_u64()), (50, Some(0), Some(70)));
        assert_eq!(indices(&lab.page(RowFilter::All, "", 9, None))[0], 100, "past the end shows the last page");
        assert_eq!(indices(&lab.page(RowFilter::All, "K119", 0, None)), [119]);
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

    #[test]
    fn a_game_without_new_languages_keeps_to_its_own_slots() {
        let root = std::env::temp_dir().join(format!("gtl-lab-{}", std::process::id()));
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
    }
}
